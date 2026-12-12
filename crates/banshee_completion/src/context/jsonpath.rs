//! Bind the JSONPath literal under the cursor to a direct SQL column.
//! Incomplete strings can be error siblings outside the statement, so resolve
//! the relation from the operator or argument separator, never from raw SQL.

use banshee_syntax::{SyntaxKind as K, SyntaxNode, SyntaxToken};
use text_size::TextSize;

use super::{extract_qualified_column, jsonb_table};
use crate::generators::{JsonbArgCompletion, get_jsonb_arg_completion};
use crate::types::CompletionContext;

pub(crate) struct JsonPathColumn {
    pub table: String,
    pub column: String,
}

pub(super) fn detect(
    token: &SyntaxToken,
    offset: TextSize,
) -> Option<(CompletionContext, Option<JsonPathColumn>)> {
    let content = (token.parent().kind() == K::JSONPATH_CONTENT).then(|| token.parent());
    let (opening, end) = if let Some(content) = content {
        (content.first_token()?, content.text_range().end())
    } else if matches!(token.kind(), K::STRING | K::ERROR) && token.text().starts_with('\'') {
        (token, token.text_range().end())
    } else {
        return None;
    };
    if offset <= opening.text_range().start()
        || offset > end
        || (offset == end && token.kind() != K::ERROR)
    {
        return None;
    }
    let separator = std::iter::successors(opening.prev_token(), |t| t.prev_token())
        .find(|t| !t.kind().is_trivia())?;
    let expr = separator.parent();
    let base = match separator.kind() {
        K::AT_QUESTION | K::AT_AT => expr.children().next(),
        K::COMMA if is_path_argument(expr, separator) => expr.children().next(),
        _ => return None,
    };
    let len = usize::from(offset - opening.text_range().start());
    let text = content.map(|node| node.text().to_string());
    let literal = text.as_deref().unwrap_or_else(|| token.text());
    let prefix = crate::complete::safe_slice_to(literal, len).strip_prefix('\'')?;
    let current_path = prefix.replace("''", "'");
    let column = base
        .filter(|base| base.kind() == K::COLUMN_REF)
        .and_then(|base| {
            let (qualifier, column) = extract_qualified_column(base);
            Some(JsonPathColumn {
                table: jsonb_table(expr, qualifier)?,
                column,
            })
        });
    Some((CompletionContext::JsonPath { current_path }, column))
}

fn is_path_argument(call: &SyntaxNode, separator: &SyntaxToken) -> bool {
    if call.kind() != K::FUNC_CALL {
        return false;
    }
    let mut tokens = call
        .children_with_tokens()
        .filter_map(|elem| elem.into_token())
        .filter(|token| !token.kind().is_trivia());
    let Some(first) = tokens.next() else {
        return false;
    };
    let name = if first.text().eq_ignore_ascii_case("pg_catalog")
        && tokens.next().is_some_and(|t| t.kind() == K::DOT)
    {
        let Some(name) = tokens.next() else {
            return false;
        };
        name
    } else {
        first
    };
    matches!(
        get_jsonb_arg_completion(name.text(), 1),
        Some(JsonbArgCompletion::JsonPath)
    ) && tokens.next().is_some_and(|t| t.kind() == K::L_PAREN)
        && tokens.find(|t| t.kind() == K::COMMA) == Some(separator)
}
