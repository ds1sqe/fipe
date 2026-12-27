//! Machine stops, host calls and the events sent to the client.
use super::{
    installed, output, Debuggee, Effect, Held, Mode, Phase, PipeState, Place,
    Track, THREAD,
};
use crate::{
    lines,
    protocol::{diagnostic, Outgoing},
    run::Called,
};
use fipe_admit::admit;
use fipe_base::error::cli;
use fipe_embed::embed::Request;
use fipe_hir::hir::Tables;
use fipe_value::value::{structural::show, Prelude, Value};
use fipe_vm::vm;
use serde_json::json;
use std::{
    fmt::{Display, Write as _},
    rc::Rc,
};

impl Debuggee {
    /// Send the values of the top-level lines that ended since the last
    /// stop: `()` and `Nothing` write nothing, `Just v` and `Ok v` write
    /// `v` and `Err e` writes `e` to `stderr`, anything else itself.
    pub(super) fn send_lines(&mut self, out: &mut Outgoing) {
        let count = self.run.machine().lines().len();
        if count <= self.sent_lines {
            return;
        }
        if let Some((host, machine)) = self.run.live() {
            let view = installed(machine);
            host.sink.lines(machine.lines(), view.tables());
            drop(view);
            self.sent_lines = count;
            self.send_sink(out);
            return;
        }
        let machine = self.run.machine();
        let view = installed(machine);
        let tables = view.tables();
        let prelude = Prelude::new(tables);
        for (_, value) in &machine.lines()[self.sent_lines..] {
            let (category, value) = match value {
                Value::Record(record)
                    if Some(record.meaning) == prelude.maybe =>
                {
                    match record.fields.first() {
                        Some(value) => ("stdout", value),
                        None => continue,
                    }
                }
                Value::Record(record)
                    if Some(record.meaning) == prelude.result =>
                {
                    let category = if record.constructor == 0 {
                        "stdout"
                    } else {
                        "stderr"
                    };
                    (category, &record.fields[0])
                }
                Value::Unit
                | Value::Resource(_)
                | Value::Int(_)
                | Value::Big(_)
                | Value::F32(_)
                | Value::F64(_)
                | Value::Text(_)
                | Value::Seq(_)
                | Value::Tuple(_)
                | Value::Record(_)
                | Value::Function(_)
                | Value::Meaning(_)
                | Value::Packed(_) => ("stdout", value),
            };
            if *value != Value::Unit {
                output(out, category, &format!("{}\n", show(value, tables)));
            }
        }
        drop(view);
        self.sent_lines = count;
    }

    /// Dispatch a host call to its handler, deliver the reply and send
    /// the trace line. For a parked call, send the line when
    /// [`Debuggee::advance`] delivers the reply. A call made before the
    /// run went back gets the reply it got then, and nothing is sent.
    pub(super) fn call(&mut self, request: Request, out: &mut Outgoing) {
        let line = call_line(&request, self.view().tables());
        // Not after the reply: up to then the machine holds the arguments
        // too, so this lets none of them go.
        drop(request);
        let made = self.effects.get(self.calls);
        // With the same replies the run is the same.
        if made.is_some_and(|made| callee(&made.line) != callee(&line)) {
            let error = diagnostic(
                &cli::DAP_DEFECT,
                "the run went back and came to another host call",
            );
            self.defect(&error, out);
            return;
        }
        debug_assert!(made.is_none_or(|made| made.line.starts_with(&line)));
        match self.run.call(made.map(|made| made.reply.clone())) {
            Ok(Called::Now(reply)) => self.called(line, Ok(reply), out),
            Ok(Called::Parked) => self.parked = Some(line),
            Err(error) => self.called(line, Err(error), out),
        }
    }

