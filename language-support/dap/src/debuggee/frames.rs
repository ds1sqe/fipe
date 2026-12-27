//! Body frames visible to the client and their stack positions.
use super::{Debuggee, Phase};
use crate::protocol::diagnostic;
use fipe_base::error::cli;
use fipe_hir::hir::{Kind, Tables};
use fipe_vm::vm::{self, Fault, Frame};
use serde_json::{json, Value as Json};

impl Debuggee {
    /// How many body frames the run has.
    pub(super) fn depth(&self) -> usize {
        self.visible_bodies().count()
    }

    /// Whether `frame` is a frame of the stop the client sees.
    /// See the example on [`Self::located`].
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
            Err(diagnostic(
                &cli::DAP_FRAME,
                format_args!("no frame {frame}"),
            ))
        }
    }

    /// The body frames, innermost first, as stack frames; on a Fault the
    /// one frame where it happened. See the example on [`Self::located`].
    #[must_use]
    pub fn stack(&self) -> Vec<Json> {
        self.stack_sites()
            .into_iter()
            .map(|(_, frame)| frame)
            .collect()
    }

    /// A source request may retrieve only a recorded text with no file.
    pub(crate) fn recorded(&self, namespace: usize) -> Option<&str> {
        let site = self.files.site(self.view().tables(), namespace)?;
        site.path.is_none().then_some(site.text)
    }

    /// Retain the namespace until the session has assigned source references.
    pub(crate) fn stack_sites(&self) -> Vec<(usize, Json)> {
        let view = self.view();
        let tables = view.tables();
        let source = |namespace| {
            let name = &tables.namespaces[namespace];
            let path = self
                .files
                .site(tables, namespace)
                .and_then(|site| site.path);
            path.map_or_else(
                || json!({ "name": name }),
                |path| json!({ "name": name, "path": path }),
            )
        };
        if let Phase::Faulted(fault) = &self.phase {
            let namespace = fault.namespace;
            let (line, column) =
                self.files.at(tables, namespace).line_col(fault.span.start);
            return vec![(
                namespace,
                json!({
                    "id": 0, "name": "fault", "line": line, "column": column,
                    "source": source(namespace),
                }),
            )];
        }
        self.stack_nodes()
            .enumerate()
            .map(|(id, (definition, node))| {
                let namespace = tables.nodes[node].namespace;
                let (line, column) = self.position(node, tables);
                (
                    namespace,
                    json!({
                        "id": id,
                        "name": self.frame_name(definition, tables),
                        "line": line,
                        "column": column,
                        "source": source(namespace),
                    }),
                )
            })
            .collect()
    }

    /// Each visible body's definition and current node, innermost first.
    fn stack_nodes(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let view = self.view();
        self.visible_bodies()
            .rev()
            .enumerate()
            .map(move |(id, frame)| {
                let definition = view.bodies()[frame.body].node;
                let top = if id == 0 { self.top_node() } else { None };
                (definition, top.unwrap_or_else(|| self.statement(frame)))
            })
    }

    /// The node of the statement a frame is at.
    fn statement(&self, frame: &vm::BodyFrame) -> usize {
        let view = self.view();
        let body = &view.bodies()[frame.body];
        let block = &body.blocks[frame.block];
        block
            .nodes
            .get(frame.statement)
            .or_else(|| block.nodes.last())
            .copied()
            .unwrap_or(body.node)
    }

    /// The node the innermost frame the client can see is at.
    pub(super) fn top_node(&self) -> Option<usize> {
        self.current.or_else(|| {
            let top = self.visible_bodies().next_back()?;
            Some(self.statement(top))
        })
    }

    /// The node a Fault happened at, a pipe before a part of its own.
    pub(super) fn failed_node(&self, fault: &Fault) -> Option<usize> {
        let view = self.view();
        let nodes = &view.tables().nodes;
        let pipes = self.pipes.iter().map(|pipe| pipe.node);
        pipes.chain(0..nodes.len()).find(|node| {
            let node = &nodes[*node];
            (node.namespace, node.span) == (fault.namespace, fault.span)
        })
    }

    /// The namespace shown in the selected stack frame.
    pub(super) fn stack_namespace(
        &self,
        tables: &Tables,
        frame: usize,
    ) -> Option<usize> {
        if let Phase::Faulted(fault) = &self.phase {
            return (frame == 0).then_some(fault.namespace);
        }
        let (_, node) = self.stack_nodes().nth(frame)?;
        Some(tables.nodes[node].namespace)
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
        let has_nodes = !self.view().tables().nodes.is_empty();
        self.run.machine().frames().iter().filter_map(
            move |frame| match frame {
                Frame::Body(body)
                    if has_nodes && !self.receiver_adapter_body(body.body) =>
                {
                    Some(body)
                }
                Frame::Body(_) | Frame::Native(_) => None,
            },
        )
    }

    pub(super) fn body_frames(&self) -> Vec<&vm::BodyFrame> {
        self.visible_bodies().collect()
    }

    /// A node's line and column, using the mark for a pipe.
    fn position(&self, node: usize, tables: &Tables) -> (usize, usize) {
        if let Some(pipe) = self.pipes.iter().find(|pipe| pipe.node == node) {
            return (pipe.line, pipe.column);
        }
        let entry = &tables.nodes[node];
        self.files
            .at(tables, entry.namespace)
            .line_col(entry.span.start)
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
            let (line, column) = self
                .files
                .at(tables, entry.namespace)
                .line_col(entry.span.start);
            return format!("arm at {line}:{column}");
        }
        if tables.is_entry_namespace(entry.namespace) {
            String::from("main")
        } else {
            format!("{name} (init)")
        }
    }
}
