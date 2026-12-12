//! Conservative evidence for MG06 widening exemptions. The public map keeps
//! its bare table.column keys. A key shared by distinct qualified identities
//! cannot establish a single original type.

use std::collections::{BTreeMap, btree_map::Entry};

use banshee_syntax::ast::{
    AlterActionKind, AlterStmt, AlterTableAction, AstNode, ColumnDef, CreateTableStmt, DropStmt,
    TableName, TypeName,
};
use banshee_syntax::{SyntaxKind as K, SyntaxNode, SyntaxToken};

use super::{Relation, base_type, has_token_kind, identifier, local_tables, relation, transaction};
use crate::{MigrationColumn, MigrationColumns};

#[derive(Default)]
struct Evidence {
    table: Relation,
    column: String,
    info: MigrationColumn,
    declared_at: usize,
}

impl Evidence {
    fn forget_type(&mut self) {
        self.info.original_type.clear();
        self.info.original_type_text.clear();
    }
}

fn key(table: &TableName, column: &SyntaxToken) -> Option<String> {
    Some(format!(
        "{}.{}",
        table.name()?.text().to_ascii_lowercase(),
        column.text().to_ascii_lowercase()
    ))
}

#[derive(Default)]
struct History {
    columns: BTreeMap<String, Evidence>,
    retired: BTreeMap<Relation, usize>,
    path_changed: usize,
    local_search_path: bool,
    step: usize,
}

