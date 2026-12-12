//! Follow unambiguous SQL/JSON accessors in a path prefix. Indices and array
//! wildcards traverse the same element shape. A filter's @ starts at the
//! selected element. Stop at unsupported expressions instead of guessing.

use banshee_syntax::SyntaxKind as K;

use super::{CompletionItem, JsonbSchema, field_item, needs_quoting};

pub(super) fn complete(
    current_path: &str,
    mut schema: &JsonbSchema,
    column: Option<&str>,
) -> Option<Vec<CompletionItem>> {
    let mut offset = 0;
    let mut tokens = banshee_parser::tokenize_jsonpath(current_path)
        .into_iter()
        .map(|token| {
            let start = offset;
            offset += usize::from(token.len);
            (token.kind, &current_path[start..offset])
        })
        .filter(|(kind, _)| *kind != K::JP_WHITESPACE)
        .peekable();
    tokens.next_if(|(kind, _)| matches!(kind, K::JP_LAX_KW | K::JP_STRICT_KW));
    if tokens.next()?.0 != K::JP_DOLLAR {
        return None;
    }

    let mut path = Vec::new();
    let prefix = loop {
        match tokens.next()?.0 {
            K::JP_DOT => {
                let Some((kind, key)) = tokens.next() else {
                    break "";
                };
                let key = if kind == K::JP_STRING_LIT {
                    key.strip_prefix('"')?.strip_suffix('"')?
                } else if key.starts_with(|c: char| c.is_alphabetic() || c == '_') {
                    if tokens.peek().is_none() {
                        break key;
                    }
                    key
                } else {
                    return None;
                };
                schema = schema.find_field(key)?.nested.as_deref()?;
                path.push(key.to_owned());
            }
            K::JP_L_BRACKET => {
                let (kind, index) = tokens.next()?;
                if !matches!(kind, K::JP_NUMBER_LIT | K::JP_STAR | K::JP_LAST_KW)
                    || tokens.next()?.0 != K::JP_R_BRACKET
                {
                    return None;
                }
                path.push(index.to_owned());
            }
            K::JP_QUESTION => {
                if tokens.next()?.0 != K::JP_L_PAREN || tokens.next()?.0 != K::JP_AT {
                    return None;
                }
            }
            _ => return None,
        }
    };
    let prefix = prefix.to_lowercase();
    Some(
        schema
            .fields
            .iter()
            .filter(|field| field.name.to_lowercase().starts_with(&prefix))
            .filter(|field| !field.name.chars().any(char::is_control))
            .map(|field| {
                let mut item = field_item(field, &path, column);
                if needs_quoting(&field.name) {
                    // The JSON string is itself inside an ordinary SQL string.
                    let key = field
                        .name
                        .replace('\\', "\\\\")
                        .replace('"', "\\\"")
                        .replace('\'', "''");
                    item.insert_text = Some(format!("\"{key}\""));
                }
                item
            })
            .collect(),
    )
}
