//! Source breakpoints, pipe marks and the arrivals that hit them.
use super::Debuggee;
use crate::lines::Pipe;
use serde_json::{json, Value as Json};
use std::path::Path;

/// A breakpoint: on a line, or on the mark of one pipe.
#[derive(Clone, Debug)]
pub(super) struct Breakpoint {
    id: u64,
    namespace: String,
    line: usize,
    pipe: Option<usize>,
}

impl Debuggee {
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
                    || {
                        line_entered
                            && line.is_some_and(|(namespace, line)| {
                                line == breakpoint.line
                                    && self.namespace(namespace)
                                        == breakpoint.namespace
                            })
                    },
                    |at| pipe_entered && pipe == Some(at),
                )
            })
            .map(|breakpoint| breakpoint.id)
            .collect()
    }

    fn namespace(&self, index: usize) -> String {
        self.view().tables().namespaces[index].clone()
    }

    /// Replace the breakpoints of one source: a line, or a line and the
    /// column of a pipe mark on it. Returns each breakpoint's answer.
    pub fn set_breakpoints(
        &mut self,
        path: &Path,
        requested: &[Json],
    ) -> Vec<Json> {
        let Some(namespace) = self.files.named(path).map(str::to_string) else {
            return requested
                .iter()
                .map(|_| json!({ "verified": false, "message": "not a source of this program" }))
                .collect();
        };
        self.breakpoints
            .retain(|breakpoint| breakpoint.namespace != namespace);
        requested
            .iter()
            .map(|breakpoint| {
                let line = count(&breakpoint["line"]);
                let column = breakpoint["column"]
                    .is_u64()
                    .then(|| count(&breakpoint["column"]));
                self.breakpoint(&namespace, line, column)
            })
            .collect()
    }

    /// One breakpoint of a namespace: on the pipe mark at `line:column`,
    /// or on `line`; its answer.
    fn breakpoint(
        &mut self,
        namespace: &str,
        line: usize,
        column: Option<usize>,
    ) -> Json {
        self.next_id += 1;
        let id = self.next_id;
        if let Some(column) = column {
            let Some(pipe) = self.mark_at(namespace, line, column) else {
                return json!({
                    "id": id, "verified": false, "line": line,
                    "message": format!("no pipe mark at {line}:{column}"),
                });
            };
            self.breakpoints.push(Breakpoint {
                id,
                namespace: namespace.to_string(),
                line,
                pipe: Some(pipe.node),
            });
            return json!({
                "id": id, "verified": true,
                "line": pipe.line, "column": pipe.column,
            });
        }
        if !self.has_line(namespace, line) {
            return json!({
                "id": id, "verified": false, "line": line,
                "message": format!("nothing runs on line {line}"),
            });
        }
        self.breakpoints.push(Breakpoint {
            id,
            namespace: namespace.to_string(),
            line,
            pipe: None,
        });
        json!({ "id": id, "verified": true, "line": line })
    }

    /// The pipe whose mark covers `line:column` in a namespace.
    fn mark_at(
        &self,
        namespace: &str,
        line: usize,
        column: usize,
    ) -> Option<Pipe> {
        let view = self.view();
        let tables = view.tables();
        self.pipes
            .iter()
            .find(|pipe| {
                tables.namespaces[pipe.namespace] == namespace
                    && pipe.line == line
                    && (pipe.column..pipe.column + pipe.mark.len())
                        .contains(&column)
            })
            .cloned()
    }

    /// Whether some node of a namespace starts on `line`.
    fn has_line(&self, namespace: &str, line: usize) -> bool {
        let view = self.view();
        let tables = view.tables();
        tables.nodes.iter().any(|node| {
            tables.namespaces[node.namespace] == namespace
                && self.files.position(namespace, node.span.start).0 == line
        })
    }

    /// The pipe marks of lines `from` to `to` of a source, as stage
    /// breakpoint locations.
    #[must_use]
    pub fn locations(&self, path: &Path, from: usize, to: usize) -> Vec<Json> {
        let Some(namespace) = self.files.named(path) else {
            return Vec::new();
        };
        let view = self.view();
        let tables = view.tables();
        let mut marks: Vec<(usize, usize)> = self
            .pipes
            .iter()
            .filter(|pipe| {
                tables.namespaces[pipe.namespace] == namespace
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