impl History {
    fn declare(&mut self, table: &TableName, column: ColumnDef) {
        let (Some(name), Some(ty)) = (column.name(), column.type_name()) else {
            return;
        };
        let Some(key) = key(table, &name) else { return };
        match self.columns.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(Evidence {
                    table: relation(table),
                    column: identifier(&name),
                    declared_at: self.step,
                    info: MigrationColumn {
                        original_type: base_type(&ty),
                        original_type_text: ty.text().to_ascii_lowercase(),
                        type_changes: 0,
                    },
                });
            }
            // A second declaration or a definition following a type change
            // cannot be used to prove the earlier conversion safe.
            Entry::Occupied(mut entry) => entry.get_mut().forget_type(),
        }
    }

    fn alter(&mut self, stmt: AlterStmt, allow_definitions: bool) {
        let Some(table) = stmt.table() else { return };
        if stmt.is_rename() && !has_token_kind(stmt.syntax(), K::CONSTRAINT_KW) {
            self.retired.insert(relation(&table), self.step);
        }
        for action in stmt.actions() {
            if action.kind() == AlterActionKind::AddColumn
                && allow_definitions
                && !has_token_kind(action.syntax(), K::IF_KW)
                && let Some(column) = action.added_column()
            {
                self.declare(&table, column);
            }
            let retype = action.changes_type();
            if !retype && action.kind() != AlterActionKind::DropColumn {
                continue;
            }
            let Some(name) = action.target_name() else {
                continue;
            };
            let Some(key) = key(&table, &name) else {
                continue;
            };
            let entry = self.columns.entry(key).or_default();
            if retype {
                entry.info.type_changes += 1;
            }
            if !retype
                || entry.table != relation(&table)
                || entry.column != identifier(&name)
                || (entry.table.len() == 1 && self.path_changed > entry.declared_at)
                || self
                    .retired
                    .get(&entry.table)
                    .is_some_and(|&at| at > entry.declared_at)
            {
                entry.forget_type();
            }
        }
    }

    fn file(&mut self, root: &SyntaxNode) {
        let allow_definitions = !root.children().any(transaction::rolls_back);
        for node in root.children() {
            self.step += 1;
            match node.kind() {
                K::SET_STMT | K::RESET_STMT => {
                    if let Some(local) = local_tables::search_path_change(node) {
                        self.local_search_path = local;
                        self.path_changed = self.step;
                    }
                }
                K::TRANSACTION_STMT if self.local_search_path && transaction::ends(node) => {
                    self.local_search_path = false;
                    self.path_changed = self.step;
                }
                K::CREATE_TABLE_STMT if allow_definitions => {
                    let Some(stmt) = CreateTableStmt::cast(node.clone()) else {
                        continue;
                    };
                    if !stmt.if_not_exists()
                        && !stmt.is_temporary()
                        && let Some(table) = stmt.name()
                    {
                        for column in stmt.columns() {
                            self.declare(&table, column);
                        }
                    }
                }
                K::DROP_STMT => {
                    if let Some(drop) = DropStmt::cast(node.clone())
                        .filter(|stmt| stmt.object_kind() == Some(K::TABLE_KW))
                    {
                        for name in drop.names() {
                            self.retired.insert(relation(&name), self.step);
                        }
                    }
                }
                K::ALTER_STMT => {
                    if let Some(stmt) = AlterStmt::cast(node.clone()) {
                        self.alter(stmt, allow_definitions);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Fold parsed files in migration order. Known types are retained only when
/// one earlier unconditional definition can be identified for the bare key.
/// Scripts containing rollbacks are not used as sources of new definitions.
pub fn collect_migration_columns(roots: &[SyntaxNode]) -> MigrationColumns {
    let mut history = History::default();
    for root in roots {
        history.file(root);
    }
    history
        .columns
        .into_iter()
        .map(|(key, entry)| (key, entry.info))
        .collect()
}

pub(super) fn is_widening_only(action: &AlterTableAction, columns: &MigrationColumns) -> bool {
    // Even an apparently wider target can discard every value via USING.
    if has_token_kind(action.syntax(), K::USING_KW) {
        return false;
    }
    let Some(table) = action
        .syntax()
        .parent()
        .cloned()
        .and_then(AlterStmt::cast)
        .and_then(|stmt| stmt.table())
    else {
        return false;
    };
    let (Some(target), Some(new_ty)) = (action.target_name(), action.new_type()) else {
        return false;
    };
    let Some(info) = key(&table, &target).and_then(|key| columns.get(&key)) else {
        return false;
    };
    info.type_changes == 1 && !info.original_type.is_empty() && is_safe_widening(info, &new_ty)
}

/// Whether changing a column from `old` to `new_ty` is a backward-compatible
/// widening (existing data still fits, readers still get a compatible value).
/// Conservative: anything not provably widening returns `false`.
fn is_safe_widening(old: &MigrationColumn, new_ty: &TypeName) -> bool {
    if new_ty.is_array() || old.original_type_text.contains('[') {
        return false;
    }
    let new_base = base_type(new_ty);
    let old_base = old.original_type.as_str();

    // Integer widening ladder: smallint < integer < bigint.
    let int_rank = |b: &str| match b {
        "smallint" | "int2" => Some(1u8),
        "integer" | "int" | "int4" => Some(2),
        "bigint" | "int8" => Some(3),
        _ => None,
    };
    if let (Some(o), Some(n)) = (int_rank(old_base), int_rank(&new_base)) {
        return n >= o;
    }

    // Floating point: real < double precision.
    let float_rank = |b: &str| match b {
        "real" | "float4" => Some(1u8),
        "double precision" | "float8" => Some(2),
        _ => None,
    };
    if let (Some(o), Some(n)) = (float_rank(old_base), float_rank(&new_base)) {
        return n >= o;
    }

    let is_charlike = |b: &str| matches!(b, "char" | "character" | "varchar" | "character varying");
    // char/varchar(n) → text is always a widening (text is unbounded).
    if is_charlike(old_base) && new_base == "text" {
        return true;
    }
    // varchar(n) → varchar(m) with m >= n (or unbounded) is a widening.
    if is_charlike(old_base) && matches!(new_base.as_str(), "varchar" | "character varying") {
        return length_nondecreasing(&old.original_type_text, &new_ty.text().to_ascii_lowercase());
    }
    false
}

/// The `(n)` length modifier of a declared type, if any (`varchar(50)` → 50).
fn type_length(text: &str) -> Option<u64> {
    text.split('(')
        .nth(1)?
        .split(')')
        .next()?
        .trim()
        .parse()
        .ok()
}

/// Whether `new`'s length is >= `old`'s, treating a missing modifier as unbounded.
fn length_nondecreasing(old: &str, new: &str) -> bool {
    match (type_length(old), type_length(new)) {
        (_, None) => true,            // new is unbounded
        (None, Some(_)) => false,     // old unbounded, new bounded → narrowing
        (Some(o), Some(n)) => n >= o, // both bounded
    }
}
