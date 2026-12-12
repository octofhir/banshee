//! LOCK TABLE is a transaction-scoped command. The parser and AST share
//! the same option grammar so a weaker lock cannot be read as the default.

use super::{TableName, TransactionStmt};
use crate::SyntaxKind as K;
use crate::ast::{AstNode, children, token};

/// PostgreSQL table lock modes, from ACCESS SHARE to ACCESS EXCLUSIVE.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TableLockMode {
    AccessShare,
    RowShare,
    RowExclusive,
    ShareUpdateExclusive,
    Share,
    ShareRowExclusive,
    Exclusive,
    AccessExclusive,
}

/// Options of a LOCK TABLE command. An omitted mode means ACCESS EXCLUSIVE.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TableLockOptions {
    pub mode: TableLockMode,
    pub nowait: bool,
}

impl TableLockOptions {
    /// Longest valid tail: IN SHARE UPDATE EXCLUSIVE MODE NOWAIT.
    pub const MAX_WORDS: usize = 6;

    /// Parse the non-trivia words following the relation list.
    pub fn from_words<'a>(words: impl Iterator<Item = &'a str>) -> Option<Self> {
        use TableLockMode::*;
        const MODES: &[(&[&str], TableLockMode)] = &[
            (&["access", "share"], AccessShare),
            (&["row", "share"], RowShare),
            (&["row", "exclusive"], RowExclusive),
            (&["share", "update", "exclusive"], ShareUpdateExclusive),
            (&["share"], Share),
            (&["share", "row", "exclusive"], ShareRowExclusive),
            (&["exclusive"], Exclusive),
            (&["access", "exclusive"], AccessExclusive),
        ];

        let mut buffer = [""; Self::MAX_WORDS];
        let mut len = 0;
        for word in words {
            *buffer.get_mut(len)? = word;
            len += 1;
        }
        let mut words = &buffer[..len];
        let nowait = words
            .last()
            .is_some_and(|word| word.eq_ignore_ascii_case("nowait"));
        if nowait {
            words = &words[..len - 1];
        }
        let mode = match words {
            [] => AccessExclusive,
            [start, name @ .., end]
                if start.eq_ignore_ascii_case("in") && end.eq_ignore_ascii_case("mode") =>
            {
                MODES
                    .iter()
                    .find(|(expected, _)| {
                        expected.len() == name.len()
                            && expected
                                .iter()
                                .zip(name)
                                .all(|(a, b)| a.eq_ignore_ascii_case(b))
                    })?
                    .1
            }
            _ => return None,
        };
        Some(Self { mode, nowait })
    }
}

impl TransactionStmt {
    /// Options for a parsed LOCK command, or None for transaction control.
    pub fn table_lock(&self) -> Option<TableLockOptions> {
        token(self.syntax(), K::LOCK_KW)?;
        if self.syntax().children().any(|node| node.kind() == K::ERROR) {
            return None;
        }
        let last = self.locked_tables().last()?;
        last.name()?;
        let end = last.syntax().text_range().end();
        let words = self
            .syntax()
            .children_with_tokens()
            .filter_map(|elem| elem.into_token())
            .filter(|token| token.text_range().start() >= end && !token.kind().is_trivia())
            .skip_while(|token| matches!(token.kind(), K::R_PAREN | K::STAR))
            .map(|token| token.text());
        TableLockOptions::from_words(words)
    }

    /// Relations named by LOCK, in acquisition order.
    pub fn locked_tables(&self) -> impl Iterator<Item = TableName> + '_ {
        children(self.syntax())
    }
}
