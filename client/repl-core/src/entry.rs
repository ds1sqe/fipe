//! Deciding when an input entry continues and when to submit it.

use crate::{
    source::{
        open_quote, source_continuation, ContinuationReason, SourceContinuation,
    },
    Outs, Repl,
};
use fipe_base::token::{Kind, Symbol};
use fipe_lex::lex::lex;

impl<H> Repl<H> {
    /// Carry the continuation over a line added to the entry. Outside a
    /// quote and a pending doc only the new line is lexed, whatever the
    /// bracket depth, so a long entry costs its own length once; an open
    /// raw quote waits for a line holding `'`; otherwise the whole entry
    /// is read again, since the quote changes how its lines lex.
    pub(super) fn extend(&mut self, line: &str) {
        if self.continuation.quote.is_none() && !self.continuation.doc {
            self.continuation = continuation(line, self.continuation.depth);
        } else if self.continuation.quote != Some('\'') || line.contains('\'') {
            self.continuation = continuation(code(&self.entry), 0);
        }
    }

    pub(super) fn submit(&mut self, out: &mut Outs) {
        let entry = core::mem::take(&mut self.entry);
        self.continuation = Continuation::default();
        self.command(&entry, out);
    }
}

/// A comment-only line, which is blank to the grammar.
pub fn comment(line: &str) -> bool {
    line.trim_start().starts_with('#')
        && (!line.trim_start().starts_with("##")
            || line.trim_start().starts_with("###"))
}

/// A command entry, which runs once what it opened is closed.
pub fn command_entry(entry: &str) -> bool {
    entry.trim_start().starts_with(':')
}

/// What keeps a blank line inside an entry: an unclosed bracket, a
/// quote across lines, or a doc comment waiting for its item.
#[derive(Default)]
pub struct Continuation {
    pub(super) open: bool,
    pub(super) depth: isize,
    pub(super) quote: Option<char>,
    doc: bool,
}

pub fn code(entry: &str) -> &str {
    entry
        .trim_start()
        .strip_prefix(':')
        .map_or(entry, |command| {
            command
                .split_once(char::is_whitespace)
                .map_or("", |(_, arg)| arg)
        })
}

pub fn continuation(code: &str, depth: isize) -> Continuation {
    let lexed = lex(code);
    let quote = open_quote(code, &lexed);
    let tokens = &lexed.tokens;
    let ends_with_doc = tokens
        .iter()
        .rev()
        .find(|token| !matches!(token.kind, Kind::Newline | Kind::Eof))
        .is_some_and(|token| matches!(token.kind, Kind::Doc(_)));
    let doc = ends_with_doc
        && matches!(
            source_continuation(code),
            SourceContinuation::Open(
                ContinuationReason::Documentation
                    | ContinuationReason::Delimiter
            )
        );
    let mut result = Continuation {
        open: quote.is_some() || doc,
        quote,
        doc,
        depth,
    };
    if result.open || (depth <= 0 && !lexed.errors.is_empty()) {
        return result;
    }
    let mut change = 0_isize;
    for token in tokens {
        match token.kind {
            Kind::Symbol(
                Symbol::LParen | Symbol::LBracket | Symbol::LBrace,
            ) => {
                change += 1;
            }
            Kind::Symbol(
                Symbol::RParen | Symbol::RBracket | Symbol::RBrace,
            ) => {
                change -= 1;
            }
            _ => {}
        }
    }
    // A line with a lexical error can close earlier brackets. Letting
    // it add new ones would make some complete :load paths wait.
    if !lexed.errors.is_empty() {
        change = change.clamp(-depth, 0);
    }
    result.doc = change > 0 && ends_with_doc;
    result.depth += change;
    // Commands use the total depth. After a line that opens a bracket,
    // keep the next blank line in the entry for its diagnostic position.
    result.open = change > 0 || result.depth > 0;
    result
}
