#![no_std]
//! An application-owned execution environment for the supplied Fipe facade.
extern crate alloc;

use alloc::{rc::Rc, vec, vec::Vec};
use fipe::{
    admit::{
        CheckedMachine, Entry, Executable, CheckedDeclarations, Invocation, Limits,
        ProducerLimits, Profile, ProfileLimits, RunError, RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    library::{self, env},
    value::{Prelude, Record, Value},
};

pub const MEMBERS: [&str; 4] = ["args", "get", "vars", "cwd"];

/// The invocation borrows its arguments and base. Each lookup or enumeration
/// reads the current application rows, which may arrive in any order.
#[derive(Default)]
pub struct Environment<'a> {
    args: &'a [&'a str],
    cwd: Option<&'a str>,
    pub cwd_granted: bool,
    pub rows: Option<Vec<(&'a str, &'a str)>>,
    pub readable: &'a [&'a str],
    pub enumerate: bool,
    pub calls: usize,
    pub reads: usize,
}

impl<'a> Environment<'a> {
    #[must_use]
    pub fn new(args: &'a [&'a str], cwd: Option<&'a str>) -> Self {
        Self {
            args,
            cwd,
            ..Self::default()
        }
    }

    fn arguments(&self) -> Result<Value, &'static str> {
        count_limit(self.args.len())?;
        let mut bytes = 0;
        for arg in self.args {
            charge(&mut bytes, arg.len())?;
            valid_text(arg)?;
        }
        Ok(Value::seq(
            self.args.iter().map(|arg| Value::text(arg)).collect(),
        ))
    }

    fn get(
        &mut self,
        name: &str,
        prelude: &Prelude,
    ) -> Result<Value, &'static str> {
        let rows = self.rows.as_ref().ok_or("Unavailable")?;
        if !self.readable.contains(&name) {
            return Err("Denied");
        }
        valid_name(name)?;
        self.reads += 1;
        count_limit(rows.len())?;
        let mut matches = rows.iter().filter(|(key, _)| *key == name);
        if let Some((_, value)) = matches.next() {
            if matches.next().is_some() {
                return Err("InvalidName");
            }
            valid_text(value)?;
            Ok(prelude.just(Value::text(value)))
        } else {
            Ok(prelude.nothing())
        }
    }

    fn vars(&mut self) -> Result<Value, &'static str> {
        let rows = self.rows.as_ref().ok_or("Unavailable")?;
        if !self.enumerate {
            return Err("Denied");
        }
        self.reads += 1;
        count_limit(rows.len())?;
        let mut bytes = 0;
        for &(key, value) in rows {
            charge(&mut bytes, key.len())?;
            charge(&mut bytes, value.len())?;
            valid_name(key)?;
            valid_text(value)?;
        }
        let mut sorted = rows.clone();
        sorted.sort_unstable_by_key(|&(key, _)| key);
        if sorted.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err("InvalidName");
        }
        Ok(Value::seq(
            sorted
                .into_iter()
                .map(|(key, value)| {
                    Value::Tuple(Rc::new(vec![
                        Value::text(key),
                        Value::text(value),
                    ]))
                })
                .collect(),
        ))
    }

    fn base(&self) -> Result<Value, &'static str> {
        let base = self.cwd.ok_or("Unavailable")?;
        if !self.cwd_granted {
            return Err("Denied");
        }
        if base.len() > 16_384 || base.chars().count() > 4096 {
            return Err("LimitExceeded");
        }
        if base.contains('\0') {
            return Err("InvalidPath");
        }
        Ok(Value::text(base))
    }

    fn reply(&mut self, call: &Invocation<'_>) -> Reply {
        self.calls += 1;
        let tables = call.tables();
        let member = &tables.declarations[call.declaration()];
        let prelude = Prelude::new(tables);
        let result = match (member.label.as_str(), call.arguments()) {
            ("args", [Value::Unit]) => self.arguments(),
            ("get", [Value::Text(key)]) => self.get(key, &prelude),
            ("vars", [Value::Unit]) => self.vars(),
            ("cwd", [Value::Unit]) => self.base(),
            _ => {
                return Reply::Value(Err("unexpected environment call".into()))
            }
        };
        let value = match result {
            Ok(value) => prelude.ok(value),
            Err(label) => {
                let (meaning, error) = tables
                    .meanings
                    .iter()
                    .enumerate()
                    .find(|(_, m)| {
                        m.namespace == member.namespace && m.label == "Error"
                    })
                    .expect("declared environment.Error");
                let constructor = error
                    .constructors
                    .iter()
                    .position(|c| c.label == label)
                    .expect("declared error constructor");
                prelude.err(Value::Record(Rc::new(Record {
                    meaning,
                    constructor,
                    fields: vec![],
                })))
            }
        };
        Reply::Value(Ok(value))
    }
}

