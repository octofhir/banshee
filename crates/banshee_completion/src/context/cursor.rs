//! Cursor lookup on a cached SQL tree. Descend iteratively through overlapping
//! children. Starting at the nearer edge keeps typing at either end cheap,
//! even when the document contains many unrelated statements.

use banshee_syntax::{SyntaxNode, SyntaxToken};
use text_size::TextSize;

fn near_end(node: &SyntaxNode, offset: TextSize) -> bool {
    let range = node.text_range();
    offset - range.start() > range.end() - offset
}

/// At a token boundary prefer the token just typed. Empty recovery nodes
/// have no token, so ignore them during this descent.
fn token_at(mut node: &SyntaxNode, offset: TextSize) -> Option<&SyntaxToken> {
    loop {
        let child = if near_end(node, offset) {
            std::iter::successors(node.last_child_or_token(), |elem| {
                elem.prev_sibling_or_token()
            })
            .find(|elem| {
                let range = elem.text_range();
                !range.is_empty() && range.start() < offset
            })?
        } else {
            node.children_with_tokens().find(|elem| {
                let range = elem.text_range();
                !range.is_empty() && range.end() >= offset
            })?
        };
        if let Some(token) = child.into_token() {
            return Some(token);
        }
        node = child.into_node()?;
    }
}

pub(super) fn find_token_at_offset(root: &SyntaxNode, offset: TextSize) -> Option<SyntaxToken> {
    let end = root.text_range().end();
    let token = token_at(root, offset.min(end))?;
    if !token.kind().is_trivia() {
        return Some(token.clone());
    }
    let previous = |token: &SyntaxToken| {
        let start = token.text_range().start();
        (start > root.text_range().start())
            .then(|| token_at(root, start))
            .flatten()
    };
    // Empty parser recovery siblings can interrupt prev_token().
    let prior = if offset > end {
        Some(token)
    } else {
        token.prev_token().or_else(|| previous(token))
    };
    let significant = std::iter::successors(prior, |t| t.prev_token().or_else(|| previous(t)))
        .find(|t| !t.kind().is_trivia());
    Some(significant.or(prior).unwrap_or(token).clone())
}

/// At a shared node boundary the next clause (including an empty clause)
/// wins. At end of input stay inside the deepest clause being edited.
pub(super) fn find_node_at_offset(mut node: &SyntaxNode, offset: TextSize) -> Option<SyntaxNode> {
    if !node.text_range().contains_inclusive(offset) {
        return None;
    }
    loop {
        let next = if near_end(node, offset) {
            std::iter::successors(node.last_child(), |child| child.prev_sibling())
                .find(|child| child.text_range().start() <= offset)
        } else {
            node.children()
                .take_while(|child| child.text_range().start() <= offset)
                .last()
        };
        match next {
            Some(child) if child.text_range().end() >= offset => node = child,
            _ => return Some(node.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Finds the token at or immediately before the given offset.
    fn reference_token(root: &SyntaxNode, offset: TextSize) -> Option<SyntaxToken> {
        // Try to find a token that contains the offset
        let mut best_token: Option<SyntaxToken> = None;
        let mut best_non_trivia: Option<SyntaxToken> = None;

        for token in root
            .descendants_with_tokens()
            .filter_map(|it| it.into_token())
        {
            let range = token.text_range();
            if range.contains(offset) || range.end() == offset {
                if token.kind().is_trivia() {
                    return best_non_trivia
                        .or(best_token)
                        .or_else(|| Some(token.clone()));
                }
                return Some(token.clone());
            }
            if range.end() <= offset {
                best_token = Some(token.clone());
                if !token.kind().is_trivia() {
                    best_non_trivia = Some(token.clone());
                }
            }
        }

        best_non_trivia.or(best_token)
    }

    /// Finds the deepest node containing the offset.
    ///
    /// The end is inclusive: a cursor at the end of the text (the common case
    /// while typing) must still resolve to the clause being written.
    fn reference_node(root: &SyntaxNode, offset: TextSize) -> Option<SyntaxNode> {
        root.descendants()
            .filter(|n| n.text_range().contains_inclusive(offset))
            .last()
            .cloned()
    }

    fn compare(sql: &str, offsets: impl Iterator<Item = usize>) {
        let tree = banshee_parser::parse(sql);
        let root = tree.syntax();
        for offset in offsets {
            let cursor = TextSize::new(offset as u32);
            assert_eq!(
                find_token_at_offset(&root, cursor),
                reference_token(&root, cursor),
                "token at {offset} in {sql:?}"
            );
            assert_eq!(
                find_node_at_offset(&root, cursor),
                reference_node(&root, cursor),
                "node at {offset} in {sql:?}"
            );
        }
    }

    #[test]
    fn boundaries_match_the_full_tree_walk() {
        for sql in [
            "",
            "  -- comment\n  ",
            "SELECT 1; SELECT q. FROM q;",
            "SELECT /* comment */  FROM users WHERE ;",
            "WITH t AS (SELECT 1) SELECT t.",
            "SELECT '😀', p.doc @? '$.name[*].fa' FROM people p;",
            "SELECT ((x, , ) FROM t; -- typing\r\nSELECT ",
        ] {
            compare(sql, 0..=sql.len() + 1);
        }
    }

    proptest! {
        #[test]
        fn recovery_points_match_the_full_tree_walk(
            tokens in prop::collection::vec(
                prop::sample::select(vec![" ", "--x\n", "SELECT ", "FROM ", ".", ";", "(", ")", ",", "α", "field", "/*x*/", "'abc", "->", "1", "WITH "]),
                0..50,
            ),
            cursor in 0usize..200,
        ) {
            let sql = tokens.join("");
            compare(&sql, [0, cursor.min(sql.len()), sql.len()].into_iter());
        }
    }
}
