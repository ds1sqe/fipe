//! Locating and rendering diagnostics, refusals and runtime faults.

#![deny(clippy::wildcard_enum_match_arm)]

use crate::{host_path, render::Context, Outs, Repl};
use alloc::{format, string::String};
use core::fmt::Write as _;
use fipe_admit::admit::{CheckedReport, PrepareError};
use fipe_base::token::{Source, Span};
use fipe_semantic::{decl, infer, resolve, resolve::Origin};
use fipe_session::session::Diagnostic;
use fipe_vm::vm::Fault;

impl<H> Repl<H> {
    pub(super) fn fault(
        &self,
        fault: &Fault,
        reason: &str,
        offset: usize,
        text: &str,
        out: &mut Outs,
    ) {
        let Span { start, end } = fault.span;
        if start >= offset && end - offset <= text.len() {
            let span = Span {
                start: start - offset,
                end: end - offset,
            };
            return located("fault at ", text, span, reason, out);
        }
        let source = self.session.source();
        if end > source.len() {
            return out.write(
                format!("fault: {}\n", decl::visible(reason)).as_bytes(),
            );
        }
        let before = &source[..start];
        let number = before.matches("\n\n").count() + 1;
        let first = before.rfind("\n\n").map_or(0, |at| at + 2);
        let last = source[first..]
            .find("\n\n")
            .map_or(source.len(), |at| first + at);
        let span = Span {
            start: start - first,
            end: end.min(last) - first,
        };
        let prefix = format!("fault at line {number}, ");
        located(&prefix, &source[first..last], span, reason, out);
    }

    pub(super) fn diagnostic(
        &self,
        diagnostic: &Diagnostic,
        report: &CheckedReport,
        line: &str,
        out: &mut Outs,
    ) {
        let (origin, span, mut reason) = diagnostic.diagnostic();
        if let Diagnostic::Resolve(error)
        | Diagnostic::FileResolve { error, .. } = diagnostic
        {
            if let resolve::Reason::Duplicate { first } = error.reason {
                let at = if let Origin::File(stem) = &origin {
                    Context {
                        source: "",
                        line: self.shown(stem).unwrap_or_default(),
                    }
                } else {
                    Context {
                        source: self.session.source(),
                        line,
                    }
                };
                let _ = write!(reason, ": first defined at {}", at.site(first));
            }
        }
        if let Diagnostic::Resolve(error) = diagnostic {
            let word = line.get(span.start..span.end);
            if matches!(
                error.reason,
                resolve::Reason::UnknownName | resolve::Reason::UnknownType
            ) && word.is_some_and(|word| self.session.withdrawn(word))
            {
                let word = word.unwrap_or_default();
                let _ = write!(reason, ": the line that bound `{word}` was withdrawn; give it again");
            }
        }
        if let Diagnostic::Type(error) = diagnostic {
            let word = line.get(span.start..span.end).unwrap_or_default();
            if matches!(error.reason, infer::Reason::Mismatch { .. })
                && unbound_word(report, span)
            {
                let _ = write!(
                    reason,
                    "; `{word}` is text here: no name `{word}` is bound"
                );
            }
            if error.reason == infer::Reason::LiteralApplied {
                let _ = write!(reason, ": `{word}` is an operand here");
                if !word.is_empty() && !word.chars().any(char::is_alphanumeric)
                {
                    reason.push_str(
                        ", not an operator; the arithmetic operators are `+ - * / %`",
                    );
                }
            }
        }
        let name = match &origin {
            Origin::This => return located("", line, span, &reason, out),
            Origin::Line(_) => {
                return located("", self.session.source(), span, &reason, out);
            }
            Origin::File(stem) => {
                let path = format!("{}:", self.path(stem));
                return located(
                    &path,
                    self.shown(stem).unwrap_or_default(),
                    span,
                    &reason,
                    out,
                );
            }
            Origin::Host(name) => name.as_str(),
            Origin::Prelude => "prelude",
            Origin::Commands => "commands",
        };
        if let Some((path, source)) = self.source_of(name) {
            located(&format!("{path}:"), source, span, &reason, out);
        } else {
            out.write(
                format!(
                    "{}: {} (source unavailable)\n",
                    decl::visible(name),
                    decl::visible(&reason)
                )
                .as_bytes(),
            );
        }
    }