    /// Send a host call's trace `line` with the reply delivered, unless it
    /// was sent before the run went back, or end the run on the machine's
    /// refusal.
    pub(super) fn called(
        &mut self,
        mut line: String,
        reply: Result<Result<Value, String>, admit::RunError>,
        out: &mut Outgoing,
    ) {
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                self.send_sink(out);
                self.defect(&error.diagnostic(), out);
                return;
            }
        };
        self.calls += 1;
        if self.calls <= self.effects.len() {
            return;
        }
        {
            let view = self.view();
            match &reply {
                Ok(value) => {
                    write!(line, " -> {}", show(value, view.tables())).unwrap();
                }
                Err(message) => {
                    write!(line, " -> failure {message:?}").unwrap();
                }
            }
        }
        self.send_sink(out);
        output(out, "console", &format!("{line}\n"));
        self.effects.push(Effect { line, reply });
    }

    /// End a run that cannot go on after admission (the machine refused a
    /// host reply or call): a defect, not the program's Fault, so the run
    /// ends with it on `stderr`.
    pub(super) fn defect(&mut self, error: &dyn Display, out: &mut Outgoing) {
        output(
            out,
            "stderr",
            &format!("the run cannot continue: {error}\n"),
        );
        self.end(out);
    }

    /// Send the live host's output since the last stop as `stdout` and
    /// `stderr` events.
    pub(super) fn send_sink(&mut self, out: &mut Outgoing) {
        let Some((host, _)) = self.run.live() else {
            return;
        };
        for (category, bytes) in [
            ("stdout", &mut host.sink.success),
            ("stderr", &mut host.sink.error),
        ] {
            if !bytes.is_empty() {
                output(out, category, &String::from_utf8_lossy(bytes));
                bytes.clear();
            }
        }
    }

    /// Record a stop before or after `node` and stop there when a
    /// breakpoint or the step asks to.
    pub(super) fn at(
        &mut self,
        node: usize,
        value: Option<Held>,
        out: &mut Outgoing,
    ) {
        self.current = None;
        // Adapter nodes belong to their first creation site, not to a
        // new source arrival. Do not let them overwrite source/pipe state.
        if self.in_receiver_adapter() {
            return;
        }
        // An empty body still returns unit. Its placeholder node zero
        // has no source when the whole program has no nodes.
        if self.view().tables().nodes.is_empty() {
            return;
        }
        let depth = self.depth();
        self.tracks.truncate(depth);
        let before = value.is_none();
        if let Some(value) = value {
            self.wrote(node, value);
        } else {
            self.entered(node);
        }
        let view = self.view();
        let tables = view.tables();
        let entry = &tables.nodes[node];
        // A node of another module run in this frame (a parameter's
        // default, say) is part of the line that called it.
        if self
            .frame_namespace(tables)
            .is_some_and(|at| at != entry.namespace)
        {
            return;
        }
        let line = Some((
            entry.namespace,
            self.files
                .at(tables, entry.namespace)
                .line_col(entry.span.start)
                .0,
        ));
        let pipe =
            lines::pipe_of(node, tables, &self.pipes).map(|pipe| pipe.node);
        drop(view);
        self.current = Some(node);
        let (line_entered, pipe_entered) =
            self.arrive(node, before, line, pipe);
        if line_entered {
            self.keep(node);
        }
        let hits = match self.mode {
            Mode::Back { .. } | Mode::Seek { .. } => Vec::new(),
            Mode::Continue { .. }
            | Mode::Next(_)
            | Mode::StepIn(_)
            | Mode::StepOut { .. } => {
                self.breakpoint_hits(line, pipe, line_entered, pipe_entered)
            }
        };
        let step = self.step_reason(
            depth,
            before,
            line,
            pipe,
            line_entered,
            pipe_entered,
        );
        let reason = if hits.is_empty() {
            step
        } else {
            Some("breakpoint")
        };
        if let Some(reason) = reason {
            self.stopped(reason, &hits, None, out);
        }
    }

    /// Why the current mode stops here, if it does: `entry` or `step`.
    fn step_reason(
        &self,
        depth: usize,
        before: bool,
        line: Option<(usize, usize)>,
        pipe: Option<usize>,
        line_entered: bool,
        pipe_entered: bool,
    ) -> Option<&'static str> {
        match self.mode {
            Mode::Continue { entry } => entry.then_some("entry"),
            Mode::Next(place) => stepped(
                place,
                depth,
                before,
                line,
                pipe,
                line_entered,
                pipe_entered,
            )
            .then_some("step"),
            Mode::StepIn(place) => ((depth > place.depth && before)
                || stepped(
                    place,
                    depth,
                    before,
                    line,
                    pipe,
                    line_entered,
                    pipe_entered,
                ))
            .then_some("step"),
            Mode::StepOut { depth: from } => (depth < from).then_some("step"),
            Mode::Back { .. } | Mode::Seek { .. } => None,
        }
    }

    /// Follow the top body frame to a stop at `node` on `line` and
    /// `pipe`; whether the stop arrives at the line and at the pipe.
    fn arrive(
        &mut self,
        node: usize,
        before: bool,
        line: Option<(usize, usize)>,
        pipe: Option<usize>,
    ) -> (bool, bool) {
        let Some(&&vm::BodyFrame {
            body,
            block,
            statement,
            ..
        }) = self.body_frames().last()
        else {
            return (false, false);
        };
        let index = self.depth() - 1;
        let position = (block, statement);
        let new = self.tracks.get(index).is_none_or(|track| {
            track.body != body
                || (before && track.positions.contains(&position))
        });
        if new {
            // A function called from a line it is written on (a stage's
            // closure) runs as part of that line; a recursive call
            // arrives anew.
            let caller =
                index.checked_sub(1).and_then(|at| self.tracks.get(at));
            let inherited = caller
                .filter(|caller| caller.body != body)
                .and_then(|caller| caller.line);
            // A caller that never stopped here gets a track of no body.
            self.tracks
                .resize_with(index, || Rc::new(Track::new(usize::MAX, None)));
            self.tracks.push(Rc::new(Track::new(body, inherited)));
        }
        let track = Rc::make_mut(&mut self.tracks[index]);
        if before {
            track.positions.insert(position);
        }
        let fresh = track.nodes.insert(node);
        let line_entered = before && fresh && track.line != line;
        let pipe_entered = fresh && pipe.is_some() && track.pipe != pipe;
        // A node outside every pipe (a stage's piped value, say) leaves
        // the frame at its pipe; a new line leaves it.
        if line_entered {
            self.arrivals += 1;
            track.arrived.insert(line, self.arrivals);
            track.line = line;
            track.pipe = pipe;
        } else if pipe.is_some() {
            track.pipe = pipe;
        }
        (line_entered, pipe_entered)
    }

    /// A value written under `node`: the latest value there, a pipe's
    /// output, or a new input to the pipes it feeds.
    fn wrote(&mut self, node: usize, value: Held) {
        for pipe in self.pipes.iter().filter(|pipe| pipe.left == node) {
            let state = self.states.entry(pipe.node).or_default();
            if state.done {
                *state = PipeState::default();
            }
        }
        if self.pipes.iter().any(|pipe| pipe.node == node) {
            let state = self.states.entry(node).or_default();
            state.output = Some(value.clone());
            state.done = true;
        }
        if self.pipes.iter().any(|pipe| pipe.left == node) {
            self.seen.insert(node, value);
        }
    }

    /// The run is about to run `node`: a pipe takes its input once.
    fn entered(&mut self, node: usize) {
        let Some(pipe) = self.pipes.iter().find(|pipe| pipe.node == node)
        else {
            return;
        };
        let input = self.seen.get(&pipe.left).cloned();
        let state = self.states.entry(node).or_default();
        if !state.locked {
            state.input = input;
            state.locked = true;
        }
    }

    pub(super) fn stopped(
        &mut self,
        reason: &str,
        hits: &[u64],
        text: Option<&str>,
        out: &mut Outgoing,
    ) {
        self.phase = Phase::Stopped;
        self.references.clear();
        let mut body = json!({
            "reason": reason,
            "threadId": THREAD,
            "allThreadsStopped": true,
        });
        if !hits.is_empty() {
            body["hitBreakpointIds"] = json!(hits);
        }
        if let Some(text) = text {
            body["text"] = json!(text);
        }
        out.event("stopped", body);
    }
}

