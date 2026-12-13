//! Names visible through WITH queries and derived tables. Projection aliases
//! take precedence over expression names. Keep unnamed slots until positional
//! column aliases have been applied.

use banshee_syntax::{SyntaxKind as K, SyntaxNode, SyntaxToken};

use super::{extract_table_name, nearest_statement_scope, scoped_table_refs};

mod source;
pub(super) use source::jsonb_source;

/// Information about a Common Table Expression.
#[derive(Clone, Debug)]
pub struct CteInfo {
    /// The CTE name.
    pub name: String,
    /// The columns exposed by this CTE (explicit or inferred).
    pub columns: Vec<String>,
}

#[derive(Default)]
pub(crate) struct LocalRelations {
    /// None means parser recovery could not identify a statement.
    pub tables: Option<Vec<String>>,
    pub ctes: Vec<CteInfo>,
    derived: Vec<CteInfo>,
}

impl LocalRelations {
    pub(super) fn at(node: &SyntaxNode) -> Self {
        let ctes = visible_ctes(node)
            .into_iter()
            .map(Projection::info)
            .collect();
        let Some(statement) = nearest_statement_scope(node) else {
            return Self {
                ctes,
                ..Self::default()
            };
        };
        let refs = scoped_table_refs(&statement);
        let tables = refs.iter().filter_map(extract_table_name).collect();
        let derived = refs
            .iter()
            .filter_map(derived_table)
            .map(Projection::info)
            .collect();
        Self {
            tables: Some(tables),
            ctes,
            derived,
        }
    }

    pub(crate) fn is_cte(&self, name: &str) -> bool {
        self.ctes.iter().any(|cte| same_identifier(&cte.name, name))
    }

    pub(crate) fn columns(&self, name: &str) -> Option<&[String]> {
        self.derived
            .iter()
            .chain(&self.ctes)
            .find(|relation| same_identifier(&relation.name, name))
            .map(|relation| relation.columns.as_slice())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.derived.is_empty() && self.ctes.is_empty()
    }
}

pub(super) fn same_identifier(a: &str, b: &str) -> bool {
    match (
        a.strip_prefix('"').and_then(|s| s.strip_suffix('"')),
        b.strip_prefix('"').and_then(|s| s.strip_suffix('"')),
    ) {
        (Some(x), Some(y)) => x == y,
        (Some(x), None) => x == b.to_ascii_lowercase(),
        (None, Some(y)) => a.to_ascii_lowercase() == y,
        (None, None) => a.eq_ignore_ascii_case(b),
    }
}

fn visible_ctes(node: &SyntaxNode) -> Vec<Projection<'_>> {
    let mut visible = Vec::new();
    for ancestor in node.ancestors() {
        // During error recovery a WITH clause can stand alone, before the
        // parser has found the outer query. Its earlier CTEs still apply.
        let (clause, inside_clause) = match ancestor.kind() {
            K::WITH_CLAUSE => (ancestor, true),
            K::SELECT_STMT | K::INSERT_STMT | K::UPDATE_STMT | K::DELETE_STMT => {
                let Some(clause) = ancestor
                    .children()
                    .find(|child| child.kind() == K::WITH_CLAUSE)
                else {
                    continue;
                };
                if ancestor != node && clause.text_range().contains(node.text_range().start()) {
                    continue;
                }
                (clause, false)
            }
            _ => continue,
        };
        let recursive = clause
            .children_with_tokens()
            .filter_map(|elem| elem.into_token())
            .any(|token| token.kind() == K::RECURSIVE_KW);
        for cte in clause.children().filter(|child| child.kind() == K::CTE) {
            // A non-recursive WITH item sees earlier siblings, never itself
            // or a later sibling. The outer query sees the entire list.
            if !recursive && inside_clause && cte.text_range().end() > node.text_range().start() {
                break;
            }
            if let Some(info) = cte_projection(cte)
                && !visible
                    .iter()
                    .any(|outer: &Projection<'_>| same_identifier(&outer.name, &info.name))
            {
                visible.push(info);
            }
        }
    }
    visible
}

/// Collects CTEs declared directly in a WITH clause.
pub fn collect_cte_info(with_clause: &SyntaxNode) -> Vec<CteInfo> {
    with_clause
        .children()
        .filter(|child| child.kind() == K::CTE)
        .filter_map(cte_projection)
        .map(Projection::info)
        .collect()
}

/// Finds CTE columns for a given CTE name in scope.
pub fn find_cte_columns(node: &SyntaxNode, cte_name: &str) -> Vec<String> {
    visible_ctes(node)
        .into_iter()
        .find(|info| same_identifier(&info.name, cte_name))
        .map(|projection| projection.info().columns)
        .unwrap_or_default()
}

