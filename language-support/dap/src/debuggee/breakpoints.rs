//! Source breakpoints, pipe marks and the arrivals that hit them.
use super::Debuggee;
use crate::{lines::Pipe, protocol::diagnostic};
use fipe_base::error::cli;
use serde_json::{json, Value as Json};
use std::path::Path;

/// A breakpoint: on a line, or on the mark of one pipe.
#[derive(Clone, Debug)]
pub(super) struct Breakpoint {
    id: u64,
    slot: usize,
    line: usize,
    pipe: Option<usize>,
}

impl Debuggee {
    /// The breakpoints on `line`, by id: those of its stages too, since
    /// a kept moment is before the whole line.
    pub(super) fn breakpoints_on(
        &self,
        line: Option<(usize, usize)>,
    ) -> Vec<u64> {
        self.breakpoints
            .iter()
            .filter(|breakpoint| self.is_on(breakpoint, line))
            .map(|breakpoint| breakpoint.id)
            .collect()
    }

    fn is_on(
        &self,
        breakpoint: &Breakpoint,
        line: Option<(usize, usize)>,
    ) -> bool {
        line.is_some_and(|(namespace, line)| {
            line == breakpoint.line
                && self.files.slot(self.view().tables(), namespace)
                    == Some(breakpoint.slot)
        })
    }

    /// The breakpoints an arrival on `line` and `pipe` hits, by id, in
    /// the order they were set.
    pub(super) fn breakpoint_hits(
        &self,
        line: Option<(usize, usize)>,
        pipe: Option<usize>,
        line_entered: bool,
        pipe_entered: bool,
    ) -> Vec<u64> {
        self.breakpoints
            .iter()
            .filter(|breakpoint| {
                breakpoint.pipe.map_or_else(
                    || line_entered && self.is_on(breakpoint, line),
                    |at| pipe_entered && pipe == Some(at),
                )
            })
            .map(|breakpoint| breakpoint.id)
            .collect()
    }

    /// Replace the breakpoints of one source: a line, or a line and the
    /// column of a pipe mark on it. Returns each breakpoint's answer.
    /// See the example on [`Self::located`].
    pub fn set_breakpoints(
        &mut self,
        path: &Path,
        requested: &[Json],
    ) -> Vec<Json> {
        let Some(slot) = self.files.path_slot(path) else {
            return requested
                .iter()
                .map(|_| {
                    let message = diagnostic(
                        &cli::DAP_BREAK_SOURCE,
                        "not a source of this program",
                    );
                    json!({ "verified": false, "message": message })
                })
                .collect();
        };
        self.breakpoints
            .retain(|breakpoint| breakpoint.slot != slot);
        requested
            .iter()
            .map(|breakpoint| {
                let line = count(&breakpoint["line"]);
                let column = breakpoint["column"]
                    .is_u64()
                    .then(|| count(&breakpoint["column"]));
                self.breakpoint(slot, line, column)
            })
            .collect()
    }

    /// One breakpoint of a namespace: on the pipe mark at `line:column`,
    /// or on `line`; its answer.
    fn breakpoint(
        &mut self,
        slot: usize,
        line: usize,
        column: Option<usize>,
    ) -> Json {
        self.next_id += 1;
        let id = self.next_id;
        if let Some(column) = column {
            let Some(pipe) = self.mark_at(slot, line, column) else {
                let message = if line == 0 || column == 0 {
                    diagnostic(
                        &cli::DAP_BREAK_COLUMN,
                        "the pipe position needs a positive source line and column",
                    )
                } else {
                    diagnostic(
                        &cli::DAP_BREAK_COLUMN,
                        format_args!("no pipe mark at {line}:{column} (source lines and columns start at one)"),
                    )
                };
                return json!({
                    "id": id, "verified": false, "line": line,
                    "message": message,
                });
            };
            self.breakpoints.push(Breakpoint {
                id,
                slot,
                line,
                pipe: Some(pipe.node),
            });
            return json!({
                "id": id, "verified": true,
                "line": pipe.line, "column": pipe.column,
            });
        }
        if !self.has_line(slot, line) {
            let message = if line == 0 {
                diagnostic(
                    &cli::DAP_BREAK_LINE,
                    "the breakpoint needs a positive source line",
                )
            } else {
                diagnostic(
                    &cli::DAP_BREAK_LINE,
                    format_args!("nothing runs on line {line} (source lines start at one)"),
                )
            };
            return json!({
                "id": id, "verified": false, "line": line,
                "message": message,
            });
        }
        self.breakpoints.push(Breakpoint {
            id,
            slot,
            line,
            pipe: None,
        });
        json!({ "id": id, "verified": true, "line": line })
    }

    /// The pipe whose mark covers `line:column` in a namespace.
    fn mark_at(&self, slot: usize, line: usize, column: usize) -> Option<Pipe> {
        let view = self.view();
        let tables = view.tables();
        self.pipes
            .iter()
            .find(|pipe| {
                self.files.slot(tables, pipe.namespace) == Some(slot)
                    && pipe.line == line
                    && (pipe.column..pipe.column + pipe.mark.len())
                        .contains(&column)
            })
            .cloned()
    }

    /// Whether some node of a namespace starts on `line`.
    fn has_line(&self, slot: usize, line: usize) -> bool {
        let view = self.view();
        let tables = view.tables();
        tables.nodes.iter().any(|node| {
            self.files.slot(tables, node.namespace) == Some(slot)
                && self
                    .files
                    .at(tables, node.namespace)
                    .line_col(node.span.start)
                    .0
                    == line
        })
    }

    /// The pipe marks of lines `from` to `to` of a source, as stage
    /// breakpoint locations.
    #[must_use]
    pub fn locations(&self, path: &Path, from: usize, to: usize) -> Vec<Json> {
        let Some(slot) = self.files.path_slot(path) else {
            return Vec::new();
        };
        let view = self.view();
        let tables = view.tables();
        let mut marks: Vec<(usize, usize)> = self
            .pipes
            .iter()
            .filter(|pipe| {
                self.files.slot(tables, pipe.namespace) == Some(slot)
                    && (from..=to).contains(&pipe.line)
            })
            .map(|pipe| (pipe.line, pipe.column))
            .collect();
        marks.sort_unstable();
        marks.dedup();
        marks
            .into_iter()
            .map(|(line, column)| json!({ "line": line, "column": column }))
            .collect()
    }
}

/// A request's number argument as a `usize`, zero when absent.
fn count(value: &Json) -> usize {
    value
        .as_u64()
        .and_then(|number| usize::try_from(number).ok())
        .unwrap_or(0)
}
