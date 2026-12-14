//! The minimal application Host (`examples/minimal_host`) against the
//! Standard-style path: the same portable transform, the same storage
//! meaning, different grants.
//!
//! The Standard-style path is the trusted `vm::Machine` request/reply driver
//! that the Standard adapter and `examples/custom_host.rs` use. It answers
//! every declared member, `write` included. The minimal Host runs on the
//! checked admission path and grants only the read-only store and its
//! output stream.
extern crate alloc;

#[path = "../examples/minimal_host/host.rs"]
mod host;

use alloc::rc::Rc;
use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, Entry, Invocation, Limits,
        Profile, ProfileLimits, RunError, RunLimits, Transport,
    },
    check,
    embed::{Outcome, Reply, Request},
    session::Session,
    value::{Reason, Value},
    vm::{Fault, Machine, Stop},
};
use host::{Event, MinimalHost, Store};

const DOCS: &[(&str, &str)] = &[("motd", "hello, fipe")];

/// The Standard-style Host: trusted `Machine`, every member answered by its
/// label, a writable store.
struct StandardStyle {
    session: Session,
    machine: Machine,
    store: Store,
}

impl StandardStyle {
    fn new() -> Self {
        let mut store = Store::new(DOCS);
        store.writable = true;
        Self {
            session: Session::new(host::declarations()),
            machine: Machine::new(Some(1_000_000)),
            store,
        }
    }