    /// A file may share its display name with the entry or a declaration.
    pub(super) fn fault_source(
        &self,
        tables: &fipe_hir::hir::Tables,
        index: usize,
    ) -> Option<(String, &str)> {
        let name = &tables.namespaces[index];
        if tables.is_file_namespace(index) {
            return Some((self.path(name), self.shown(name)?));
        }
        if tables.is_entry_namespace(index) {
            return None;
        }
        self.source_of(name)
    }

    /// The prelude or a host declaration. Session lines have no file, and the
    /// entry has none here: callers ask the mark first.
    fn source_of(&self, namespace: &str) -> Option<(String, &str)> {
        if namespace.starts_with("line ") {
            return None;
        }
        if namespace == "prelude" {
            return Some((
                String::from("prelude.fipe"),
                decl::prelude_source(),
            ));
        }
        if let Some((_, text)) =
            self.host_texts.iter().find(|(name, _)| name == namespace)
        {
            return Some((host_path(&self.host_dir, namespace), text));
        }
        None
    }
}

/// A line, query or reply the session refused at its producer limits
/// or state, with nothing accepted.
pub fn refused(error: &PrepareError, out: &mut Outs) {
    out.write(format!("not checked: {}\n", error.diagnostic()).as_bytes());
}

/// `line:col: reason`, the source line and a caret under the span.
pub fn located(
    prefix: &str,
    text: &str,
    span: Span,
    reason: &str,
    out: &mut Outs,
) {
    let (line, col) = Source::new(text).line_col(span.start);
    let at = span.start.min(text.len());
    let start = text
        .get(..at)
        .and_then(|s| s.rfind('\n'))
        .map_or(0, |i| i + 1);
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let marked = text.get(at..span.end.clamp(at, end)).unwrap_or_default();
    let width = decl::visible(marked).chars().count().max(1);
    let row = decl::visible(&text[start..end]);
    let padding = text
        .get(start..at)
        .map_or(0, |text| decl::visible(text).chars().count());
    let prefix = decl::visible(prefix);
    let reason = decl::visible(reason);
    // Padding by repetition: a format width panics above 65535.
    let mut rendered = format!("{prefix}{line}:{col}: {reason}\n{row}\n");
    rendered.push_str(&" ".repeat(padding));
    rendered.push_str(&"^".repeat(width));
    rendered.push('\n');
    out.write(rendered.as_bytes());
}

/// Keep source line breaks; escape controls that can alter a terminal.
pub fn visible(text: &str) -> String {
    let mut rendered = String::new();
    for ch in text.chars() {
        if ch.is_control() && ch != '\n' {
            rendered.extend(ch.escape_default());
        } else {
            rendered.push(ch);
        }
    }
    rendered
}

/// Whether the line's expression at `span` (in the line's coordinates)
/// is an unbound name in an argument position, which is text.
fn unbound_word(report: &CheckedReport, span: Span) -> bool {
    let (Some(module), Some(resolved)) = (report.module(), report.resolved())
    else {
        return false;
    };
    resolved.expressions().any(|(id, target)| {
        matches!(target, resolve::Target::Word)
            && module.expr(id).is_some_and(|expr| {
                expr.span.start.checked_sub(report.offset()) == Some(span.start)
                    && expr.span.end - report.offset() == span.end
            })
    })
}

/// A diagnostic of a file the line loaded, which does not reject it.
pub const fn from_file(diagnostic: &Diagnostic) -> bool {
    match diagnostic {
        Diagnostic::File { .. }
        | Diagnostic::FileResolve { .. }
        | Diagnostic::FileType { .. } => true,
        Diagnostic::Syntax(_)
        | Diagnostic::Resolve(_)
        | Diagnostic::Type(_)
        | Diagnostic::Compile { .. } => false,
    }
}

/// An unknown name or type, which `:help` says in one line.
pub const fn unknown(diagnostic: &Diagnostic) -> bool {
    matches!(
        diagnostic,
        Diagnostic::Resolve(resolve::Error {
            reason: resolve::Reason::UnknownName
                | resolve::Reason::UnknownNameIn { .. }
                | resolve::Reason::UnknownType,
            ..
        })
    )
}
