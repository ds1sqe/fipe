use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, Entry, Executable, Invocation,
        Limits as InterfaceLimits, ProducerLimits, Profile, ProfileLimits,
        RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    lex::lex,
    library::{self, io, Error, Limits, Source},
    parse::parse,
    value::{
        resource::{ResourceStep, ResourceType},
        Value,
    },
    vm::Machine,
};
use std::rc::Rc;

const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.io",
        dependencies: &["std.io"],
    },
    io::IO,
];
const LIMITS: Limits = Limits {
    modules: 2,
    source_bytes: 16_384,
};

fn declarations() -> Declarations {
    let mut declarations = Declarations::new();
    for &(name, text) in io::DECLARATIONS {
        declarations.module(name, text).unwrap();
    }
    declarations
}

fn files(declarations: &Declarations) -> Vec<(String, fipe::ast::Module)> {
    library::prepare(SOURCES, &["std"], declarations, LIMITS).unwrap()
}

fn executable(text: &str) -> Result<Executable, fipe::admit::PrepareError> {
    Executable::check_source(
        text,
        declarations(),
        SOURCES
            .iter()
            .map(|s| (s.name.into(), s.text.into()))
            .collect(),
        check::Options::default(),
        InterfaceLimits::default(),
        ProducerLimits::default(),
    )
}

#[test]
fn declarations_check_in_order_and_the_facade_is_formatted() {
    assert_eq!(
        io::DECLARATIONS
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>(),
        ["io_types", "io_effects"]
    );
    let checked_declarations = CheckedDeclarations::check(
        &declarations(),
        &[],
        InterfaceLimits::default(),
    )
    .unwrap();
    let mut members: Vec<_> = checked_declarations
        .members()
        .iter()
        .filter(|m| m.member.provider)
        .map(|m| m.member.name.as_str())
        .collect();
    members.sort_unstable();
    assert_eq!(
        members,
        [
            "budget",
            "flush",
            "read",
            "read_exact",
            "stderr",
            "stdin",
            "stdout",
            "write",
            "write_all"
        ]
    );
    assert_eq!(io::IO.name, "std.io");
    assert!(io::IO.dependencies.is_empty());
    assert_eq!(fipe::format::format(io::IO.text).unwrap(), io::IO.text);
}

