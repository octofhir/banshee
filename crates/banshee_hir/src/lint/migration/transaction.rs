//! Top-level transaction boundaries shared by the migration rules.
//! PostgreSQL ignores nested BEGIN and keeps earlier locks on ROLLBACK TO.

use banshee_syntax::ast::{
    AlterActionKind, AlterStmt, AstNode, CreateIndexStmt, DropStmt, TableLockMode, TransactionStmt,
};
use banshee_syntax::{SyntaxKind as K, SyntaxNode};
use text_size::TextRange;

use super::super::{Rule, is_statement};
use super::local_tables::LocalTables;
use super::timeouts::Timeouts;
use crate::analyze::{Analyzer, BuiltinLintPack, Diagnostic, RelatedInfo, RuleCode};

enum Control {
    Begin,
    End { chain: bool, rollback: bool },
    Save(String),
    Release(String),
    RollbackTo(String),
}

fn control(node: &SyntaxNode) -> Option<Control> {
    if node.kind() != K::TRANSACTION_STMT {
        return None;
    }
    let mut tokens = node
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !t.kind().is_trivia())
        .peekable();
    let first = tokens.next()?.kind();
    if matches!(
        first,
        K::ROLLBACK_KW | K::COMMIT_KW | K::ABORT_KW | K::END_KW
    ) {
        tokens.next_if(|t| matches!(t.kind(), K::WORK_KW | K::TRANSACTION_KW));
    }
    let action = match first {
        K::BEGIN_KW | K::START_KW => return Some(Control::Begin),
        K::SAVEPOINT_KW => Control::Save,
        K::RELEASE_KW => Control::Release,
        K::ROLLBACK_KW if tokens.next_if(|t| t.kind() == K::TO_KW).is_some() => Control::RollbackTo,
        K::COMMIT_KW | K::END_KW | K::ROLLBACK_KW | K::ABORT_KW => {
            let chain = tokens.next().is_some_and(|t| t.kind() == K::AND_KW)
                && tokens.next().is_some_and(|t| t.kind() == K::CHAIN_KW);
            return Some(Control::End {
                chain,
                rollback: matches!(first, K::ROLLBACK_KW | K::ABORT_KW),
            });
        }
        _ => return None,
    };
    if first != K::SAVEPOINT_KW {
        tokens.next_if(|t| t.kind() == K::SAVEPOINT_KW);
    }
    let name = tokens.next()?;
    let key = if name.kind() == K::QUOTED_IDENT {
        name.text()
            .strip_prefix('"')?
            .strip_suffix('"')?
            .replace("\"\"", "\"")
    } else {
        name.text().to_ascii_lowercase()
    };
    Some(action(key))
}

pub(super) fn ends(node: &SyntaxNode) -> bool {
    matches!(control(node), Some(Control::End { .. }))
}

pub(super) fn rolls_back(node: &SyntaxNode) -> bool {
    matches!(
        control(node),
        Some(Control::End { rollback: true, .. } | Control::RollbackTo(_))
    )
}

/// Visit top-level statements with the transaction state *at entry*. Tracking
/// boundaries in order avoids rescanning the entire prefix for each DDL node.
pub(super) fn statements_with_transaction(
    root: &SyntaxNode,
) -> impl Iterator<Item = (&SyntaxNode, bool)> {
    let mut open = false;
    root.children().map(move |node| {
        let at_entry = open;
        match control(node) {
            Some(Control::Begin) => open = true,
            Some(Control::End { chain, .. }) => open &= chain,
            _ => {}
        }
        (node, at_entry)
    })
}

/// Only infer locks for known operations. For example, ADD FOREIGN KEY and
/// VALIDATE CONSTRAINT use weaker modes than ADD/DROP COLUMN.
fn takes_access_exclusive(node: &SyntaxNode) -> bool {
    match node.kind() {
        K::TRUNCATE_STMT => true,
        K::DROP_STMT => DropStmt::cast(node.clone()).is_some_and(|drop| {
            matches!(drop.object_kind(), Some(K::TABLE_KW | K::INDEX_KW)) && !drop.is_concurrent()
        }),
        K::ALTER_STMT => AlterStmt::cast(node.clone()).is_some_and(|alter| {
            alter.table().is_some()
                && (alter.is_rename()
                    || alter.actions().any(|action| {
                        matches!(
                            action.kind(),
                            AlterActionKind::AddColumn | AlterActionKind::DropColumn
                        ) || action.changes_type()
                    }))
        }),
        _ => false,
    }
}

fn concurrent_index_command(node: &SyntaxNode) -> Option<&'static str> {
    match node.kind() {
        K::CREATE_INDEX_STMT if CreateIndexStmt::cast(node.clone())?.is_concurrent() => {
            Some("CREATE INDEX")
        }
        K::DROP_STMT => {
            let drop = DropStmt::cast(node.clone())?;
            (drop.object_kind() == Some(K::INDEX_KW) && drop.is_concurrent())
                .then_some("DROP INDEX")
        }
        _ => None,
    }
}

fn may_prolong_lock(kind: K) -> bool {
    is_statement(kind)
        || matches!(
            kind,
            K::MERGE_STMT | K::COPY_STMT | K::CREATE_INDEX_STMT | K::CALL_STMT | K::DO_STMT
        )
}

