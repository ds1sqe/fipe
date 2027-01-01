//! Shared session and guard fixtures and examples loaded by relative path.

mod common;

use common::host::host;
use fipe::{
    ast::{Entry, ExprKind},
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    resolve::{Origin, Reason, Target},
    session::{Diagnostic, Report, Session},
    token::Span,
    types::Type,
    value::Value,
    vm::Machine,
};

fn done(outcome: Outcome<Report>) -> Report {
    match outcome {
        Outcome::Done(report) => report,
        Outcome::Request(request) => panic!("unexpected {request:?}"),
    }
}

/// A line that must check.
fn ok(session: &mut Session, text: &str) -> Report {
    let report = done(session.line(text));
    assert_eq!(report.diagnostics, [], "{text:?}");
    report
}

/// The target of the line's name expression at `span`, in line bytes.
fn target(report: &Report, span: Span) -> &Target {
    let module = report.module.as_ref().unwrap();
    let resolved = report.resolved.as_ref().unwrap();
    resolved
        .expressions()
        .find(|(id, _)| {
            let expr = module.expr(*id).unwrap();
            matches!(expr.kind, ExprKind::Name(_))
                && expr.span.start == report.offset + span.start
                && expr.span.end == report.offset + span.end
        })
        .map_or_else(|| panic!("no name at {span:?}"), |(_, target)| target)
}

const fn span(start: usize, end: usize) -> Span {
    Span { start, end }
}

