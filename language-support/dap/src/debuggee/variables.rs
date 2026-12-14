//! Scopes and values available at a stop.
use super::{installed, Debuggee, Phase, PipeState};
use crate::{
    inspect::{self, Item},
    lines,
};
use fipe_hir::hir::{Kind, Tables};
use fipe_value::value::Value;
use serde_json::{json, Value as Json};

/// Named items a scope shows.
type Named = Vec<(String, Item)>;

impl Debuggee {
    /// The scopes of a frame: Locals, Captures, Globals, the Pipe of the
    /// top frame's stop, Effects and Budget.
    pub fn scopes(&mut self, frame: usize) -> Vec<Json> {
        let view = installed(self.run.machine());
        let tables = view.tables();
        let mut scopes = Vec::new();
        let (locals, captures) = self.frame_values(frame, tables);
        if !matches!(self.phase, Phase::Faulted(_)) {
            let reference = self.references.add(locals);
            scopes.push(scope("Locals", reference));
            if !captures.is_empty() {
                let reference = self.references.add(captures);
                scopes.push(scope("Captures", reference));
            }
        }
        let globals = self.globals(tables);
        if !globals.is_empty() {
            let reference = self.references.add(globals);
            scopes.push(scope("Globals", reference));
        }
        if frame == 0 {
            if let Some(items) = self.pipe_items(tables) {
                let reference = self.references.add(items);
                scopes.push(scope("Pipe", reference));
            }
        }
        let effects = self
            .effects
            .iter()
            .enumerate()
            .map(|(index, line)| {
                ((index + 1).to_string(), Item::Text(line.clone()))
            })
            .collect();
        let reference = self.references.add(effects);
        scopes.push(scope("Effects", reference));
        let reference = self.references.add(self.budget_items());
        scopes.push(scope("Budget", reference));
        scopes
    }

