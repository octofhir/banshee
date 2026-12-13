//! Bind a JSONPath or extraction-key literal to its source SQL column.
//! Incomplete strings can be error siblings outside the statement, so resolve
//! the relation from the operator or argument separator, never from raw SQL.

use banshee_syntax::{SyntaxKind as K, SyntaxNode, SyntaxToken};
use text_size::TextSize;

use super::{extract_qualified_column, projection::jsonb_source};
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
    let argument = match separator.kind() {
        K::AT_QUESTION | K::AT_AT => Argument::JsonPath,
        K::COMMA => argument(expr, separator)?,
        _ => return None,
    };
    let base = expr.children().next();
    let len = usize::from(offset - opening.text_range().start());
    let text = content.map(|node| node.text().to_string());
    let literal = text.as_deref().unwrap_or_else(|| token.text());
    let prefix = crate::complete::safe_slice_to(literal, len).strip_prefix('\'')?;
    let current_path = prefix.replace("''", "'");
    let column = base
        .filter(|base| base.kind() == K::COLUMN_REF)
        .and_then(|base| {
            let (qualifier, column) = extract_qualified_column(base);
            jsonb_source(expr, qualifier.as_deref(), &column)
        });
    match argument {
        Argument::JsonPath => Some((CompletionContext::JsonPath { current_path }, column)),
        Argument::Key(index) => {
            let source = column?;
            let mut path = preceding_keys(expr, separator, index - 1)?;
            path.push(current_path);
            Some((
                CompletionContext::JsonbField {
                    table: Some(source.table),
                    column: source.column,
                    path,
                },
                None,
            ))
        }
    }
}

// Only ordinary string constants before the cursor contribute path segments.
// A nested expression can contain commas of its own.
fn preceding_keys(call: &SyntaxNode, separator: &SyntaxToken, count: usize) -> Option<Vec<String>> {
    let mut path = Vec::with_capacity(count + 1);
    for arg in call.children().skip(1).take(count) {
        if arg.kind() != K::LITERAL || arg.text_range().end() > separator.text_range().start() {
            return None;
        }
        let mut tokens = arg
            .children_with_tokens()
            .filter_map(|elem| elem.into_token())
            .filter(|token| !token.kind().is_trivia());
        let key = tokens.next()?;
        if key.kind() != K::STRING || tokens.next().is_some() {
            return None;
        }
        let text = key.text().strip_prefix('\'')?.strip_suffix('\'')?;
        path.push(text.replace("''", "'"));
    }
    (path.len() == count).then_some(path)
}

enum Argument {
    JsonPath,
    Key(usize),
}

fn argument(call: &SyntaxNode, separator: &SyntaxToken) -> Option<Argument> {
    if call.kind() != K::FUNC_CALL {
        return None;
    }
    let mut tokens = call
        .children_with_tokens()
        .filter_map(|elem| elem.into_token())
        .filter(|token| !token.kind().is_trivia());
    let first = tokens.next()?;
    let name = if first.text().eq_ignore_ascii_case("pg_catalog") && tokens.next()?.kind() == K::DOT
    {
        tokens.next()?
    } else {
        first
    };
    if tokens.next()?.kind() != K::L_PAREN {
        return None;
    }
    let index = tokens
        .filter(|token| token.kind() == K::COMMA)
        .position(|comma| comma == separator)?
        + 1;
    match get_jsonb_arg_completion(name.text(), index)? {
        JsonbArgCompletion::JsonPath => Some(Argument::JsonPath),
        JsonbArgCompletion::PathKeys
            if name.text().eq_ignore_ascii_case("jsonb_extract_path")
                || name.text().eq_ignore_ascii_case("jsonb_extract_path_text") =>
        {
            Some(Argument::Key(index))
        }
        _ => None,
    }
}
