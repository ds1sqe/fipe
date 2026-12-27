//! Scopes and values available at a stop.
use super::{installed, Debuggee, Held, Phase, PipeState};
use crate::{
    inspect::{self, Item},
    lines,
    protocol::diagnostic,
};
use fipe_base::error::cli;
use fipe_hir::hir::{Definition, Kind, Tables};
use fipe_value::value::Value;
use serde_json::{json, Value as Json};

/// Named items a scope shows.
type Named = Vec<(String, Item)>;

impl Debuggee {
    /// The scopes of a frame: Locals, Captures, Globals, the Pipe of the
    /// top frame's stop, Effects and Budget. See [`Self::evaluate`].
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
        let globals: Named = self
            .globals(tables)
            .map(|(definition, value)| {
                (definition.label.clone(), Item::Value(value.clone()))
            })
            .collect();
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
        let effects = self.effects[..self.calls]
            .iter()
            .enumerate()
            .map(|(index, effect)| {
                ((index + 1).to_string(), Item::Text(effect.line.clone()))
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
        let slots = if let Kind::Function { captures, .. } =
            &tables.nodes[body.node].kind
        {
            captures.as_slice()
        } else {
            &[]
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
            .at(tables, namespace)
            .slice(span)
            .map(str::to_string)
    }

    /// Stored values of the program and its files, in definition order.
    fn globals<'a>(
        &'a self,
        tables: &'a Tables,
    ) -> impl Iterator<Item = (&'a Definition, &'a Value)> {
        self.run
            .machine()
            .globals()
            .filter_map(move |(definition, value)| {
                let definition = &tables.definitions[definition];
                self.files
                    .site(tables, definition.namespace)
                    .is_some_and(|file| file.path.is_some())
                    .then_some((definition, value))
            })
    }

    /// The pipe the stop is at: its mark, the value fed to it, the side
    /// that value is on, whether the stage runs, and the value it gave.
    fn pipe_items(&self, tables: &Tables) -> Option<Vec<(String, Item)>> {
        let node = self.top_node()?;
        let pipe = lines::pipe_of(node, tables, &self.pipes)?;
        let state = self.states.get(&pipe.node);
        let input = state
            .and_then(|state| state.input.as_ref())
            .map(|held| held.0.clone());
        let output = state
            .filter(|state| state.done)
            .and_then(|state| state.output.as_ref())
            .map(|held| held.0.clone());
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
    /// Prefer a stored value in the frame's namespace. If there is
    /// none, use the first matching value in the Globals scope.
    ///
    /// ```
    /// use fipe_dap::{debuggee::Debuggee, lines::Files, run::Host};
    /// use fipe_admit::admit::Executable;
    /// use fipe_host::{Host as StdHost, Policy};
    /// use fipe_semantic::resolve::Origin;
    /// let entry = "use leaf\nanswer: Integer = 24\nleaf.read answer";
    /// let leaf = "pub answer: Integer = 9\n\
    ///             pub read: Integer -> Integer = n => {\n    answer\n}";
    /// let code = Executable::check_script(entry, "owner", vec![("leaf".into(), leaf.into())],
    ///     &fipe_host::declarations(), Default::default(), Default::default(),
    ///     Default::default()).unwrap().into_executable().unwrap();
    /// let host = Host::Live(Box::new(StdHost::new(Policy::none())),
    ///     fipe_host::checked_declarations());
    /// let mut files = Files::default();
    /// let path = std::path::Path::new("leaf.fipe");
    /// files.push_origin(Origin::This, Some("owner.fipe".into()), entry.into());
    /// files.push_origin(Origin::File("leaf".into()), Some(path.into()), leaf.into());
    /// let mut run = Debuggee::new(&code, files, host, None, None).unwrap();
    /// run.set_breakpoints(path, &[serde_json::json!({"line": 3})]);
    /// run.start(false);
    /// run.advance(100, &mut Default::default());
    /// assert_eq!(run.evaluate("answer", 0).unwrap()["result"], "9");
    /// assert_eq!(run.evaluate("answer", 1).unwrap()["result"], "24");
    /// assert!(run.scopes(0).iter().any(|scope| scope["name"] == "Globals"));
    /// ```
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
            return Err(diagnostic(
                &cli::DAP_EXPRESSION,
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
            .find(|(bound, _)| bound == name)
            .map(|(_, item)| item)
            .or_else(|| {
                let namespace = self.stack_namespace(tables, frame);
                self.globals(tables)
                    .filter(|(definition, _)| definition.label == name)
                    // Equal keys keep the first value in Globals order.
                    .min_by_key(|(definition, _)| {
                        Some(definition.namespace) != namespace
                    })
                    .map(|(_, value)| Item::Value(value.clone()))
            });
        let Some(item) = found else {
            return Err(diagnostic(
                &cli::DAP_UNBOUND,
                format_args!("{name} is not bound in this frame"),
            ));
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
    let Some(Held(Value::Record(record))) =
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