fn is_name(token: &SyntaxToken) -> bool {
    matches!(token.kind(), K::IDENT | K::QUOTED_IDENT)
}

struct Projection<'a> {
    name: String,
    explicit: Vec<String>,
    query: Option<&'a SyntaxNode>,
}

impl Projection<'_> {
    fn info(self) -> CteInfo {
        let mut columns = self.explicit;
        let skip = columns.len();
        if let Some(query) = self.query {
            columns.extend(
                output_slots(query)
                    .into_iter()
                    .skip(skip)
                    .filter_map(|slot| slot.name),
            );
        }
        CteInfo {
            name: self.name,
            columns,
        }
    }
}

fn cte_projection(cte: &SyntaxNode) -> Option<Projection<'_>> {
    let mut names = cte
        .children_with_tokens()
        .filter_map(|elem| elem.into_token())
        .take_while(|token| token.kind() != K::AS_KW)
        .filter(|token| is_name(token))
        .map(|token| token.text().to_string());
    let name = names.next()?;
    Some(Projection {
        name,
        explicit: names.collect(),
        query: cte.children().next(),
    })
}

fn derived_table(table: &SyntaxNode) -> Option<Projection<'_>> {
    let query = table
        .children()
        .find(|node| node.kind() == K::SELECT_STMT)?;
    let name = extract_table_name(table)?;
    let explicit = table
        .children_with_tokens()
        .filter_map(|elem| elem.into_token())
        .filter(|token| token.text_range().start() >= query.text_range().end() && is_name(token))
        .skip(1)
        .map(|token| token.text().to_string())
        .collect();
    Some(Projection {
        name,
        explicit,
        query: Some(query),
    })
}

/// Keep the expression and its output name together so positional aliases
/// and direct JSONB references use the same column numbering.
struct Slot<'a> {
    name: Option<String>,
    expr: Option<&'a SyntaxNode>,
}

fn output_slots(query: &SyntaxNode) -> Vec<Slot<'_>> {
    let Some(list) = query
        .children()
        .find(|node| matches!(node.kind(), K::SELECT_ITEM_LIST | K::RETURNING_CLAUSE))
    else {
        return Vec::new();
    };
    let mut slots = Vec::new();
    if list.kind() == K::SELECT_ITEM_LIST {
        for item in list.children().filter(|node| node.kind() == K::SELECT_ITEM) {
            let alias = item
                .children_with_tokens()
                .filter_map(|elem| elem.into_token())
                .find(|token| is_name(token));
            let expr = item.children().next();
            slots.push(Slot {
                name: alias
                    .map(|token| token.text().to_string())
                    .or_else(|| expr.and_then(expression_name)),
                expr,
            });
        }
    } else {
        // RETURNING emits expressions and alias tokens directly under its
        // clause. Nested commas belong to the expression's own syntax node.
        for elem in list.children_with_tokens() {
            if let Some(expr) = elem.as_node() {
                slots.push(Slot {
                    name: expression_name(expr),
                    expr: Some(expr),
                });
            } else if let Some(token) = elem.as_token()
                && is_name(token)
                && let Some(slot) = slots.last_mut()
            {
                slot.name = Some(token.text().to_string());
            }
        }
    }
    slots
}

fn expression_name(mut expr: &SyntaxNode) -> Option<String> {
    loop {
        match expr.kind() {
            K::CAST_EXPR | K::PAREN_EXPR => expr = expr.children().next()?,
            K::COLUMN_REF => {
                return expr
                    .children_with_tokens()
                    .filter_map(|elem| elem.into_token())
                    .filter(|token| is_name(token))
                    .last()
                    .map(|token| token.text().to_string());
            }
            K::FUNC_CALL => {
                if let Some(call) = expr
                    .children()
                    .next()
                    .filter(|node| node.kind() == K::FUNC_CALL)
                    && expr.first_token() == call.first_token()
                {
                    expr = call;
                    continue;
                }
                let name = expr
                    .children_with_tokens()
                    .filter_map(|elem| elem.into_token())
                    .take_while(|token| token.kind() != K::L_PAREN)
                    .filter(|token| !token.kind().is_trivia())
                    .last()?;
                return Some(if name.kind() == K::QUOTED_IDENT {
                    name.text().to_string()
                } else {
                    name.text().to_ascii_lowercase()
                });
            }
            // A reference inside a computed expression is not its output name.
            _ => return None,
        }
    }
}
