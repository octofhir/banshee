//! Shared syntax types for the Banshee SQL stack.
//!
//! This crate defines syntax kinds, tokens, and the `Parse` container that
//! wraps a CST plus parse errors. `SourceIndex` maps byte offsets to positions
//! in the original text independently of parsing.
//!
//! # Stability
//!
//! Pre-1.0. The intended public surface is the crate-root re-exports
//! (`Parse`, `ParseError`, `SourceIndex`, `SourcePosition`, `SyntaxKind`,
//! `SyntaxNode`, `SyntaxToken`, `Token`)
//! and the `ast` module. Anything else reachable may change without a semver
//! bump.
//!
//! # Usage
//!
//! ```ignore
//! let parse = banshee_parser::parse("SELECT 1");
//! let root = parse.syntax();
//! assert_eq!(root.kind(), banshee_syntax::SyntaxKind::SELECT_STMT);
//! ```

pub mod ast;
mod source_index;
mod syntax_kind;

pub use source_index::{SourceIndex, SourcePosition};
pub use syntax_kind::{SyntaxKind, is_postgres_keyword, keyword_from_str};

use cstree::{
    green::GreenNode,
    interning::TokenInterner,
    syntax::{ResolvedNode, ResolvedToken},
};
use std::sync::Arc;
use text_size::{TextRange, TextSize};

pub type SyntaxNode = ResolvedNode<SyntaxKind>;
pub type SyntaxToken = ResolvedToken<SyntaxKind>;

/// Returns the payload of an inline lint directive in a SQL comment.
/// An empty payload denotes a bare `noqa`.
pub fn noqa_payload(comment: &str) -> Option<&str> {
    let inner = if let Some(rest) = comment.strip_prefix("/*") {
        rest.strip_suffix("*/")?
    } else if comment.starts_with("--") {
        comment.rsplit("--").next()?
    } else {
        return None;
    };
    let rest = inner.trim().strip_prefix("noqa")?.trim();
    if rest.is_empty() {
        return Some("");
    }
    let payload = rest.strip_prefix(':')?.trim();
    (!payload.is_empty()).then_some(payload)
}

/// A node-or-token element of the syntax tree (re-exported for consumers that
/// walk `descendants_with_tokens` without depending on `cstree` directly).
pub use cstree::util::NodeOrToken;

#[must_use]
#[derive(Clone)]
pub struct Parse {
    green: GreenNode,
    errors: Vec<ParseError>,
    interner: Arc<TokenInterner>,
}

impl Parse {
    pub fn new(green: GreenNode, errors: Vec<ParseError>, interner: Arc<TokenInterner>) -> Self {
        Self {
            green,
            errors,
            interner,
        }
    }

    pub fn syntax(&self) -> SyntaxNode {
        SyntaxNode::new_root_with_resolver(self.green.clone(), self.interner.clone())
    }

    pub fn green(&self) -> &GreenNode {
        &self.green
    }

    pub fn errors(&self) -> &[ParseError] {
        &self.errors
    }

    pub fn interner(&self) -> &Arc<TokenInterner> {
        &self.interner
    }

    pub fn ok(self) -> Result<Parse, Vec<ParseError>> {
        if self.errors.is_empty() {
            Ok(self)
        } else {
            Err(self.errors)
        }
    }
}

impl std::fmt::Debug for Parse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parse")
            .field("errors", &self.errors)
            .finish_non_exhaustive()
    }
}

#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub range: TextRange,
}

impl ParseError {
    pub fn new(message: impl Into<String>, range: TextRange) -> Self {
        Self {
            message: message.into(),
            range,
        }
    }

    pub fn at_offset(message: impl Into<String>, offset: TextSize) -> Self {
        Self::new(message, TextRange::empty(offset))
    }
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "error at {}..{}: {}",
            u32::from(self.range.start()),
            u32::from(self.range.end()),
            self.message
        )
    }
}

impl std::error::Error for ParseError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: SyntaxKind,
    pub len: TextSize,
}

impl Token {
    pub fn new(kind: SyntaxKind, len: TextSize) -> Self {
        Self { kind, len }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_types_are_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<Parse>();
        assert_send_sync::<ParseError>();
        assert_send_sync::<Token>();
        assert_send_sync::<SyntaxKind>();
        assert_send_sync::<SyntaxNode>();
        assert_send_sync::<SyntaxToken>();
    }
}
