//! Caller-phase Core APIs through public paths: the one-shot script
//! producer (`check_at` semantics), and the call-site tables and namespace
//! a handler reads from its `Invocation`.

use fipe_admit::admit::{
    self, CheckedMachine, CheckedSession, Entry, Executable, Invocation,
    Limits, PrepareError, ProducerLimits, Profile, ProfileLimits, RunLimits,
    Transport,
};
use fipe_check::check;
use fipe_embed::embed::{Outcome, Reply};
use fipe_host_contract::CheckedDeclarations;
use fipe_lex::lex::lex;
use fipe_parse::parse::parse;
use fipe_semantic::decl::Declarations;
use fipe_value::value::Value;
use fipe_vm::vm;
use std::rc::Rc;

/// The std host's declarations, as `fipe_host::declarations` loads them.
fn std_declarations() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .commands(include_str!("../decl/commands.fipe"))
        .unwrap();
    for (name, text) in [
        ("fs", include_str!("../decl/fs.fipe")),
        ("sys", include_str!("../decl/sys.fipe")),
        ("cli", include_str!("../decl/cli.fipe")),
        ("text", include_str!("../decl/text.fipe")),
    ] {
        declarations.module(name, text).unwrap();
    }
    declarations
}

fn script(
    source: &str,
    home: &str,
    files: &[(&str, &str)],
    declarations: &Declarations,
) -> admit::CheckedReport {
    Executable::check_script(
        source,
        home,
        files
            .iter()
            .map(|(stem, text)| ((*stem).into(), (*text).into()))
            .collect(),
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

/// The legacy `check_at` over the same parsed graph.
fn legacy(
    source: &str,
    home: &str,
    files: &[(&str, &str)],
    declarations: &Declarations,
) -> Result<(), Vec<check::Error>> {
    let files: Vec<_> = files
        .iter()
        .map(|(stem, text)| ((*stem).into(), parse(lex(text)).unwrap()))
        .collect();
    check::check_at(
        &parse(lex(source)).unwrap(),
        declarations,
        &files,
        check::Options::default(),
        Some(home),
    )
    .map(drop)
}

#[test]
fn script_producer_matches_check_at_where_a_session_line_refuses_docs() {
    let geometry =
        include_str!("../../../../Documentation/examples/geometry.fipe");
    let types =
        include_str!("../../../../Documentation/examples/03-types.fipe");
    let modules =
        include_str!("../../../../Documentation/examples/05-modules.fipe");
    for (home, source, files) in [
        ("geometry", geometry, &[][..]),
        ("03-types", types, &[][..]),
        ("05-modules", modules, &[("geometry", geometry)][..]),
    ] {
        assert_eq!(legacy(source, home, files, &std_declarations()), Ok(()));
        let report = script(source, home, files, &std_declarations());
        assert!(
            report.diagnostics().is_empty(),
            "{home}: {:?}",
            report.diagnostics()
        );
        assert!(report.executable().is_some(), "{home}");
        assert!(report.accepted().is_none(), "a script is not a session");
        assert_eq!(report.source(), source);
    }
    // The same entry as one session line: whole-file docs do not attach.
    for source in [geometry, types] {
        let line = Executable::check_source(
            source,
            std_declarations(),
            Vec::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        );
        assert!(matches!(line, Err(PrepareError::InvalidSource { .. })));
    }
}

#[test]
fn script_producer_returns_every_diagnostic_check_at_does() {
    let source = "a = missing_one\nb = missing_two\nuse self.absent\na";
    let Err(expected) = legacy(source, "app", &[], &Declarations::new()) else {
        panic!("the script does not check")
    };
    assert!(expected.len() > 1, "{expected:?}");
    let report = script(source, "app", &[], &Declarations::new());
    assert_eq!(report.diagnostics(), &expected[..]);
    assert!(report.executable().is_none());
    // Syntax errors of the entry and of a file are all reported.
    let report =
        script("a = (", "app", &[("app.b", "b = )")], &Declarations::new());
    assert!(
        report.diagnostics().len() >= 2
            && report
                .diagnostics()
                .iter()
                .any(|error| matches!(error, check::Error::File { stem, .. } if stem == "app.b")),
        "{:?}",
        report.diagnostics()
    );
    assert!(report.executable().is_none());
}

fn io() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .module("io", "pub read: () -> Integer")
        .unwrap();
    declarations
}

/// Every call's namespace label and the Prelude `Integer` meaning's
/// presence, read from the call's own tables.
#[derive(Default)]
struct Sites {
    namespaces: Vec<String>,
    reads: i64,
}

fn sites() -> Rc<Profile<'static, Sites, Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&io(), &[], Limits::default()).unwrap();
    let selector = checked_declarations
        .members()
        .iter()
        .position(|source| source.member.name == "read")
        .unwrap();
    let entry = Entry::new(
        checked_declarations.declaration(selector).unwrap(),
        Transport::Scalar,
        |host: &mut Sites, call: Invocation<'_>| {
            let tables = call.tables();
            host.namespaces
                .push(tables.namespaces[call.namespace()].clone());
            assert_eq!(tables.declarations[call.declaration()].label, "read");
            assert!(tables
                .meanings
                .iter()
                .any(|meaning| meaning.label == "Integer"));
            host.reads += 1;
            Reply::Value(Ok(Value::Int(host.reads)))
        },
    );
    Rc::new(
        Profile::new(
            checked_declarations,
            vec![entry],
            ProfileLimits::default(),
        )
        .unwrap(),
    )
}

fn drive(
    machine: &mut CheckedMachine<'static, Sites, Reply>,
    host: &mut Sites,
    mut outcome: Outcome<Result<Value, vm::Fault>>,
) -> Outcome<Result<Value, vm::Fault>> {
    let limits = RunLimits::default();
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(host, limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    outcome
}

#[test]
fn invocation_names_its_call_site_namespace_and_borrows_the_tables() {
    let entry = "use io\nuse self.util\n(io.read ()) + (util.again 0)";
    let util = "use io\npub again: Integer -> Integer = n => (io.read ()) + n";
    let report = script(entry, "app", &[("app.util", util)], &io());
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.into_executable().unwrap();
    let mut machine = CheckedMachine::new(sites(), None);
    let mut host = Sites::default();
    let outcome = machine.run(&code, RunLimits::default()).unwrap();
    let done = drive(&mut machine, &mut host, outcome);
    assert_eq!(done, Outcome::Done(Ok(Value::Int(3))));
    let mut namespaces = host.namespaces.clone();
    namespaces.sort();
    assert_eq!(namespaces, ["app.util", "main"], "script namespaces");

    // A session line names its own namespace instead.
    let mut session = CheckedSession::new(
        io(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(line) = session.line("use io\nio.read ()") else {
        panic!("no files")
    };
    let code = line.unwrap().into_executable().unwrap();
    let mut machine = CheckedMachine::new(sites(), None);
    let mut host = Sites::default();
    let outcome = machine.run(&code, RunLimits::default()).unwrap();
    let done = drive(&mut machine, &mut host, outcome);
    assert_eq!(done, Outcome::Done(Ok(Value::Int(1))));
    assert_eq!(host.namespaces, ["line 1"]);
}
