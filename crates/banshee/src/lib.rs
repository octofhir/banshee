//! Banshee: Pure Rust PostgreSQL Parser for LSP
//!
//! A lossless CST parser with error recovery, JSONB/JSONPath support and
//! source positions for embedding in editors and servers.
//!
//! # Usage
//!
//! ```
//! let sql = "SELECT '😀' FROM users";
//! let parse = banshee::parser::parse(sql);
//! assert!(parse.errors().is_empty());
//! let index = banshee::SourceIndex::new(sql);
//! let cursor = index.position(sql.find("FROM").unwrap());
//! assert_eq!(cursor.utf16_column, 12);
//! ```

pub use banshee_syntax::{
    Parse, ParseError, SourceIndex, SourcePosition, SyntaxKind, SyntaxNode, SyntaxToken, Token,
};

pub mod lexer {
    pub use banshee_lexer::tokenize;
}

pub mod parser {
    pub use banshee_parser::parse;
}
