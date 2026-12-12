//! Top-level transaction boundaries shared by the migration rules.
//! PostgreSQL ignores nested BEGIN and keeps earlier locks on ROLLBACK TO.

use banshee_syntax::ast::{AlterActionKind, AlterStmt, AstNode, CreateIndexStmt, DropStmt};
use banshee_syntax::{SyntaxKind as K, SyntaxNode};
use text_size::TextRange;

use super::super::{Rule, is_statement};
use crate::analyze::{Analyzer, BuiltinLintPack, Diagnostic, RelatedInfo, RuleCode};

enum Control {
    Begin,
    End { chain: bool },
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
            return Some(Control::End { chain });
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

pub(super) fn in_open_transaction(stmt: &SyntaxNode, root: &SyntaxNode) -> bool {
    root.children()
        .take_while(|n| n.text_range().start() < stmt.text_range().start())
        .filter_map(control)
        .fold(false, |open, event| match event {
            Control::Begin => true,
            Control::End { chain } => open && chain,
            _ => open,
        })
}

/// Only infer locks for known operations. For example, ADD FOREIGN KEY and
/// VALIDATE CONSTRAINT use weaker modes than ADD/DROP COLUMN.
fn takes_access_exclusive(node: &SyntaxNode) -> bool {
    match node.kind() {
        K::TRUNCATE_STMT => true,
        K::DROP_STMT => {
            DropStmt::cast(node.clone()).is_some_and(|drop| drop.object_kind() == Some(K::TABLE_KW))
        }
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

fn may_prolong_lock(kind: K) -> bool {
    is_statement(kind)
        || matches!(
            kind,
            K::MERGE_STMT | K::COPY_STMT | K::CREATE_INDEX_STMT | K::CALL_STMT | K::DO_STMT
        )
}

#[derive(Default)]
struct Locks {
    first: Option<TextRange>,
    savepoints: Vec<(String, Option<TextRange>)>,
}

impl Locks {
    fn restore(&mut self, name: &str, release: bool) {
        // Duplicate names shadow previous savepoints. RELEASE retains locks,
        // whereas ROLLBACK TO keeps the named savepoint and its lock snapshot.
        if let Some(i) = self.savepoints.iter().rposition(|(n, _)| n == name) {
            if release {
                self.savepoints.truncate(i);
            } else {
                self.first = self.savepoints[i].1;
                self.savepoints.truncate(i + 1);
            }
        }
    }
}

/// Check transaction hygiene and work performed after lock-taking DDL in
/// one pass. Only explicit transactions in this file are observable.
pub(in crate::lint) struct TransactionSafety;

impl Rule for TransactionSafety {
    fn codes(&self) -> &'static [RuleCode] {
        &[
            RuleCode::Mg19,
            RuleCode::Mg20,
            RuleCode::Mg21,
            RuleCode::Mg31,
        ]
    }

    fn group(&self) -> BuiltinLintPack {
        BuiltinLintPack::Migration
    }

    fn run(&self, root: &SyntaxNode, analyzer: &mut Analyzer<'_>) {
        let mut open = None;
        let mut locks = Locks::default();
        for node in root.children() {
            let range = node.text_range();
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
                        open = Some(range);
                    }
                }
                Some(Control::End { chain }) => {
                    open = (open.is_some() && chain).then_some(range);
                    locks = Locks::default();
                }
                _ if open.is_none() => continue,
                Some(Control::Save(name)) => locks.savepoints.push((name, locks.first)),
                Some(Control::RollbackTo(name)) => locks.restore(&name, false),
                Some(Control::Release(name)) => locks.restore(&name, true),
                None if CreateIndexStmt::cast(node.clone())
                    .is_some_and(|stmt| stmt.is_concurrent()) =>
                {
                    analyzer.emit(
                        Diagnostic::warning(
                            "CREATE INDEX CONCURRENTLY cannot run inside a transaction block and \
                             will be rejected by Postgres",
                        )
                        .with_code(RuleCode::Mg19)
                        .with_range(range),
                    );
                }
                None if locks.first.is_none() && takes_access_exclusive(node) => {
                    locks.first = Some(range);
                }
                None => {
                    if let Some(origin) = locks.first.filter(|_| may_prolong_lock(node.kind())) {
                        analyzer.emit(
                            Diagnostic::warning(
                                "this statement may prolong an ACCESS EXCLUSIVE lock held by earlier \
                                 DDL, blocking other readers and writers",
                            )
                            .with_code(RuleCode::Mg31)
                            .with_range(range)
                            .with_related(RelatedInfo {
                                message: "lock-taking DDL".into(),
                                range: Some(origin),
                            })
                            .with_help("Move independent work outside the transaction if atomicity permits."),
                        );
                    }
                }
            }
        }
        if let Some(range) = open {
            analyzer.emit(
                Diagnostic::warning("transaction is never committed or rolled back")
                    .with_code(RuleCode::Mg20)
                    .with_range(range),
            );
        }
    }
}
