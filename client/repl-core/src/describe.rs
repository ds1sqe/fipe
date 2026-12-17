//! Views of a line's syntax, resolved names, types and compiled code.

#![deny(clippy::wildcard_enum_match_arm)]

use crate::{
    diagnostics::visible,
    render::{self, Context},
    rep, tree, Outs, Repl,
};
use alloc::{format, string::String, vec::Vec};
use fipe_admit::admit::{CheckedReport, CheckedSession};
use fipe_ast::ast::{Entry, ExprKind};
use fipe_base::token::{Source, Span};
use fipe_embed::embed::{Outcome, Reply, Request};
use fipe_hir::hir;
use fipe_semantic::typed;
use fipe_session::session::{self, Session};

impl<H> Repl<H> {
    pub(super) fn ast(&self, out: &mut Outs) {
        let Some(report) = &self.parsed else {
            return out.error(&rep::NO_PARSED_LINE, "no line has parsed");
        };
        let Some(module) = report.module() else {
            return;
        };
        if let Some(doc) = &module.doc {
            out.write(format!("Module doc {doc:?}\n").as_bytes());
        }
        for entry in report.entries() {
            out.write(tree::entry(module, entry).as_bytes());
        }
    }

    /// The checked unit of the last accepted line, or of `query` after
    /// it, from a legacy session over the accepted lines that answers
    /// their `use` requests from the cache. It is for `:ir` and `:mir`
    /// to display, never run; the line or query itself was checked by
    /// the session first, which asked for any file it reads.
    pub(super) fn display(&self, query: Option<&str>) -> Option<hir::Unit> {
        let mut session = self.prepared.clone().map_or_else(
            || Session::new(self.declarations.clone()),
            Session::with_prepared,
        );
        session.strict(self.strict);
        session.compile_budget(self.compile_budget);
        let mut unit = None;
        for line in self.session.lines() {
            unit = self.legacy(&mut session, line, true).unit;
        }
        query.map_or(unit, |text| self.legacy(&mut session, text, false).unit)
    }

    fn legacy(
        &self,
        session: &mut Session,
        text: &str,
        accept: bool,
    ) -> session::Report {
        let mut outcome = if accept {
            session.line(text)
        } else {
            session.query(text)
        };
        loop {
            match outcome {
                Outcome::Request(Request::File { stem }) => {
                    let text = self.cached(&stem).map(String::from);
                    outcome = session.reply(Reply::File(text));
                }
                Outcome::Request(Request::Call { .. }) => {
                    unreachable!("a session asks only for files")
                }
                Outcome::Done(report) => return report,
            }
        }
    }
}

/// Each name expression of the line: line:col and target, with
/// spans in the line's text and a `Local` site in the session's source.
pub fn names(
    session: &CheckedSession,
    report: &CheckedReport,
    line: &str,
    out: &mut Outs,
) {
    let (Some(module), Some(resolved)) = (report.module(), report.resolved())
    else {
        return;
    };
    let mut names: Vec<_> = resolved
        .expressions()
        .filter_map(|(id, target)| {
            let expr = module.expr(id)?;
            let ExprKind::Name(name) = &expr.kind else {
                return None;
            };
            let start = expr.span.start.checked_sub(report.offset())?;
            let end = expr.span.end - report.offset();
            Some((start, end, name.segments.join("."), target))
        })
        .collect();
    names.sort_by_key(|&(start, ..)| start);
    if names.is_empty() {
        out.write(
            b"no names to resolve: operators and literals name nothing\n",
        );
    }
    for (start, _, name, target) in names {
        let (l, c) = Source::new(line).line_col(start);
        let at = Context {
            source: session.source(),
            line,
        };
        let target = render::target(target, &at);
        let text = format!("{l}:{c} {name}: {target}\n");
        out.write(text.as_bytes());
    }
}

/// The exact spelling of a combined-text span, in the line's own text.
fn text_of(line: &str, offset: usize, span: Span) -> Option<&str> {
    let start = span.start.checked_sub(offset)?;
    let end = span.end.checked_sub(offset)?;
    Source::new(line).slice(Span { start, end })
}

/// Each top-level entry of the line: a binding's name and its scheme, or
/// the entry's own source text and its type.
pub fn types(
    session: &CheckedSession,
    report: &CheckedReport,
    line: &str,
    out: &mut Outs,
) {
    let (Some(module), Some(typed)) = (report.module(), report.typed()) else {
        return;
    };
    for entry in report.entries() {
        let Entry::Line(id) = entry else { continue };
        let Some(expr) = module.expr(*id) else {
            continue;
        };
        let rendered = if let ExprKind::Bind { pattern, .. } = &expr.kind {
            let name = module
                .pattern(*pattern)
                .and_then(|pattern| {
                    text_of(line, report.offset(), pattern.span)
                })
                .unwrap_or_default();
            let Some(scheme) = typed.binding(*id) else {
                continue;
            };
            format!("{name}: {scheme}\n")
        } else {
            let source =
                text_of(line, report.offset(), expr.span).unwrap_or_default();
            let source = if source.contains(['\'', '"']) {
                visible(source)
            } else {
                source.lines().map(str::trim).collect::<Vec<_>>().join(" ")
            };
            // A query's line has a generalized scheme; an accepted
            // line's expression only its type.
            if let Some(scheme) = typed.binding(*id) {
                format!("{source}: {scheme}\n")
            } else if let Some(ty) = typed.expr(*id) {
                format!("{source}: {ty}\n")
            } else {
                continue;
            }
        };
        for block in session.documentation_view(report, *id) {
            let text = block
                .parameter
                .and_then(|parameter| parameter.name.or(parameter.label))
                .map_or_else(
                    || block.text.text.clone(),
                    |name| format!("- {name}: {}", block.text.text),
                );
            out.write(visible(&text).as_bytes());
            out.write(b"\n");
        }
        out.write(rendered.as_bytes());
        let value = if let ExprKind::Bind { value, .. } = expr.kind {
            value
        } else {
            *id
        };
        if let Some(known) = typed.known(value) {
            out.write(format!("{known}").as_bytes());
            if known.phase != typed::Phase::Eval {
                out.write(format!("known at {}\n", known.phase).as_bytes());
            }
            if let Some(holding) = &known.holding {
                out.write(format!("{holding}\n").as_bytes());
            }
        }
    }
}