const fn count_limit(count: usize) -> Result<(), &'static str> {
    if count > 4096 {
        Err("LimitExceeded")
    } else {
        Ok(())
    }
}

fn charge(bytes: &mut usize, size: usize) -> Result<(), &'static str> {
    *bytes = bytes
        .checked_add(size)
        .filter(|n| *n <= 1_048_576)
        .ok_or("LimitExceeded")?;
    Ok(())
}

fn valid_name(name: &str) -> Result<(), &'static str> {
    if name.len() > 4096 {
        Err("LimitExceeded")
    } else if name.is_empty() || name.contains(['\0', '=']) {
        Err("InvalidName")
    } else {
        Ok(())
    }
}

fn valid_text(text: &str) -> Result<(), &'static str> {
    if text.len() > 65_536 {
        Err("LimitExceeded")
    } else if text.contains('\0') {
        Err("InvalidText")
    } else {
        Ok(())
    }
}

fn declarations() -> Declarations {
    let mut decls = Declarations::new();
    for &(name, source) in env::DECLARATIONS {
        decls.module(name, source).unwrap();
    }
    decls
}

/// Check a fixture script with the packaged facade and its original path binding.
///
/// # Panics
/// Panics if the fixture or its supplied sources do not check.
#[must_use]
pub fn script(source: &str) -> Executable {
    let input = library::prepare_bound(
        env::SOURCES,
        &["std"],
        &declarations(),
        library::Limits {
            modules: env::SOURCES.len(),
            source_bytes: 65_536,
        },
        env::BINDINGS,
    )
    .unwrap();
    let report = Executable::check_prepared_script(
        source,
        "main",
        vec![],
        &input,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.into_executable().unwrap()
}

/// Run a checked fixture on just the selected environment handlers.
///
/// # Errors
/// Returns the Core admission or dispatch error, including a missing handler.
///
/// # Panics
/// Panics on an invalid fixture profile, unexpected request or VM fault.
pub fn run(
    host: &mut Environment<'_>,
    installed: &[&str],
    code: &Executable,
) -> Result<Value, RunError> {
    let checked_declarations =
        CheckedDeclarations::check(&declarations(), &[], Limits::default()).unwrap();
    let entries = installed
        .iter()
        .map(|name| {
            let selector = checked_declarations
                .members()
                .iter()
                .position(|m| m.member.name == *name)
                .unwrap();
            Entry::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Value,
                |host: &mut Environment<'_>, call| host.reply(&call),
            )
        })
        .collect();
    let profile =
        Profile::new(checked_declarations, entries, ProfileLimits::default()).unwrap();
    let mut machine = CheckedMachine::new(Rc::new(profile), Some(10_000_000));
    let limits = RunLimits::default();
    let mut outcome = machine.run(code, limits)?;
    loop {
        match outcome {
            Outcome::Done(value) => {
                return Ok(value.expect("fixture execution"))
            }
            Outcome::Request(Request::Call { .. }) => {
                let (id, reply) = machine.dispatch(host, limits)?.into_parts();
                outcome = machine.reply(&id, reply, limits)?;
            }
            Outcome::Request(other) => panic!("unexpected request {other:?}"),
        }
    }
}
