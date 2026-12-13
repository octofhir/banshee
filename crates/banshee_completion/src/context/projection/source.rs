//! Resolve a direct JSONB projection to the catalog column that supplies its shape.
//! Ambiguous inputs, set operations and computed values have no proven origin.

use banshee_syntax::{SyntaxKind as K, SyntaxNode};

use super::super::{
    JsonPathColumn, bound_table, extract_qualified_column, extract_table_ref_parts,
    nearest_statement_scope, scoped_table_refs,
};
use super::{Projection, derived_table, is_name, output_slots, same_identifier, visible_ctes};

pub(in crate::context) fn jsonb_source(
    node: &SyntaxNode,
    qualifier: Option<&str>,
    column: &str,
) -> Option<JsonPathColumn> {
    let mut cursor = node.clone();
    let mut qualifier = qualifier.map(str::to_owned);
    let mut column = column.to_owned();
    // Bound work for recursive WITH clauses and very long chains of renames.
    for depth in 0..32 {
        let statement = nearest_statement_scope(&cursor)?;
        let refs = scoped_table_refs(&statement);
        // Users can type a qualified expression before they add FROM.
        // Never apply this fallback inside a projected expression.
        if depth == 0 && refs.is_empty() {
            let table = qualifier?;
            return (!visible_ctes(&cursor)
                .iter()
                .any(|cte| same_identifier(&cte.name, &table)))
            .then_some(JsonPathColumn { table, column });
        }
        let table = bound_table(&statement, &refs, qualifier.as_deref())?;
        let name = extract_table_ref_parts(table).0?;
        let projection = if let Some(derived) = derived_table(table) {
            derived
        } else {
            let aliases: Vec<_> = table
                .children_with_tokens()
                .filter_map(|elem| elem.into_token())
                .skip_while(|token| token.kind() != K::L_PAREN)
                .filter(|token| is_name(token))
                .map(|token| token.text().to_owned())
                .collect();
            let Some(mut cte) = visible_ctes(&cursor)
                .into_iter()
                .find(|cte| same_identifier(&cte.name, &name))
            else {
                // Positional aliases on a physical table need catalog ordinals.
                return aliases.is_empty().then_some(JsonPathColumn {
                    table: name,
                    column,
                });
            };
            // FROM q AS t(doc) overrides the first name declared by WITH q(...).
            let replaced = aliases.len().min(cte.explicit.len());
            cte.explicit.splice(..replaced, aliases);
            cte
        };
        cursor = projection.direct_column(&column)?.clone();
        (qualifier, column) = extract_qualified_column(&cursor);
    }
    None
}

impl<'a> Projection<'a> {
    fn direct_column(self, column: &str) -> Option<&'a SyntaxNode> {
        let query = self.query?;
        if query
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .any(|token| matches!(token.kind(), K::UNION_KW | K::INTERSECT_KW | K::EXCEPT_KW))
        {
            return None;
        }
        let mut found = None;
        for (index, slot) in output_slots(query).into_iter().enumerate() {
            let mut expr = slot.expr?;
            while expr.kind() == K::PAREN_EXPR {
                expr = expr.children().next()?;
            }
            // A wildcard may contribute more than one slot, including a duplicate.
            if expr.kind() == K::STAR_EXPR {
                return None;
            }
            let name = self.explicit.get(index).or(slot.name.as_ref());
            if name.is_some_and(|name| same_identifier(name, column)) {
                if found.is_some() || expr.kind() != K::COLUMN_REF {
                    return None;
                }
                found = Some(expr);
            }
        }
        found
    }
}