#[test]
fn facade_loads_and_needs_both_namespaces() {
    let mut missing = Declarations::new();
    assert_eq!(
        library::prepare(SOURCES, &["std"], &missing, LIMITS).unwrap_err(),
        Error::Missing("io_types".into())
    );
    missing
        .module(io::DECLARATIONS[0].0, io::DECLARATIONS[0].1)
        .unwrap();
    assert_eq!(
        library::prepare(SOURCES, &["std"], &missing, LIMITS).unwrap_err(),
        Error::Missing("io_effects".into())
    );
    let declarations = declarations();
    let files = files(&declarations);
    assert_eq!(
        files
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["std.io", "std"]
    );
    // Every re-export resolves, and plain data runs without a handler.
    let text = "use std.io
e = io.Error { kind: io.Limit io.Requests, progress: (False | io.WritePrefix 2), message: \"m\" }
others = [io.Unavailable, io.Denied, io.Closed, io.Busy, io.InvalidRange, io.WouldBlock, io.NoProgress, io.Interrupted, io.UnexpectedEof, io.Native, io.Cancelled, io.TimedOut, io.Protocol]
dimensions = [io.Tasks, io.PhysicalJobs, io.Backings, io.BackingBytes, io.Views, io.CopyBytes, io.InputBytes, io.OutputBytes, io.HandoffBytes, io.DeliveryBytes, io.CopiedBytes, io.InFlightBytes, io.NativeWrittenBytes]
reads: Vec<io.Read> = [io.Data [1], io.Eof]
prefixes: Vec<io.Progress> = [io.ReadPrefix [1] -uncertain, io.None]
effects = (io.read, io.write, io.flush, io.write_all, io.read_exact, io.stdin, io.stdout, io.stderr, io.budget)
[e.kind == (io.Limit io.Requests), e.kind != (io.Limit io.Tasks), e.message == \"m\"]";
    let module = parse(lex(text)).unwrap();
    let unit =
        check::check(&module, &declarations, &files, check::Options::default())
            .unwrap_or_else(|errors| panic!("{errors:?}"));
    let Outcome::Done(Ok(Value::Seq(results))) =
        Machine::new(Some(10_000_000)).run(&check::program(&unit))
    else {
        panic!("pure io data did not finish");
    };
    assert_eq!(results.len(), 3);
    for result in results.iter() {
        assert!(
            matches!(result, Value::Record(v) if v.constructor == 0 && v.fields.is_empty()),
            "{result:?}"
        );
    }
}

#[test]
fn ok_resource_paths_resolve_to_the_original_types() {
    let declarations = declarations();
    for (member, resource) in [
        ("stdin", "Reader"),
        ("stdout", "Writer"),
        ("stderr", "Writer"),
        ("budget", "Budget"),
    ] {
        let checked_declarations = CheckedDeclarations::check(
            &declarations,
            &[],
            InterfaceLimits::default(),
        )
        .unwrap();
        let selector = checked_declarations
            .members()
            .iter()
            .position(|m| m.member.name == member)
            .unwrap();
        let entry = Entry::new(
            checked_declarations.declaration(selector).unwrap(),
            Transport::Value,
            move |seen: &mut Vec<bool>, mut call: Invocation<'_>| {
                let pending = call
                    .pending_resource_type_at(&[ResourceStep::Field {
                        constructor: 0,
                        field: 0,
                    }])
                    .unwrap();
                for name in ["Reader", "Writer", "Budget"] {
                    let registered = ResourceType::registered(
                        call.tables(),
                        "io_types",
                        name,
                    );
                    seen.push(
                        registered.is_ok_and(|r| r == pending)
                            == (name == resource),
                    );
                }
                Reply::Value(Err("test handler reached".into()))
            },
        );
        let profile = Rc::new(
            Profile::new(
                checked_declarations,
                vec![entry],
                ProfileLimits::default(),
            )
            .unwrap(),
        );
        let code = executable(&format!("use std.io\nio.{member} ()")).unwrap();
        let mut machine = CheckedMachine::new(profile, Some(10_000_000));
        assert!(matches!(
            machine.run(&code, RunLimits::default()).unwrap(),
            Outcome::Request(Request::Call { .. })
        ));
        let mut seen = vec![];
        machine.dispatch(&mut seen, RunLimits::default()).unwrap();
        assert_eq!(seen, [true; 3], "{member}");
    }
}

#[test]
fn foreign_same_label_types_are_refused() {
    for text in [
        "use std.io\ntype Reader { fd: Integer }\nf: io.Budget -> Result<io.Read, io.Error> = b => io.read (Reader { fd: 0 }) 1 b\nf",
        "use std.io\ntype Writer { fd: Integer }\nf: io.Budget -> Result<(), io.Error> = b => io.flush (Writer { fd: 1 }) b\nf",
        "use std.io\ntype Budget { left: Integer }\nf: io.Writer -> Result<(), io.Error> = w => io.flush w (Budget { left: 0 })\nf",
        "use std.io\ntype Kind { Closed }\nf: io.Progress -> io.Error = p => io.Error { kind: Closed, progress: p, message: \"\" }\nf",
        "use std.io\ntype Error { kind: io.Kind, progress: io.Progress, message: String }\nf: Error -> io.Error = e => e\nf",
    ] {
        let declarations = declarations();
        let module = parse(lex(text)).unwrap();
        let Err(errors) = check::check(
            &module,
            &declarations,
            &files(&declarations),
            check::Options::default(),
        ) else {
            panic!("nominal substitute must be refused: {text}");
        };
        assert!(
            errors.iter().any(|e| matches!(e, check::Error::Type(_))),
            "{text}: {errors:?}"
        );
        assert!(executable(text).is_err(), "{text}");
    }
}