fn unknown_name(report: &Report) -> Vec<Span> {
    report
        .diagnostics
        .iter()
        .map(|diagnostic| match diagnostic {
            Diagnostic::Resolve(error)
                if error.reason == Reason::UnknownName =>
            {
                error.span
            }
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn use_requests_a_file_module_once() {
    let mut session = Session::new(host());
    let Outcome::Request(request) = session.line("use geometry.Point") else {
        panic!()
    };
    assert_eq!(
        request,
        Request::File {
            stem: "geometry".into()
        }
    );
    let text = include_str!("../Documentation/examples/geometry.fipe");
    let report = done(session.reply(Reply::File(Some(text.into()))));
    assert_eq!(file_errors(&report, text), []);
    assert_eq!(session.source(), "use geometry.Point\n\n");
    let report = ok(&mut session, "Point 1");
    assert_eq!(
        target(&report, span(0, 5)),
        &Target::Constructor {
            origin: Origin::File("geometry".into()),
            ty: "Point".into(),
            name: "Point".into(),
        }
    );
    ok(&mut session, "use geometry.Polar");
}

fn file_record_identity(report: &Report, value: &Value) -> (usize, String) {
    let Value::Record(record) = value else {
        panic!("expected record: {value:?}")
    };
    let tables = report.unit.as_ref().unwrap().tables();
    let meaning = &tables.meanings[record.meaning];
    (
        record.meaning,
        format!("{}.{}", tables.namespaces[meaning.namespace], meaning.label),
    )
}

/// The scheme a query reports for its one line.
fn query(session: &mut Session, text: &str) -> String {
    let report = done(session.query(text));
    assert_eq!(report.diagnostics, [], "{text:?}");
    let [fipe::ast::Entry::Line(id)] = report.entries() else {
        panic!("{text:?}")
    };
    let typed = report.typed.as_ref().unwrap();
    typed.binding(*id).unwrap().to_string()
}

/// Each file diagnostic of a report: (stem, spelling in `text`).
fn file_errors<'a>(report: &Report, text: &'a str) -> Vec<(String, &'a str)> {
    let source = fipe::token::Source::new(text);
    report
        .diagnostics
        .iter()
        .filter_map(|diagnostic| {
            let (stem, span) = match diagnostic {
                Diagnostic::File { stem, error } => (stem, error.span),
                Diagnostic::FileResolve { stem, error } => (stem, error.span),
                Diagnostic::FileType { stem, error } => (stem, error.span),
                _ => return None,
            };
            Some((stem.clone(), source.slice(span).unwrap()))
        })
        .collect()
}

/// The type of a line's one expression, or a query's scheme.
fn line_type(session: &mut Session, text: &str) -> String {
    let report = ok(session, text);
    let [fipe::ast::Entry::Line(id)] = report.entries() else {
        panic!("{text:?}")
    };
    report
        .typed
        .as_ref()
        .unwrap()
        .expr(*id)
        .unwrap()
        .to_string()
}

fn only_resolve(report: &Report) -> (Reason, Span) {
    let [Diagnostic::Resolve(error)] = report.diagnostics.as_slice() else {
        panic!("{:?}", report.diagnostics)
    };
    (error.reason.clone(), error.span)
}

/// The reasons of a line's type diagnostics.
fn type_reasons(report: &Report) -> Vec<fipe::infer::Reason> {
    report
        .diagnostics
        .iter()
        .map(|diagnostic| match diagnostic {
            Diagnostic::Type(error) => error.reason.clone(),
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn the_mutually_claimed_example_checks_as_one_session_unit() {
    let source = include_str!("../Documentation/examples/03-types.fipe");
    let mut session = Session::new(host());
    // Interactive input omits the file's empty module-documentation block.
    let report = done(session.line(&source.replacen("##\n\n", "", 1)));
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
}

const RECOVERY_FOREIGN: &str = "pub type Key where self.inspect: Integer\npub type Cell<T>: Key { pub value: T }\nimpl Cell<U>: Key { inspect: Eq U => Self -> Integer = self => 1 }\npub accept: Key -> Key = x => x";

fn recovery_session() -> (Session, Machine) {
    let mut session = Session::new(Declarations::new());
    let mut machine = Machine::new(Some(100_000));
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "keep = 7"),
        Value::Unit
    );
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "same = a b => a == b"),
        Value::Unit
    );
    assert!(
        matches!(session.line("use foreign"), Outcome::Request(Request::File { stem }) if stem == "foreign")
    );
    let report =
        done(session.reply(Reply::File(Some(RECOVERY_FOREIGN.into()))));
    assert!(report.diagnostics.iter().any(|d| matches!(d, Diagnostic::FileType { stem, error } if stem == "foreign" && matches!(error.reason, fipe::infer::Reason::ClaimBlock { .. }))));
    assert!(report.unit.is_none());
    assert!(report.accepted.is_some());
    (session, machine)
}

fn run_recovery_line(
    session: &mut Session,
    machine: &mut Machine,
    text: &str,
) -> Value {
    let report = ok(session, text);
    let program = check::program(
        report
            .unit
            .as_ref()
            .unwrap_or_else(|| panic!("executable healthy line: {text}")),
    );
    match machine.run(&program) {
        Outcome::Done(Ok(value)) => value,
        outcome => panic!("{text}: {outcome:?}"),
    }
}

const SESSION_GUARD_HOST: &str = "pub type Box<T>: Ord { pub payload: Vec<T>, pub rank: Integer }\nimpl Box<a>: Eq { eq: Self -> (self: Self) -> Bool = other self => self.rank == other.rank }\nimpl Box<a>: Ord { cmp: Self -> (self: Self) -> Ordering = other self => self.rank.cmp other.rank }\npub relay: a -> a\npub items: a -> a\npub after: () -> Integer\npub load: () -> a\n";
const SESSION_GUARD_SETUP: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Integer -> Sorted<a> -> Integer = n xs => host.after ()\nmake_guard: Ord a => [a; 2] -> (Integer -> Sorted<a> -> Integer) = sample => host.relay keep<a>\n";
const SESSION_GUARD_WEAK: &str = "[boxes] = [[host.Box [] 1, host.Box [] 2]]\n";
const SESSION_GUARD_STORE: &str = "[f] = [make_guard boxes]\n";

fn session_guard_line(
    session: &mut Session,
    source: &str,
    stage: &str,
) -> Report {
    let report = done(session.line(source));
    assert!(
        report.diagnostics.is_empty(),
        "{stage}: {:?}",
        report.diagnostics
    );
    assert!(report.accepted.is_some(), "{stage}: line must be accepted");
    report
}

fn session_guard_test_arguments(
    predicate: &fipe::hir::Predicate,
    test: usize,
) -> Option<&[fipe::hir::Type]> {
    use fipe::hir::Predicate;
    let mut pending = vec![predicate];
    while let Some(predicate) = pending.pop() {
        match predicate {
            Predicate::All(parts) | Predicate::Any(parts) => {
                pending.extend(parts);
            }
            Predicate::Not(inner) => pending.push(inner),
            Predicate::Function { parameter, result } => {
                pending.push(result);
                pending.push(parameter);
            }
            Predicate::Test { index, meanings } if *index == test => {
                return Some(meanings)
            }
            Predicate::Nonzero { .. } | Predicate::Test { .. } => {}
        }
    }
    None
}

fn session_guard_source_test(program: &fipe::mir::Program) -> usize {
    let tables = program.tables.borrow();
    let tests: Vec<_> = tables
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            (tables.namespaces[test.namespace] == "line 1"
                && SESSION_GUARD_SETUP.get(test.span.start..test.span.end)
                    == Some("is_sorted self"))
            .then_some(index)
        })
        .collect();
    assert_eq!(
        tests.len(),
        1,
        "stage setup identity: one actual line1 Sorted Test"
    );
    tests[0]
}

