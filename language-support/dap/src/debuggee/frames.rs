//! Body frames visible to the client and their stack positions.
use super::{Debuggee, Phase};
use fipe_hir::hir::{Kind, Tables};
use fipe_vm::vm::{self, Frame};
use serde_json::{json, Value as Json};

impl Debuggee {
    /// How many body frames the run has.
    pub(super) fn depth(&self) -> usize {
        self.visible_bodies().count()
    }

    /// Whether `frame` is a frame of the stop the client sees.
    ///
    /// # Errors
    /// When it is not.
    pub fn frame(&self, frame: usize) -> Result<(), String> {
        let count = if matches!(self.phase, Phase::Faulted(_)) {
            1
        } else {
            self.body_frames().len()
        };
        if frame < count {
            Ok(())
        } else {
            Err(format!("no frame {frame}"))
        }
    }

    /// The body frames, innermost first, as stack frames; on a Fault the
    /// one frame where it happened.
    #[must_use]
    pub fn stack(&self) -> Vec<Json> {
        let view = self.view();
        let tables = view.tables();
        if let Phase::Faulted(fault) = &self.phase {
            let name = &tables.namespaces[fault.namespace];
            let (line, column) = self.files.position(name, fault.span.start);
            return vec![json!({
                "id": 0, "name": "fault", "line": line, "column": column,
                "source": self.source(name),
            })];
        }
        let bodies: Vec<_> = self.body_frames();
        bodies
            .iter()
            .rev()
            .enumerate()
            .map(|(id, frame)| {
                let body = &view.bodies()[frame.body];
                let node = if id == 0 {
                    self.current.unwrap_or(body.node)
                } else {
                    let block = &body.blocks[frame.block];
                    block
                        .nodes
                        .get(frame.statement)
                        .or_else(|| block.nodes.last())
                        .copied()
                        .unwrap_or(body.node)
                };
                let (name, line, column) = self.position(node, tables);
                json!({
                    "id": id,
                    "name": self.frame_name(body.node, tables),
                    "line": line,
                    "column": column,
                    "source": self.source(&name),
                })
            })
            .collect()
    }

    /// The namespace of the innermost body frame's definition.
    pub(super) fn frame_namespace(&self, tables: &Tables) -> Option<usize> {
        let frame = self.body_frames().pop()?;
        Some(tables.nodes[self.view().bodies()[frame.body].node].namespace)
    }

    /// Whether the innermost body frame runs a receiver adapter's body.
    pub(super) fn in_receiver_adapter(&self) -> bool {
        self.run
            .machine()
            .frames()
            .iter()
            .rev()
            .find_map(|frame| match frame {
                Frame::Body(frame) => {
                    Some(self.receiver_adapter_body(frame.body))
                }
                Frame::Native(_) => None,
            })
            .unwrap_or(false)
    }

    fn receiver_adapter_body(&self, body: usize) -> bool {
        self.view()
            .receiver_contexts()
            .get(body)
            .is_some_and(Option::is_some)
    }

    fn visible_bodies(
        &self,
    ) -> impl DoubleEndedIterator<Item = &vm::BodyFrame> {
        self.run
            .machine()
            .frames()
            .iter()
            .filter_map(|frame| match frame {
                Frame::Body(body) if !self.receiver_adapter_body(body.body) => {
                    Some(body)
                }
                Frame::Body(_) | Frame::Native(_) => None,
            })
    }

    pub(super) fn body_frames(&self) -> Vec<&vm::BodyFrame> {
        self.visible_bodies().collect()
    }

    /// A node's namespace, line and column; a pipe's mark for the pipe
    /// itself.
    fn position(&self, node: usize, tables: &Tables) -> (String, usize, usize) {
        let entry = &tables.nodes[node];
        let name = tables.namespaces[entry.namespace].clone();
        if let Some(pipe) = self.pipes.iter().find(|pipe| pipe.node == node) {
            return (name, pipe.line, pipe.column);
        }
        let (line, column) = self.files.position(&name, entry.span.start);
        (name, line, column)
    }

    /// A frame's name: its definition's label, `main` or a module's init,
    /// or the arm a closure runs.
    fn frame_name(&self, node: usize, tables: &Tables) -> String {
        if let Some(definition) =
            tables.definitions.iter().find(|d| d.body == node)
        {
            return definition.label.clone();
        }
        let entry = &tables.nodes[node];
        let name = &tables.namespaces[entry.namespace];
        if matches!(entry.kind, Kind::Function { .. }) {
            let (line, column) = self.files.position(name, entry.span.start);
            return format!("arm at {line}:{column}");
        }
        if name == "main" {
            String::from("main")
        } else {
            format!("{name} (init)")
        }
    }

    fn source(&self, name: &str) -> Json {
        self.files
            .get(name)
            .and_then(|file| file.path.as_ref())
            .map_or_else(
                || json!({ "name": name }),
                |path| json!({ "name": name, "path": path }),
            )
    }
}
