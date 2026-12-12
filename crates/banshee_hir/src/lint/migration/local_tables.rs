//! Same-file exemptions for MG04, MG05 and MG16. A later CREATE, a
//! conditional CREATE or a different schema never proves a target is new.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::has_token_kind;
use crate::analyze::{Analyzer, Diagnostic, RuleCode};
use banshee_syntax::ast::{
    AlterActionKind, AlterStmt, AstNode, CopyStmt, CreateTableStmt, DropStmt, InsertStmt,
    MergeStmt, TableName, TableRef,
};
use banshee_syntax::{SyntaxKind as K, SyntaxNode};

/// Keep each component separate so a dot inside quotes stays within one name.
type Relation = Vec<String>;

fn relation(name: TableName) -> Relation {
    name.name_parts()
        .map(|token| {
            if token.kind() == K::QUOTED_IDENT {
                token
                    .text()
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or(token.text())
                    .replace("\"\"", "\"")
            } else {
                token.text().to_ascii_lowercase()
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
struct Table {
    empty: bool,
    drop_on_commit: bool,
}

/// Savepoints and BEGIN share the current map until a table changes.
#[derive(Clone, Default)]
pub(super) struct LocalTables {
    known: Arc<BTreeMap<Relation, Table>>,
    local_search_path: bool,
}

impl LocalTables {
    pub(super) fn observe(
        &mut self,
        node: &SyntaxNode,
        in_transaction: bool,
        analyzer: &mut Analyzer<'_>,
    ) {
        match node.kind() {
            K::CREATE_TABLE_STMT => {
                let Some(stmt) = CreateTableStmt::cast(node.clone()) else {
                    return;
                };
                if !stmt.if_not_exists()
                    && let Some(name) = stmt.name().map(relation).filter(|name| !name.is_empty())
                {
                    let drop_on_commit = stmt.is_temporary()
                        && has_token_kind(node, K::COMMIT_KW)
                        && has_token_kind(node, K::DROP_KW);
                    if !drop_on_commit || in_transaction {
                        Arc::make_mut(&mut self.known).insert(
                            name,
                            Table {
                                empty: stmt.as_query().is_none(),
                                drop_on_commit,
                            },
                        );
                    }
                }
            }
            K::ALTER_STMT => self.alter(node, analyzer),
            K::DROP_STMT => self.drop_table(node, analyzer),
            K::SET_STMT | K::RESET_STMT => self.setting(node, in_transaction),
            _ if self.known.is_empty() => {}
            K::INSERT_STMT | K::MERGE_STMT | K::SELECT_STMT | K::UPDATE_STMT | K::DELETE_STMT => {
                // Include data-modifying CTEs.
                for statement in node.descendants() {
                    match statement.kind() {
                        K::INSERT_STMT => {
                            if let Some(TableRef::Table(name)) =
                                InsertStmt::cast(statement.clone()).and_then(|stmt| stmt.table())
                            {
                                self.populate(relation(name));
                            }
                        }
                        K::MERGE_STMT if has_token_kind(statement, K::INSERT_KW) => {
                            if let Some(name) =
                                MergeStmt::cast(statement.clone()).and_then(|stmt| stmt.target())
                            {
                                self.populate(relation(name));
                            }
                        }
                        _ => {}
                    }
                }
            }
            K::COPY_STMT => {
                if let Some(name) =
                    CopyStmt::cast(node.clone()).and_then(|stmt| stmt.import_table())
                {
                    self.populate(relation(name));
                }
            }
            _ => {}
        }
    }

    /// A search path change can make an unqualified name refer to another
    /// schema. A SET LOCAL reverts on commit, so forget those names twice.
    fn setting(&mut self, node: &SyntaxNode, in_transaction: bool) {
        let mut tokens = node
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|token| !token.kind().is_trivia())
            .skip(1)
            .peekable();
        let local = tokens
            .next_if(|token| token.kind() == K::LOCAL_KW)
            .is_some();
        if local && !in_transaction {
            return;
        }
        tokens.next_if(|token| token.text().eq_ignore_ascii_case("session"));
        let Some(name) = tokens.next() else { return };
        if name
            .text()
            .trim_matches('"')
            .eq_ignore_ascii_case("search_path")
            || matches!(name.kind(), K::ALL_KW | K::SCHEMA_KW)
        {
            self.local_search_path = local;
            Arc::make_mut(&mut self.known).retain(|name, _| name.len() > 1);
        }
    }

    pub(super) fn commit(&mut self) {
        if self.local_search_path || self.known.values().any(|t| t.drop_on_commit) {
            Arc::make_mut(&mut self.known).retain(|name, table| {
                !table.drop_on_commit && (!self.local_search_path || name.len() > 1)
            });
        }
        self.local_search_path = false;
    }

    fn populate(&mut self, target: Relation) {
        let tables = Arc::make_mut(&mut self.known);
        if target.len() == 1 {
            for (name, status) in tables {
                if name.last() == target.last() {
                    status.empty = false;
                }
            }
        } else if let Some(last) = target.last() {
            // An unqualified CREATE may have used this schema's search path.
            if let Some(status) = tables.get_mut(std::slice::from_ref(last)) {
                status.empty = false;
            }
            if let Some(status) = tables.get_mut(&target) {
                status.empty = false;
            }
        }
    }

    fn alter(&mut self, node: &SyntaxNode, analyzer: &mut Analyzer<'_>) {
        let Some(stmt) = AlterStmt::cast(node.clone()) else {
            return;
        };
        let Some(name) = stmt.table().map(relation) else {
            return;
        };
        if stmt.is_rename() && !stmt.renames_subobject() {
            Arc::make_mut(&mut self.known).remove(&name);
        }
        let table = self.known.get(&name);
        for action in stmt.actions() {
            let finding = match action.kind() {
                AlterActionKind::DropColumn if table.is_none() => Diagnostic::warning(
                    "DROP COLUMN destroys the column's data and breaks dependent objects",
                )
                .with_code(RuleCode::Mg05),
                AlterActionKind::AddColumn if !table.is_some_and(|t| t.empty) => {
                    let Some(col) = action.added_column() else {
                        continue;
                    };
                    if !col.is_not_null()
                        || col.default_expr().is_some()
                        || has_token_kind(col.syntax(), K::GENERATED_KW)
                    {
                        continue;
                    }
                    Diagnostic::warning("ADD COLUMN NOT NULL without a DEFAULT fails on a table that already has rows")
                        .with_code(RuleCode::Mg04)
                }
                _ => continue,
            };
            analyzer.emit(finding.with_range(action.syntax().text_range()));
        }
    }

    fn drop_table(&mut self, node: &SyntaxNode, analyzer: &mut Analyzer<'_>) {
        let Some(stmt) =
            DropStmt::cast(node.clone()).filter(|stmt| stmt.object_kind() == Some(K::TABLE_KW))
        else {
            return;
        };
        let mut all_new = true;
        for name in stmt.names().map(relation) {
            all_new &= Arc::make_mut(&mut self.known).remove(&name).is_some();
        }
        if !all_new {
            analyzer.emit(
                Diagnostic::warning("DROP TABLE destroys the table and everything depending on it")
                    .with_code(RuleCode::Mg16)
                    .with_range(node.text_range()),
            );
        }
    }
}