fn assert_session_guard_box(
    ty: &fipe::hir::Type,
    tables: &fipe::hir::Tables,
    fixed: Option<usize>,
) -> usize {
    use fipe::hir::Type as IrType;
    let IrType::Meaning { index, arguments } = ty else {
        panic!("actual captured Box meaning: {ty:?}")
    };
    assert_eq!(tables.meanings[*index].label, "Box");
    assert_eq!(tables.namespaces[tables.meanings[*index].namespace], "host");
    let [argument] = arguments.as_slice() else {
        panic!("one actual Box argument: {arguments:?}")
    };
    fixed.map_or_else(|| {
            let IrType::Session(slot) = argument else {
                panic!("actual unresolved Session inside captured Box, not an unused table slot: {ty:?}")
            };
            assert!(tables.session_meanings[*slot].is_none());
            *slot
        }, |slot| {
            let IrType::Meaning { index, arguments } = argument else {
                panic!("current test receives Box<Integer>: {ty:?}")
            };
            assert_eq!(tables.meanings[*index].label, "Integer");
            assert_eq!(
                tables.namespaces[tables.meanings[*index].namespace],
                "prelude"
            );
            assert!(arguments.is_empty());
            assert!(matches!(
                tables.session_meanings[slot],
                Some(IrType::Meaning { .. })
            ));
            slot
        })
}

fn assert_session_guard_fixed_slot(tables: &fipe::hir::Tables, slot: usize) {
    let Some(fipe::hir::Type::Meaning { index, arguments }) =
        &tables.session_meanings[slot]
    else {
        panic!("stage fix: actual captured Session slot resolves Integer")
    };
    assert_eq!(tables.meanings[*index].label, "Integer");
    assert_eq!(
        tables.namespaces[tables.meanings[*index].namespace],
        "prelude"
    );
    assert!(arguments.is_empty());
}

#[derive(Clone, Copy, Debug)]
enum SessionGuardVerdict {
    HostFault,
    SortedFault,
    Healthy,
}

fn assert_no_session_sorted_argument_entry(
    program: &fipe::mir::Program,
    test: usize,
) {
    let tables = program.tables.borrow();
    for block in &program.bodies[program.main].blocks {
        for statement in &block.statements {
            if let fipe::mir::Statement::Enter { entry, .. } = statement {
                assert!(session_guard_test_arguments(&tables.entries[*entry].predicate, test).is_none(),
                    "ordinary loaded signature must not insert a caller-side Sorted gate: {:?}", tables.entries[*entry]);
            }
        }
    }
}

fn assert_session_empty_items(
    machine: &Machine,
    arguments: &[Value],
) -> Vec<Value> {
    let [Value::Seq(values)] = arguments else {
        panic!("Host items receives actual checked array2")
    };
    assert_eq!(values.len(), 2);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    for (value, expected) in values.iter().zip([1, 2]) {
        let Value::Record(record) = value else {
            panic!("actual checked Box record")
        };
        assert_eq!(tables.meanings[record.meaning].label, "Box");
        assert_eq!(
            tables.namespaces[tables.meanings[record.meaning].namespace],
            "host"
        );
        let [Value::Seq(payload), Value::Int(rank)] = record.fields.as_slice()
        else {
            panic!("lawful Box payload/rank")
        };
        assert!(payload.is_empty());
        assert_eq!(*rank, expected);
    }
    values.as_ref().clone()
}

const OWNED_SESSION_MEANING_SETUP: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Integer -> Sorted<a> -> Integer = n xs => if is_sorted xs { host.after () } else { 0 }\nmake_guard: Ord a => [a; 2] -> (Integer -> Sorted<a> -> Integer) = sample => host.relay keep<a>\n";