/// Whether a step from `place` ends at this stop: back in a caller, or
/// in its own frame at another pipe or on another line.
fn stepped(
    place: Place,
    depth: usize,
    before: bool,
    line: Option<(usize, usize)>,
    pipe: Option<usize>,
    line_entered: bool,
    pipe_entered: bool,
) -> bool {
    if depth < place.depth {
        return true;
    }
    depth == place.depth
        && ((pipe_entered && pipe.is_some() && pipe != place.pipe)
            || (before && line_entered && line != place.line))
}

/// The member a trace line of a host call names.
fn callee(line: &str) -> Option<&str> {
    line.split(' ').nth(1)
}

/// A host call's trace line up to the reply.
fn call_line(request: &Request, tables: &Tables) -> String {
    let Request::Call {
        declaration,
        arguments,
        environment,
    } = request
    else {
        unreachable!("a run asks only for host calls")
    };
    let declared = &tables.declarations[*declaration];
    let callee = format!(
        "{}.{}",
        tables.namespaces[declared.namespace], declared.label
    );
    let arguments: Vec<String> =
        arguments.iter().map(|value| show(value, tables)).collect();
    let mut line = format!("call {callee} ({})", arguments.join(", "));
    for (key, value) in environment {
        write!(line, " with {} {}", tables.keys[*key], show(value, tables))
            .unwrap();
    }
    line
}