    /// The named locals and the captures of the frame `frame` from the
    /// top, each named by the slot it holds.
    fn frame_values(&self, frame: usize, tables: &Tables) -> (Named, Named) {
        let frames = self.body_frames();
        let Some(frame) = frames.iter().rev().nth(frame) else {
            return (Vec::new(), Vec::new());
        };
        let view = self.view();
        let body = &view.bodies()[frame.body];
        let locals = body
            .locals
            .iter()
            .zip(&frame.locals)
            .filter_map(|(local, value)| {
                let name = self.slot_name(local.slot?, tables)?;
                Some((name, Item::Value(value.clone())))
            })
            .collect();
        let slots = match &tables.nodes[body.node].kind {
            Kind::Function { captures, .. } => captures.as_slice(),
            _ => &[],
        };
        let captures = frame
            .captures
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let name = slots
                    .get(index)
                    .and_then(|slot| self.slot_name(*slot, tables))
                    .unwrap_or_else(|| format!("capture {index}"));
                (name, Item::Value(value.clone()))
            })
            .collect();
        (locals, captures)
    }

    /// The name the source binds a slot to.
    fn slot_name(&self, slot: usize, tables: &Tables) -> Option<String> {
        let (namespace, span) = tables.slots.get(slot)?.name?;
        self.files
            .slice(&tables.namespaces[namespace], span)
            .map(str::to_string)
    }

    /// The module-level values the runs so far stored, of the program
    /// and the file modules it loaded, by name.
    fn globals(&self, tables: &Tables) -> Named {
        self.run
            .machine()
            .globals()
            .filter_map(|(definition, value)| {
                let definition = &tables.definitions[definition];
                let namespace = &tables.namespaces[definition.namespace];
                self.files
                    .get(namespace)
                    .is_some_and(|file| file.path.is_some())
                    .then(|| {
                        (definition.label.clone(), Item::Value(value.clone()))
                    })
            })
            .collect()
    }

    /// The pipe the stop is at: its mark, the value fed to it, the side
    /// that value is on, whether the stage runs, and the value it gave.
    fn pipe_items(&self, tables: &Tables) -> Option<Vec<(String, Item)>> {
        let node = self.current?;
        let pipe = lines::pipe_of(node, tables, &self.pipes)?;
        let state = self.states.get(&pipe.node);
        let input = state.and_then(|state| state.input.clone());
        let output = state
            .filter(|state| state.done)
            .and_then(|state| state.output.clone());
        let side = input
            .as_ref()
            .and_then(|value| inspect::side(value, tables));
        let mut items =
            vec![(String::from("mark"), Item::Text(pipe.mark.to_string()))];
        items.push((
            String::from("in"),
            input.map_or_else(
                || Item::Text(String::from("not reached")),
                Item::Value,
            ),
        ));
        items.push((
            String::from("side"),
            Item::Text(String::from(match (side, pipe.mark) {
                (Some(true), "||" | "&&") if input_is_bool(state, tables) => {
                    "true"
                }
                (Some(false), "||" | "&&") if input_is_bool(state, tables) => {
                    "false"
                }
                (Some(true), _) => "good",
                (Some(false), _) => "bad",
                (None, _) => "value",
            })),
        ));
        items.push((
            String::from("stage"),
            Item::Text(String::from(match side {
                _ if pipe.mark == "|" => "runs",
                Some(good) if pipe.runs(good) => "runs",
                Some(_) => "skipped",
                None if state.and_then(|s| s.input.as_ref()).is_some() => {
                    "runs"
                }
                None => "not reached",
            })),
        ));
        items.push((
            String::from("out"),
            output.map_or_else(
                || Item::Text(String::from("not yet")),
                Item::Value,
            ),
        ));
        Some(items)
    }

    fn budget_items(&self) -> Vec<(String, Item)> {
        let charged = self.run.machine().charged();
        let mut items = Vec::new();
        match self.run.machine().budget() {
            Some(budget) => {
                items.push((
                    String::from("remaining"),
                    Item::Text(budget.saturating_sub(charged).to_string()),
                ));
                items.push((
                    String::from("budget"),
                    Item::Text(budget.to_string()),
                ));
            }
            None => items.push((
                String::from("remaining"),
                Item::Text(String::from("unbounded")),
            )),
        }
        items.push((String::from("charged"), Item::Text(charged.to_string())));
        items
    }

    /// The variables behind a reference.
    pub fn variables(&mut self, reference: u64) -> Option<Json> {
        let view = installed(self.run.machine());
        let tables = view.tables();
        self.references.variables(reference, tables)
    }

    /// The value of a name bound in a frame: its latest local of that
    /// name, else a capture, else a module-level value.
    ///
    /// # Errors
    /// When `expression` is not a name, or names nothing in the frame.
    pub fn evaluate(
        &mut self,
        expression: &str,
        frame: usize,
    ) -> Result<Json, String> {
        let name = expression.trim();
        if !is_name(name) {
            return Err(String::from(
                "evaluate takes a name bound in the frame, not an expression",
            ));
        }
        let view = installed(self.run.machine());
        let tables = view.tables();
        let (locals, captures) = self.frame_values(frame, tables);
        let found = locals
            .into_iter()
            .rev()
            .chain(captures)
            .chain(self.globals(tables))
            .find(|(bound, _)| bound == name);
        let Some((_, item)) = found else {
            return Err(format!("{name} is not bound in this frame"));
        };
        let variable = self.references.variable(name, &item, tables);
        Ok(json!({
            "result": variable["value"],
            "variablesReference": variable["variablesReference"],
        }))
    }
}

/// Whether a text is one name: a letter or `_`, then letters, digits and
/// `_`.
fn is_name(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|first| first.is_alphabetic() || first == '_')
        && text.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
}

fn input_is_bool(state: Option<&PipeState>, tables: &Tables) -> bool {
    let Some(Value::Record(record)) =
        state.and_then(|state| state.input.as_ref())
    else {
        return false;
    };
    tables
        .meanings
        .get(record.meaning)
        .is_some_and(|meaning| meaning.label == "Bool")
}

fn scope(name: &str, reference: u64) -> Json {
    json!({ "name": name, "variablesReference": reference, "expensive": false })
}