struct OwnedSessionCopySaved {
    original: std::rc::Rc<fipe::value::Closure>,
    canonical: std::rc::Rc<fipe::value::Closure>,
    slot: usize,
    test: usize,
    definition: usize,
    meaning_position: usize,
}

fn owned_session_root(
    joined: &fipe::mir::Program,
    tables: &fipe::hir::Tables,
    function: &fipe::value::Closure,
) -> (usize, usize) {
    use fipe::hir;
    let body = &joined.bodies[function.body];
    let node = &tables.nodes[body.node];
    assert_eq!(tables.namespaces[node.namespace], "line 1");
    assert_eq!(
        OWNED_SESSION_MEANING_SETUP.get(node.span.start..node.span.end),
        Some("n xs => if is_sorted xs { host.after () } else { 0 }"),
        "actual body that consumes T, not generated wrapper"
    );
    assert_eq!(body.arity, 2);
    assert!(body.binding.is_none());
    assert!(joined.receiver_contexts[function.body].is_none());
    assert!(function.filled.is_empty());
    println!(
        "OWNED_SESSION_KEEP body={} hidden={:?} meanings={:?} guards={:?}",
        function.body, body.hidden, function.meanings, function.guards
    );
    assert!(
        !body.hidden.is_empty(),
        "T-dependent body must actually demand its binder"
    );
    assert_eq!(body.hidden.len(), function.meanings.len());
    let roots: Vec<_> = function.meanings.iter().enumerate().filter(|(_, ty)| matches!(ty,
        hir::Type::Meaning { index, .. } if tables.namespaces[tables.meanings[*index].namespace] == "host"
            && tables.meanings[*index].label == "Box")).collect();
    assert_eq!(
        roots.len(),
        1,
        "one actual source T root in Closure.meanings"
    );
    let (position, owned) = roots[0];
    let slot = assert_session_guard_box(owned, tables, None);
    (position, slot)
}

fn owned_session_test(
    joined: &fipe::mir::Program,
    tables: &fipe::hir::Tables,
) -> usize {
    let tests: Vec<_> = tables
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            (tables.namespaces[test.namespace] == "line 1"
                && OWNED_SESSION_MEANING_SETUP
                    .get(test.span.start..test.span.end)
                    == Some("is_sorted self"))
            .then_some(index)
        })
        .collect();
    assert_eq!(tests.len(), 1, "source-owned semantic Sorted Test");
    let test = tests[0];
    assert!(joined.tests[test].is_some(), "actual compiled Test body");
    test
}

fn assert_owned_session_creator(
    machine: &Machine,
    tables: &fipe::hir::Tables,
    function: &fipe::value::Closure,
    guard: &fipe::value::Guard,
    test: usize,
    position: usize,
    slot: usize,
) {
    use fipe::{hir, vm::Frame};
    let joined = machine.program().unwrap();
    let owned = &function.meanings[position];
    let keep_parameter = joined.bodies[function.body].hidden[position];
    let creator_definition = tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == "make_guard"
                && tables.namespaces[definition.namespace] == "line 1"
        })
        .unwrap();
    let creator =
        joined.definitions[creator_definition].expect("actual make_guard body");
    let frame = machine
        .frames()
        .iter()
        .find_map(|frame| match frame {
            Frame::Body(frame) if frame.body == creator => Some(frame),
            _ => None,
        })
        .expect("actual creating frame owns the relay request");
    assert_eq!(joined.bodies[creator].hidden.len(), frame.meanings.len());
    let templates =
        session_guard_test_arguments(&guard.predicate, test).unwrap();
    assert_eq!(templates.len(), 1);
    let hir::Type::Parameter(creator_parameter) = &templates[0] else {
        panic!("creator-owned Test template parameter")
    };
    let creator_position = joined.bodies[creator]
        .hidden
        .iter()
        .position(|id| id == creator_parameter)
        .expect("Test binder belongs to creator");
    let (_, captured) = guard
        .witnesses
        .iter()
        .find(|(id, _)| id == creator_parameter)
        .expect("real captured association");
    assert_eq!(captured.as_type(), owned);
    assert_eq!(&frame.meanings[creator_position], owned);
    assert_eq!(
        assert_session_guard_box(captured.as_type(), tables, None),
        slot
    );
    println!("OWNED_SESSION_ASSOCIATION keep_parameter={keep_parameter} creator_parameter={creator_parameter} slot={slot} owned={owned:?} captured={captured:?}");
}

