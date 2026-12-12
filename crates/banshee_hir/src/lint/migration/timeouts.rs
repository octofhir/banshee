//! Explicit session and transaction-local timeouts visible to MG27.
//! A savepoint snapshots both values. The server's defaults and settings
//! applied by an external migration runner are unknown to offline analysis.

use banshee_syntax::ast::{AlterStmt, AstNode};
use banshee_syntax::{SyntaxKind as K, SyntaxNode, SyntaxToken};

#[derive(Clone, Copy, Default)]
struct Setting {
    session: bool,
    current: bool,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Timeouts {
    lock: Setting,
    statement: Setting,
}

impl Timeouts {
    pub(super) fn commit(&mut self) {
        self.lock.current = self.lock.session;
        self.statement.current = self.statement.session;
    }

    pub(super) fn missing_for(&self, node: &SyntaxNode, explicit_wait: bool) -> bool {
        !self.lock.current
            && !self.statement.current
            && (explicit_wait
                || node.kind() == K::CREATE_INDEX_STMT
                || AlterStmt::cast(node.clone()).is_some_and(|stmt| stmt.table().is_some()))
    }

    pub(super) fn apply(&mut self, node: &SyntaxNode, in_transaction: bool) {
        let mut tokens = node
            .children_with_tokens()
            .filter_map(|elem| elem.into_token())
            .filter(|token| !token.kind().is_trivia())
            .skip(1)
            .peekable();
        let reset = node.kind() == K::RESET_STMT;
        let local = !reset && tokens.next_if(|t| t.kind() == K::LOCAL_KW).is_some();
        if local && !in_transaction {
            return;
        }
        if !reset && !local {
            tokens.next_if(|t| t.text().eq_ignore_ascii_case("session"));
        }
        let Some(name) = tokens.next() else { return };
        if reset && name.kind() == K::ALL_KW {
            *self = Self::default();
            return;
        }
        let name = name.text().trim_matches('"');
        let setting = if name.eq_ignore_ascii_case("lock_timeout") {
            &mut self.lock
        } else if name.eq_ignore_ascii_case("statement_timeout") {
            &mut self.statement
        } else {
            return;
        };
        let enabled = if reset {
            false
        } else {
            match tokens.next().map(|t| t.kind()) {
                Some(K::EQ | K::TO_KW) => tokens.next().is_some_and(positive_duration),
                Some(K::FROM_KW) if tokens.next().is_some_and(|t| t.kind() == K::CURRENT_KW) => {
                    setting.current
                }
                _ => return,
            }
        };
        setting.current = enabled;
        if !local {
            setting.session = enabled;
        }
    }
}

fn positive_duration(token: &SyntaxToken) -> bool {
    if !matches!(token.kind(), K::INTEGER | K::FLOAT | K::STRING) {
        return false;
    }
    let value = token.text().trim_matches('\'').trim();
    let number = ["us", "ms", "s", "min", "h", "d"]
        .iter()
        .find_map(|unit| value.strip_suffix(unit))
        .unwrap_or(value)
        .trim_end();
    number
        .parse::<f64>()
        .is_ok_and(|n| n.is_finite() && n > 0.0)
}