#[derive(Clone, Default)]
struct Snapshot {
    tables: LocalTables,
    first_lock: Option<(TextRange, &'static str)>,
    timeouts: Timeouts,
}

#[derive(Default)]
struct Transaction {
    current: Snapshot,
    savepoints: Vec<(String, Snapshot)>,
}

impl Transaction {
    fn restore(&mut self, name: &str, release: bool) {
        // Duplicate names shadow previous savepoints. RELEASE retains changes,
        // whereas ROLLBACK TO keeps the named savepoint and restores its state.
        if let Some(i) = self.savepoints.iter().rposition(|(n, _)| n == name) {
            if release {
                self.savepoints.truncate(i);
            } else {
                self.current = self.savepoints[i].1.clone();
                self.savepoints.truncate(i + 1);
            }
        }
    }
}

/// Apply table, timeout and lock rules in statement order. Rollback restores
/// all three together. Only explicit transactions are observable.
pub(in crate::lint) struct TransactionSafety;

impl Rule for TransactionSafety {
    fn codes(&self) -> &'static [RuleCode] {
        &[
            RuleCode::Mg04,
            RuleCode::Mg05,
            RuleCode::Mg16,
            RuleCode::Mg19,
            RuleCode::Mg20,
            RuleCode::Mg21,
            RuleCode::Mg27,
            RuleCode::Mg31,
        ]
    }

    fn group(&self) -> BuiltinLintPack {
        BuiltinLintPack::Migration
    }

    fn run(&self, root: &SyntaxNode, analyzer: &mut Analyzer<'_>) {
        let mut open = None;
        let mut transaction = Transaction::default();
        let mut reported_timeout = false;
        for node in root.children() {
            let range = node.text_range();
            let state = &mut transaction.current;
            state.tables.observe(node, open.is_some(), analyzer);
            if matches!(node.kind(), K::SET_STMT | K::RESET_STMT) {
                state.timeouts.apply(node, open.is_some());
                continue;
            }
            let explicit = TransactionStmt::cast(node.clone()).and_then(|stmt| stmt.table_lock());
            let exclusive = explicit.filter(|lock| lock.mode == TableLockMode::AccessExclusive);
            let waits_for_lock = exclusive.is_some_and(|lock| !lock.nowait);
            if !reported_timeout && state.timeouts.missing_for(node, waits_for_lock) {
                analyzer.emit(
                    Diagnostic::warning(
                        "this statement can wait for a lock with no positive lock_timeout or \
                         statement_timeout visible earlier in this file",
                    )
                    .with_code(RuleCode::Mg27)
                    .with_range(range)
                    .with_help("Set lock_timeout before this statement. Inside an explicit transaction, SET LOCAL limits the setting to that transaction."),
                );
                reported_timeout = true;
            }
            match control(node) {
                Some(Control::Begin) => {
                    if open.is_some() {
                        analyzer.emit(
                            Diagnostic::warning(
                                "Postgres ignores a nested BEGIN and the next COMMIT ends \
                                 the outer transaction",
                            )
                            .with_code(RuleCode::Mg21)
                            .with_range(range),
                        );
                    } else {
                        open = Some((range, state.clone()));
                    }
                }
                Some(Control::End { chain, rollback }) => {
                    if let Some((_, initial)) = open.take() {
                        if rollback {
                            *state = initial;
                        } else {
                            state.timeouts.commit();
                            state.tables.commit();
                        }
                        state.first_lock = None;
                        transaction.savepoints.clear();
                        open = chain.then(|| (range, state.clone()));
                    }
                }
                _ if open.is_none() => continue,
                Some(Control::Save(name)) => transaction.savepoints.push((name, state.clone())),
                Some(Control::RollbackTo(name)) => transaction.restore(&name, false),
                Some(Control::Release(name)) => transaction.restore(&name, true),
                None => {
                    if let Some((command, (start, _))) =
                        concurrent_index_command(node).zip(open.as_ref())
                    {
                        analyzer.emit(
                            Diagnostic::warning(format!(
                                "{command} CONCURRENTLY cannot run inside a transaction block and will be rejected by Postgres"
                            ))
                            .with_code(RuleCode::Mg19)
                            .with_range(range)
                            .with_related(RelatedInfo {
                                message: "transaction started here".into(),
                                range: Some(*start),
                            })
                            .with_help("Run this statement outside the transaction if atomicity permits."),
                        );
                        continue;
                    }
                    if state.first_lock.is_none() {
                        if exclusive.is_some() {
                            state.first_lock = Some((range, "explicit table lock"));
                        } else if takes_access_exclusive(node) {
                            state.first_lock = Some((range, "lock-taking DDL"));
                        }
                        continue;
                    }
                    if let Some((origin, label)) = state.first_lock.filter(|_| {
                        may_prolong_lock(node.kind()) || explicit.is_some_and(|lock| !lock.nowait)
                    }) {
                        analyzer.emit(
                            Diagnostic::warning(
                                "this statement may prolong an ACCESS EXCLUSIVE lock acquired \
                                 earlier in the transaction, blocking other readers and writers",
                            )
                            .with_code(RuleCode::Mg31)
                            .with_range(range)
                            .with_related(RelatedInfo {
                                message: label.into(),
                                range: Some(origin),
                            })
                            .with_help("Move independent work outside the transaction if atomicity permits."),
                        );
                    }
                }
            }
        }
        if let Some((range, _)) = open {
            analyzer.emit(
                Diagnostic::warning("transaction is never committed or rolled back")
                    .with_code(RuleCode::Mg20)
                    .with_range(range),
            );
        }
    }
}