fn assert_owned_session_alias(
    retained: &std::rc::Rc<fipe::value::Closure>,
    original: &std::rc::Rc<fipe::value::Closure>,
    original_meanings: &[fipe::hir::Type],
    witnesses: &std::rc::Rc<[(usize, std::rc::Rc<fipe::value::Meaning>)]>,
) {
    assert_eq!(
        original.guards.len(),
        1,
        "original Host argument remains unchanged"
    );
    assert_eq!(original.meanings, original_meanings);
    assert!(original.filled.is_empty());
    assert!(
        !std::rc::Rc::ptr_eq(retained, original),
        "actual store Function entry owns its private copy"
    );
    assert_eq!(retained.body, original.body);
    assert_eq!(retained.captures, original.captures);
    assert_eq!(retained.filled, original.filled);
    assert_eq!(retained.meanings, original_meanings);
    assert_eq!(
        retained.guards.len(),
        2,
        "one original guard plus actual store contract"
    );
    assert_eq!(retained.guards[0].entry, original.guards[0].entry);
    assert_eq!(retained.guards[0].spot, original.guards[0].spot);
    assert_eq!(retained.guards[0].predicate, original.guards[0].predicate);
    assert!(std::rc::Rc::ptr_eq(
        &retained.guards[0].witnesses,
        witnesses
    ));
}

fn assert_owned_session_store(
    tables: &fipe::hir::Tables,
    retained: &fipe::value::Closure,
    definition: usize,
    offset: usize,
    expected_raw_meaning: &fipe::hir::Type,
    slot: usize,
    test: usize,
) {
    use fipe::hir;
    let call = "make_guard boxes";
    let start = offset + SESSION_GUARD_STORE.find(call).unwrap();
    let store_entries: Vec<_> = tables
        .entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            (entry.namespace == tables.definitions[definition].namespace
                && entry.span.start == start
                && entry.span.end == start + call.len()
                && entry.path.is_empty()
                && matches!(&entry.predicate, hir::Predicate::Function { .. }))
            .then_some(index)
        })
        .collect();
    assert_eq!(
        store_entries.len(),
        1,
        "actual source-linked store Function entry"
    );
    let store_guard = &retained.guards[1];
    assert_eq!(store_guard.entry, store_entries[0]);
    assert_eq!(store_guard.spot, 1);
    assert!(
        store_guard.witnesses.is_empty(),
        "direct Session template needs no captured Parameter association"
    );
    let store_arguments =
        session_guard_test_arguments(&store_guard.predicate, test)
            .expect("same source semantic Sorted Test");
    assert_eq!(store_arguments.len(), 1);
    assert_eq!(&store_arguments[0], expected_raw_meaning);
    assert_eq!(
        assert_session_guard_box(&store_arguments[0], tables, None),
        slot
    );
}

fn owned_session_store_definition(
    tables: &fipe::hir::Tables,
    offset: usize,
) -> usize {
    tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == "f"
                && definition.span.start
                    == offset + SESSION_GUARD_STORE.find('f').unwrap()
        })
        .expect("actual stored global f")
}

fn owned_session_creation_guard(
    function: &fipe::value::Closure,
    test: usize,
) -> &fipe::value::Guard {
    let guards: Vec<_> = function
        .guards
        .iter()
        .filter(|guard| {
            session_guard_test_arguments(&guard.predicate, test).is_some()
        })
        .collect();
    assert_eq!(guards.len(), 1);
    let guard = guards[0];
    assert_eq!(guard.spot, 1);
    assert!(!guard.witnesses.is_empty());
    guard
}

fn assert_owned_session_relay(tables: &fipe::hir::Tables, declaration: usize) {
    let declared = &tables.declarations[declaration];
    assert_eq!(tables.namespaces[declared.namespace], "host");
    assert_eq!(declared.label, "relay");
}