    fn run(
        &mut self,
        line: &str,
        input: Option<Value>,
    ) -> Result<Value, Fault> {
        let mut outcome = self.session.line(line);
        let report = loop {
            match outcome {
                Outcome::Done(report) => break report,
                Outcome::Request(Request::File { stem }) => {
                    let text = host::BUNDLE
                        .iter()
                        .find(|(name, _)| *name == stem)
                        .map(|(_, text)| String::from(*text));
                    outcome = self.session.reply(Reply::File(text));
                }
                Outcome::Request(Request::Call { .. }) => unreachable!(),
            }
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let program = check::program(report.unit.as_ref().unwrap());
        let mut outcome = match input {
            Some(input) => {
                self.machine.run_with_input(&program, input).unwrap()
            }
            None => self.machine.run(&program),
        };
        let result = loop {
            match outcome {
                Outcome::Done(result) => break result,
                Outcome::Request(Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    let label = program.tables.borrow().declarations
                        [declaration]
                        .label
                        .clone();
                    let text = |at: usize| match &arguments[at] {
                        Value::Text(text) => text.to_string(),
                        other => panic!("text, not {other:?}"),
                    };
                    let answer = match label.as_str() {
                        "open" => {
                            let witness =
                                self.machine.pending_resource_type().unwrap();
                            self.store.open(witness, &text(0))
                        }
                        "read" => self.store.read(&arguments[0]),
                        "close" => self.store.close(&arguments[0]),
                        "write" => self.store.write(&text(0), &text(1)),
                        "emit" => Ok(self.store.emit(&text(0))),
                        other => panic!("undeclared {other}"),
                    };
                    outcome =
                        self.machine.reply(&program, Reply::Value(answer));
                }
                Outcome::Request(Request::File { .. }) => unreachable!(),
            }
        };
        self.store.close_all();
        result
    }
}

fn minimal() -> MinimalHost {
    MinimalHost::new(DOCS)
}

fn checked(app: &mut MinimalHost, line: &str) -> host::Line {
    app.check(line).unwrap()
}

fn host_fault(result: &Result<Value, Fault>) -> &str {
    match result {
        Err(Fault {
            reason: Reason::Host(message),
            ..
        }) => message,
        other => panic!("a Host Fault, not {other:?}"),
    }
}

const SHOUT: &str = "use report\nreport.shout";

#[test]
fn the_same_transform_gives_the_same_result_progress_and_close() {
    let mut standard = StandardStyle::new();
    let expected = standard.run(SHOUT, Some(Value::text("motd")));

    let mut app = minimal();
    let code = checked(&mut app, SHOUT);
    let result = app.run(&code, Some(Value::text("motd"))).unwrap();

    assert_eq!(result, Ok(Value::Int(11)));
    assert_eq!(result, expected);
    assert_eq!(app.store.output, ["HELLO, FIPE"]);
    assert_eq!(app.store.output, standard.store.output);
    // Progress and close: the same Host steps in the same order, the script
    // closing its own handle, nothing left for the application to close.
    let steps = [
        Event::Open(1),
        Event::Read(1),
        Event::Close(1),
        Event::Emit("HELLO, FIPE".into()),
    ];
    assert_eq!(app.store.events, steps);
    assert_eq!(standard.store.events, steps);
    assert_eq!((app.store.live(), standard.store.live()), (0, 0));
    assert_eq!(app.store.calls, standard.store.calls);
}

#[test]
fn an_ungranted_member_is_refused_before_init_and_a_subset_still_runs() {
    let audit = "use audit\naudit.stamp";

    // Standard grants `write`: module init emits, then the write lands.
    let mut standard = StandardStyle::new();
    assert_eq!(
        standard.run(audit, Some(Value::text("motd"))),
        Ok(Value::Unit)
    );
    assert_eq!(
        standard.store.events,
        [Event::Emit("audit".into()), Event::Write("motd".into())]
    );
    assert_eq!(standard.store.doc("motd"), Some("seen"));

    // The minimal Host has no `write` entry: refused with a typed error,
    // before module init or any handler, nothing opened.
    let mut app = minimal();
    let code = checked(&mut app, audit);
    let refused = app.run(&code, Some(Value::text("motd")));
    assert!(
        matches!(refused, Err(RunError::MissingMember { .. })),
        "{refused:?}"
    );
    assert_eq!(app.store.calls, 0);
    assert!(app.store.events.is_empty());
    assert!(app.store.output.is_empty());
    assert_eq!(app.store.live(), 0);
    assert_eq!(app.store.doc("motd"), Some("hello, fipe"));
    // The refusal left the machine idle: no run to step.
    assert_eq!(
        app.machine.next_stop(RunLimits::default()).err(),
        Some(RunError::InvalidCall)
    );

    // A compatible subset on the same machine runs. The refused line was
    // withdrawn, so `audit`'s init does not run here either.
    let code = checked(&mut app, SHOUT);
    assert_eq!(
        app.run(&code, Some(Value::text("motd"))).unwrap(),
        Ok(Value::Int(11))
    );
    assert_eq!(app.store.output, ["HELLO, FIPE"]);
}

#[test]
fn each_operation_rechecks_the_current_grant() {
    let mut app = minimal();
    let code = checked(&mut app, SHOUT);
    let limits = RunLimits::default();
    app.machine
        .begin_with_input(&code.code, Value::text("motd"), limits)
        .unwrap();
    // The application schedules each step; it revokes reads after `open`.
    let result = loop {
        match app.machine.next_stop(limits).unwrap() {
            Stop::Request(_) => {
                let (call, reply) = app
                    .machine
                    .dispatch(&mut app.store, limits)
                    .unwrap()
                    .into_parts();
                app.store.granted = false;
                app.machine.answer(&call, reply, limits).unwrap();
            }
            Stop::Done(result) => break result,
            Stop::Before(_) | Stop::After(..) => {}
        }
    };
    assert_eq!(host_fault(&result), "read not granted");
    assert_eq!(
        app.store.events,
        [Event::Open(1), Event::Denied("read not granted")]
    );
    // The application cleans up the handle the Faulted run left open.
    assert_eq!(app.store.live(), 1);
    assert_eq!(app.store.close_all(), 1);
    assert_eq!(app.store.live(), 0);
    assert!(app.store.output.is_empty());
}

#[test]
fn each_operation_rechecks_the_handle_lifetime_on_both_hosts() {
    // Closed inside the run.
    let closed = "use store\nname => {\n  doc = store.open name\n  store.close doc\n  store.read doc\n}";
    let mut standard = StandardStyle::new();
    let expected = standard.run(closed, Some(Value::text("motd")));
    let mut app = minimal();
    let code = checked(&mut app, closed);
    let result = app.run(&code, Some(Value::text("motd"))).unwrap();
    assert_eq!(host_fault(&result), "closed document");
    assert_eq!(host_fault(&expected), "closed document");
    let steps = [
        Event::Open(1),
        Event::Close(1),
        Event::Denied("closed document"),
    ];
    assert_eq!(app.store.events, steps);
    assert_eq!(standard.store.events, steps);

    // Closed by the application when the run that opened it ended: a later
    // run holding the same handle is refused at its next operation.
    let mut app = minimal();
    let keep = checked(&mut app, "use store\nkept = store.open \"motd\"");
    assert_eq!(app.run(&keep, None).unwrap(), Ok(Value::Unit));
    assert_eq!(app.store.events, [Event::Open(1), Event::Close(1)]);
    let reuse = checked(&mut app, "use store\nstore.read kept");
    let result = app.run(&reuse, None).unwrap();
    assert_eq!(host_fault(&result), "closed document");
    assert_eq!(app.store.live(), 0);
}

/// A profile whose `read` handler answers with a reply its call cannot
/// take, so a run fails at the `reply` step after `open` succeeded.
fn broken_read_profile() -> Rc<Profile<'static, Store, Reply>> {
    let checked_declarations = CheckedDeclarations::check(
        &host::declarations(),
        &[],
        Limits::default(),
    )
    .unwrap();
    let selector = |name: &str| {
        checked_declarations
            .members()
            .iter()
            .position(|member| member.member.name == name)
            .and_then(|selector| checked_declarations.declaration(selector))
            .unwrap()
    };
    let entries = vec![
        Entry::new(
            selector("open"),
            Transport::Value,
            |store: &mut Store, mut call: Invocation<'_>| {
                let name = match call.arguments().first() {
                    Some(Value::Text(name)) => name.to_string(),
                    other => panic!("a name, not {other:?}"),
                };
                let witness = call.pending_resource_type().unwrap();
                Reply::Value(store.open(witness, &name))
            },
        ),
        Entry::new(
            selector("read"),
            Transport::Value,
            |_: &mut Store, _: Invocation<'_>| Reply::File(None),
        ),
        Entry::new(
            selector("close"),
            Transport::Value,
            |store: &mut Store, call: Invocation<'_>| {
                Reply::Value(store.close(&call.arguments()[0]))
            },
        ),
        Entry::new(
            selector("emit"),
            Transport::Scalar,
            |store: &mut Store, call: Invocation<'_>| {
                let line = match call.arguments().first() {
                    Some(Value::Text(line)) => line.to_string(),
                    other => panic!("a line, not {other:?}"),
                };
                Reply::Value(Ok(store.emit(&line)))
            },
        ),
    ];
    Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
    )
}

#[test]
fn a_run_refused_at_a_later_step_still_closes_its_handles() {
    let mut app = minimal();
    app.machine = CheckedMachine::new(broken_read_profile(), Some(1_000_000));
    let code = checked(&mut app, SHOUT);
    let refused = app.run(&code, Some(Value::text("motd")));
    assert_eq!(refused, Err(RunError::InvalidReply));
    assert_eq!(app.store.events, [Event::Open(1), Event::Close(1)]);
    assert_eq!(app.store.live(), 0);
}