fn create_owned_session_meaning(
    session: &mut Session,
    machine: &mut Machine,
) -> OwnedSessionCopySaved {
    let setup = session_guard_line(
        session,
        OWNED_SESSION_MEANING_SETUP,
        "owned meaning setup admission",
    );
    assert!(matches!(
        machine.run(&check::program(setup.unit.as_ref().unwrap())),
        Outcome::Done(Ok(_))
    ));
    let weak = session_guard_line(
        session,
        SESSION_GUARD_WEAK,
        "owned meaning weak Box admission",
    );
    assert!(!weak.typed.as_ref().unwrap().session_variables.is_empty());
    assert!(matches!(
        machine.run(&check::program(weak.unit.as_ref().unwrap())),
        Outcome::Done(Ok(_))
    ));
    let stored = session_guard_line(
        session,
        SESSION_GUARD_STORE,
        "owned meaning guard creation admission",
    );
    let program = check::program(stored.unit.as_ref().unwrap());
    let outcome = machine.run(&program);
    println!("OWNED_SESSION_CREATION outcome={outcome:?}");
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        environment,
    }) = outcome
    else {
        panic!("actual creator must publish its Function to relay")
    };
    assert!(environment.is_empty());
    let [Value::Function(function)] = arguments.as_slice() else {
        panic!("actual saved Function argument")
    };
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    assert_owned_session_relay(&tables, declaration);
    let (position, slot) = owned_session_root(joined, &tables, function);
    let test = owned_session_test(joined, &tables);
    let guard = owned_session_creation_guard(function, test);
    assert_owned_session_creator(
        machine, &tables, function, guard, test, position, slot,
    );
    // Declaration contexts are correlated through actual meanings, without
    // assuming their numeric IDs must be equal or different.
    let original = function.clone();
    let witnesses = guard.witnesses.clone();
    let original_meanings = function.meanings.clone();
    drop(tables);
    let done = machine.reply(&program, Reply::Value(Ok(arguments[0].clone())));
    assert!(
        matches!(done, Outcome::Done(Ok(_))),
        "exact Function reply retains producer: {done:?}"
    );
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    let definition = owned_session_store_definition(&tables, stored.offset);
    let (_, Value::Function(retained)) = machine
        .globals()
        .find(|(index, _)| *index == definition)
        .expect("retained source global")
    else {
        panic!("stored value remains Function")
    };
    assert_owned_session_alias(
        retained,
        &original,
        &original_meanings,
        &witnesses,
    );
    assert_owned_session_store(
        &tables,
        retained,
        definition,
        stored.offset,
        &original_meanings[position],
        slot,
        test,
    );
    let guard = retained
        .guards
        .iter()
        .find(|guard| {
            session_guard_test_arguments(&guard.predicate, test).is_some()
        })
        .unwrap();
    assert!(std::rc::Rc::ptr_eq(&guard.witnesses, &witnesses));
    assert!(tables.session_meanings[slot].is_none());
    OwnedSessionCopySaved {
        original,
        canonical: retained.clone(),
        slot,
        test,
        definition,
        meaning_position: position,
    }
}

#[path = "session/aliases.rs"]
mod aliases;
#[path = "session/bases.rs"]
mod bases;
#[path = "session/callable_copy.rs"]
mod callable_copy;
#[path = "session/claims.rs"]
mod claims;
#[path = "session/defaults.rs"]
mod defaults;
#[path = "session/documentation.rs"]
mod documentation;
#[path = "session/empty_guards.rs"]
mod empty_guards;
#[path = "session/guards.rs"]
mod guards;
#[path = "session/imports.rs"]
mod imports;
#[path = "session/lines.rs"]
mod lines;
#[path = "session/metadata.rs"]
mod metadata;
#[path = "session/partials.rs"]
mod partials;
#[path = "session/receivers.rs"]
mod receivers;
#[path = "session/recovery.rs"]
mod recovery;
#[path = "session/resources.rs"]
mod resources;
#[path = "session/typing.rs"]
mod typing;
#[path = "session/withdrawal.rs"]
mod withdrawal;

/// A later line may take a type's name again, over the earlier one.
#[test]
fn a_name_taken_again_is_no_cyclic_base() {
    let mut session = Session::new(host());
    for line in [
        "type A: Integer where 0 < self",
        "type B: A where self < 50",
        "type A: B where self < 10",
        "type B: A where 1 < self",
        "type A: B where self < 9",
        "x: A = 5",
        "x",
    ] {
        ok(&mut session, line);
    }
}
