//! Transfer through authenticated public owners, with local profiles per thread.
use fipe_admit::admit::{
    CheckedMachine, CheckedSession, Entry, Executable, ImportFailure,
    Invocation, Limits, ProducerLimits, Profile, ProfileLimits, RunBound,
    RunError, RunLimits, TransferBound, TransferError, TransferLimits,
    TransferPacket, Transport,
};
use fipe_check::check;
use fipe_embed::embed::{Outcome, Reply};
use fipe_host_contract::CheckedDeclarations;
use fipe_semantic::decl::Declarations;
use fipe_value::value::{self, Value};
use fipe_vm::vm;
use std::{cell::Cell, rc::Rc};

fn profile() -> Rc<Profile<'static, (), ()>> {
    let checked_declarations = CheckedDeclarations::check(
        &Declarations::new(),
        &[],
        Limits::default(),
    )
    .unwrap();
    Rc::new(
        Profile::new(
            checked_declarations,
            Vec::new(),
            ProfileLimits::default(),
        )
        .unwrap(),
    )
}

fn session() -> CheckedSession {
    CheckedSession::new(
        Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

fn code(session: &mut CheckedSession, source: &str) -> Executable {
    let Outcome::Done(report) = session.line(source) else {
        panic!("no files")
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{source}: {:?}",
        report.diagnostics()
    );
    report.into_executable().expect("checked source")
}

fn unwrap_import<T>(result: Result<T, ImportFailure>) -> T {
    result.unwrap_or_else(|error| {
        panic!("import refused: {:?}", error.into_parts().1)
    })
}

fn tracing_profile() -> Rc<Profile<'static, Vec<i64>, Reply>> {
    let checked_declarations = CheckedDeclarations::check(
        &header("pub echo: Integer -> Integer"),
        &[],
        Limits::default(),
    )
    .unwrap();
    let selector = checked_declarations
        .members()
        .iter()
        .position(|member| member.member.name == "echo")
        .unwrap();
    let entry = Entry::new(
        checked_declarations.declaration(selector).unwrap(),
        Transport::Value,
        |host: &mut Vec<i64>, call: Invocation<'_>| {
            let [Value::Int(value)] = call.arguments() else {
                panic!("checked integer")
            };
            host.push(*value);
            Reply::Value(Ok(Value::Int(*value)))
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

fn finish_trace(
    machine: &mut CheckedMachine<'_, Vec<i64>, Reply>,
    host: &mut Vec<i64>,
    mut outcome: Outcome<Result<Value, vm::Fault>>,
) -> Value {
    loop {
        match outcome {
            Outcome::Done(value) => return value.unwrap(),
            Outcome::Request(_) => {
                let (call, reply) = machine
                    .dispatch(host, RunLimits::default())
                    .unwrap()
                    .into_parts();
                outcome =
                    machine.reply(&call, reply, RunLimits::default()).unwrap();
            }
        }
    }
}

#[test]
fn retained_callable_runs_on_another_thread_without_replaying_main() {
    let (packet, expected_fuel) = std::thread::spawn(|| {
        let mut source = CheckedSession::new(header("pub echo: Integer -> Integer"), check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let code = code(&mut source, "use io\nio.echo 999\nf: Integer -> Integer = n => io.echo (n + 1)\nf");
        let mut machine = CheckedMachine::new(tracing_profile(), None);
        let mut calls = Vec::new();
        let outcome = machine.run(&code, RunLimits::default()).unwrap();
        assert!(matches!(finish_trace(&mut machine, &mut calls, outcome), Value::Function(_)));
        assert_eq!(calls, [999]);
        let root = machine.retain_result().unwrap();
        calls.clear();
        let outcome = machine.run_root(&root, Some(Value::Int(7)), RunLimits::default()).unwrap();
        assert_eq!(finish_trace(&mut machine, &mut calls, outcome), Value::Int(8));
        assert_eq!(calls, [8]);
        let fuel = machine.charged();
        let packet = machine.export(&root, TransferLimits { allocations: 256 * 1024 * 1024, ..TransferLimits::default() }).unwrap();
        (packet, fuel)
    }).join().unwrap();
    std::thread::spawn(move || {
        let (mut machine, root) = unwrap_import(CheckedMachine::import(
            packet,
            tracing_profile(),
            None,
            TransferLimits {
                allocations: 256 * 1024 * 1024,
                ..TransferLimits::default()
            },
        ));
        let mut calls = Vec::new();
        let outcome = machine
            .run_root(&root, Some(Value::Int(7)), RunLimits::default())
            .unwrap();
        assert_eq!(
            finish_trace(&mut machine, &mut calls, outcome),
            Value::Int(8)
        );
        assert_eq!(calls, [8], "source main's 999 call never runs here");
        assert_eq!(machine.charged(), expected_fuel);
        let outcome = machine
            .run_root(&root, Some(Value::Int(9)), RunLimits::default())
            .unwrap();
        assert_eq!(
            finish_trace(&mut machine, &mut calls, outcome),
            Value::Int(10)
        );
        assert_eq!(calls, [8, 10]);
    })
    .join()
    .unwrap();
}

#[test]
fn captured_text_closure_returns_worker_result_on_destination_thread() {
    let packet = std::thread::spawn(|| {
        let mut source = session();
        let code = code(&mut source, "make: String -> (String -> String) = greeting => (suffix => greeting | concat suffix)\nmake \"hello\"");
        let mut machine = CheckedMachine::new(profile(), None);
        let result = machine.run(&code, RunLimits::default()).unwrap();
        assert!(matches!(result, Outcome::Done(Ok(Value::Function(_)))));
        let root = machine.retain_result().unwrap();
        machine.export(&root, TransferLimits::default()).unwrap()
    }).join().unwrap();
    std::thread::spawn(move || {
        let (mut machine, root) = unwrap_import(CheckedMachine::import(packet, profile(), None, TransferLimits::default()));
        assert!(matches!(machine.run_root(&root, Some(Value::text(" worker")), RunLimits::default()).unwrap(), Outcome::Done(Ok(Value::Text(text))) if &*text == "hello worker"));
    }).join().unwrap();
}

#[test]
fn root_refusals_precede_effects_and_reprofile_checks_the_active_entry() {
    let mut source = CheckedSession::new(
        header("pub echo: Integer -> Integer"),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let code = code(
        &mut source,
        "use io\nf: Integer -> Integer = n => io.echo n\nf",
    );
    let mut machine = CheckedMachine::new(tracing_profile(), None);
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let missing = || {
        Rc::new(
            Profile::<Vec<i64>, Reply>::new(
                CheckedDeclarations::check(
                    &header("pub echo: Integer -> Integer"),
                    &[],
                    Limits::default(),
                )
                .unwrap(),
                Vec::new(),
                ProfileLimits::default(),
            )
            .unwrap(),
        )
    };
    machine
        .replace_profile(missing(), RunLimits::default())
        .unwrap();
    let fuel = machine.charged();
    assert!(matches!(
        machine.begin_root(&root, None, RunLimits::default()),
        Err(RunError::InputArity { spots: 1 })
    ));
    assert!(matches!(
        machine.begin_root(
            &root,
            Some(Value::text("wrong")),
            RunLimits::default()
        ),
        Err(RunError::InputMismatch { .. })
    ));
    assert!(matches!(
        machine.begin_root(&root, Some(Value::Int(7)), RunLimits::default()),
        Err(RunError::MissingMember { .. })
    ));
    assert_eq!(machine.charged(), fuel);
    let mut calls = Vec::new();
    assert!(calls.is_empty());
    machine
        .replace_profile(tracing_profile(), RunLimits::default())
        .unwrap();
    machine
        .begin_root(&root, Some(Value::Int(7)), RunLimits::default())
        .unwrap();
    let fuel = machine.charged();
    assert!(matches!(
        machine.replace_profile(missing(), RunLimits::default()),
        Err(RunError::MissingMember { .. })
    ));
    assert_eq!(machine.charged(), fuel);
    loop {
        match machine.next_stop(RunLimits::default()).unwrap() {
            vm::Stop::Request(_) => break,
            vm::Stop::Done(result) => {
                panic!("expected request: {result:?}")
            }
            _ => (),
        }
    }
    assert!(calls.is_empty());
    let (call, reply) = machine
        .dispatch(&mut calls, RunLimits::default())
        .unwrap()
        .into_parts();
    let outcome = machine.reply(&call, reply, RunLimits::default()).unwrap();
    assert_eq!(
        finish_trace(&mut machine, &mut calls, outcome),
        Value::Int(7)
    );
    assert_eq!(calls, [7]);
    assert!(matches!(
        machine.next_stop(RunLimits::default()),
        Err(RunError::InvalidCall)
    ));
}

#[test]
fn root_generic_input_and_runtime_faults_use_the_existing_driver() {
    let mut source = session();
    let code = code(&mut source, "identity = n => n\nidentity");
    let mut machine = CheckedMachine::new(profile(), None);
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    assert!(matches!(
        machine
            .run_root(&root, Some(Value::Int(42)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(Value::Int(42)))
    ));
    machine.set_budget(Some(0));
    assert!(matches!(
        machine
            .run_root(&root, Some(Value::Int(42)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Err(_))
    ));
    machine.set_budget(None);
    machine
        .begin_root(&root, Some(Value::Int(7)), RunLimits::default())
        .unwrap();
    assert!(machine.abandon());
    assert!(!machine.abandon());
    assert!(matches!(
        machine
            .run_root(&root, Some(Value::Int(9)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(Value::Int(9)))
    ));
}

#[test]
fn recursive_nominal_results_and_global_value_cycles_execute_after_import() {
    for text in [
        "type Tree { Leaf(value: Integer), Branch(children: Vec<Tree>) }\ngrow: Integer -> Tree = n => if n == 0 { Leaf 7 } else { Branch [grow (n - 1)] }\ngrow",
        "type Link { pub run: Integer -> Integer }\nimpl Link { pub chain: Self = Link (n => if n == 0 { 1 } else { (Self.chain).run (n - 1) }) }\n(Link.chain).run",
    ] {
        let mut source = session();
        let mut machine = CheckedMachine::new(profile(), None);
        if text.contains("Link") {
            let prefix = text.rsplit_once('\n').unwrap().0;
            let Outcome::Done(Ok(initial)) = source.line(&format!("{prefix}\nLink.chain")) else { panic!("global initialization") };
            assert!(initial.diagnostics().is_empty(), "{:?}", initial.diagnostics());
            assert!(matches!(machine.run(initial.executable().unwrap(), RunLimits::default()).unwrap(), Outcome::Done(Ok(Value::Record(_)))));
        }
        let entry = if text.contains("Link") { "(Link.chain).run" } else { text };
        let Outcome::Done(Ok(report)) = source.line(entry) else { panic!("checked recursive source") };
        assert!(report.diagnostics().is_empty(), "{:?}", report.diagnostics());
        let _ = machine.run(report.executable().unwrap(), RunLimits::default()).unwrap();
        let root = machine.retain_result().unwrap();
        let limits = TransferLimits { allocations: 256 * 1024 * 1024, ..TransferLimits::default() };
        let packet = machine.export(&root, limits).unwrap();
        let (mut destination, root) = unwrap_import(CheckedMachine::import(packet, profile(), None, limits));
        let outcome = destination.run_root(&root, Some(Value::Int(2)), RunLimits::default());
        let Outcome::Done(Ok(value)) = outcome.unwrap() else { panic!("recursive result") };
        if text.contains("Tree") {
            let Value::Record(branch) = value else { panic!("nominal branch") };
            assert_eq!(branch.constructor, 1);
            let Value::Seq(children) = &branch.fields[0] else { panic!("children") };
            assert!(matches!(&children[0], Value::Record(child) if child.constructor == 1));
        } else {
            assert_eq!(value, Value::Int(1));
        }
    }
}

#[test]
fn data_packet_moves_between_two_real_owner_threads() {
    fn assert_send<T: Send>() {}
    assert_send::<TransferPacket>();
    let packet = std::thread::spawn(|| {
        let mut source = session();
        let code = code(
            &mut source,
            "s = \"hello λ\\0\"\n(s, [s, s], 18446744073709551616)",
        );
        let mut machine = CheckedMachine::new(profile(), None);
        assert!(matches!(
            machine.run(&code, RunLimits::default()).unwrap(),
            Outcome::Done(Ok(Value::Tuple(_)))
        ));
        let root = machine.retain_result().unwrap();
        machine.export(&root, TransferLimits::default()).unwrap()
    })
    .join()
    .unwrap();
    let original = packet.charges();
    std::thread::spawn(move || {
        let (mut machine, root) = unwrap_import(CheckedMachine::import(
            packet,
            profile(),
            None,
            TransferLimits::default(),
        ));
        assert!(matches!(
            machine.run_root(&root, None, RunLimits::default()).unwrap(),
            Outcome::Done(Ok(Value::Tuple(_)))
        ));
        let returned =
            machine.export(&root, TransferLimits::default()).unwrap();
        assert_eq!(returned.charges().bytes, original.bytes);
        assert_eq!(returned.charges().payload, original.payload);
    })
    .join()
    .unwrap();
}

#[test]
fn failed_import_returns_the_original_packet_for_retry() {
    let mut source = session();
    let code = code(&mut source, "[\"kept\", \"λ\"]");
    let mut machine = CheckedMachine::new(profile(), None);
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let packet = machine.export(&root, TransferLimits::default()).unwrap();
    let charges = packet.charges();
    let failure = CheckedMachine::import(
        packet,
        profile(),
        None,
        TransferLimits {
            bytes: 0,
            ..TransferLimits::default()
        },
    );
    let Err(failure) = failure else {
        panic!("zero bytes refused")
    };
    let (packet, error) = failure.into_parts();
    assert!(matches!(error, TransferError::LimitExceeded { .. }));
    assert_eq!(packet.charges(), charges);
    let (destination, root) = unwrap_import(CheckedMachine::import(
        packet,
        profile(),
        None,
        TransferLimits::default(),
    ));
    assert_eq!(
        destination
            .export(&root, TransferLimits::default())
            .unwrap()
            .charges()
            .bytes,
        charges.bytes
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the same inclusive/one-less/zero matrix covers data and checked callables"
)]
fn export_quotas_accept_exact_and_refuse_one_less_without_effects() {
    for text in [
        "s = \"λ\\0\"\n(s, [s, s], 18446744073709551616)",
        "use io\nf: Integer -> Integer = n => io.echo (n + 1)\nf",
    ] {
        let generous = TransferLimits {
            allocations: 256 * 1024 * 1024,
            ..TransferLimits::default()
        };
        let signature = "pub echo: Integer -> Integer";
        let calls = Rc::new(Cell::new(0));
        let mut source = CheckedSession::new(
            header(signature),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let code = code(&mut source, text);
        let mut machine = CheckedMachine::new(
            counting_profile(signature, true, Rc::clone(&calls)),
            None,
        );
        let _ = machine.run(&code, RunLimits::default()).unwrap();
        let root = machine.retain_result().unwrap();
        let charges = machine.export(&root, generous).unwrap().charges();
        for bound in [
            TransferBound::Bytes,
            TransferBound::Payload,
            TransferBound::Allocations,
            TransferBound::Depth,
            TransferBound::Roots,
        ] {
            let mut limits = generous;
            let maximum = match bound {
                TransferBound::Bytes => &mut limits.bytes,
                TransferBound::Payload => &mut limits.payload,
                TransferBound::Allocations => &mut limits.allocations,
                TransferBound::Depth => &mut limits.depth,
                TransferBound::Roots => &mut limits.roots,
            };
            *maximum = match bound {
                TransferBound::Bytes => charges.bytes,
                TransferBound::Payload => charges.payload,
                TransferBound::Allocations => charges.allocations,
                TransferBound::Depth => charges.depth,
                TransferBound::Roots => charges.roots,
            };
            assert!(*maximum > 0);
            let exact = limits;
            assert!(machine.export(&root, exact).is_ok(), "exact {bound:?}");
            match bound {
                TransferBound::Bytes => limits.bytes -= 1,
                TransferBound::Payload => limits.payload -= 1,
                TransferBound::Allocations => limits.allocations -= 1,
                TransferBound::Depth => limits.depth -= 1,
                TransferBound::Roots => limits.roots -= 1,
            }
            assert!(
                matches!(machine.export(&root, limits), Err(TransferError::LimitExceeded { bound: refused, .. }) if refused == bound),
                "one less {bound:?}"
            );
            match bound {
                TransferBound::Bytes => limits.bytes = 0,
                TransferBound::Payload => limits.payload = 0,
                TransferBound::Allocations => limits.allocations = 0,
                TransferBound::Depth => limits.depth = 0,
                TransferBound::Roots => limits.roots = 0,
            }
            assert!(
                matches!(machine.export(&root, limits), Err(TransferError::LimitExceeded { bound: refused, .. }) if refused == bound),
                "zero {bound:?}"
            );
            assert_eq!(calls.get(), 0);
        }
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let mut limits = generous;
            match bound {
                RunBound::Nodes => limits.run.nodes = charges.run.nodes,
                RunBound::Edges => limits.run.edges = charges.run.edges,
                RunBound::Work => limits.run.work = charges.run.work,
                RunBound::Members => unreachable!(),
            }
            assert!(machine.export(&root, limits).is_ok(), "exact {bound:?}");
            match bound {
                RunBound::Nodes => limits.run.nodes -= 1,
                RunBound::Edges => limits.run.edges -= 1,
                RunBound::Work => limits.run.work -= 1,
                RunBound::Members => unreachable!(),
            }
            assert!(
                matches!(machine.export(&root, limits), Err(TransferError::Run(RunError::LimitExceeded { bound: refused, .. })) if refused == bound),
                "one less {bound:?}"
            );
            match bound {
                RunBound::Nodes => limits.run.nodes = 0,
                RunBound::Edges => limits.run.edges = 0,
                RunBound::Work => limits.run.work = 0,
                RunBound::Members => unreachable!(),
            }
            assert!(
                matches!(machine.export(&root, limits), Err(TransferError::Run(RunError::LimitExceeded { bound: refused, .. })) if refused == bound),
                "zero {bound:?}"
            );
            assert_eq!(calls.get(), 0);
        }
    }
}

#[test]
fn source_owner_and_quiescence_are_required() {
    let mut source = session();
    let code = code(&mut source, "\"owned\"");
    let mut machine = CheckedMachine::new(profile(), None);
    assert!(matches!(
        machine.retain_result(),
        Err(RunError::InvalidCall)
    ));
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let mut foreign = CheckedMachine::new(profile(), None);
    assert!(matches!(
        foreign.export(&root, TransferLimits::default()),
        Err(TransferError::Run(RunError::InvalidCall))
    ));
    assert!(matches!(
        foreign.begin_root(&root, None, RunLimits::default()),
        Err(RunError::InvalidCall)
    ));
    machine.begin(&code, RunLimits::default()).unwrap();
    assert!(matches!(
        machine.export(&root, TransferLimits::default()),
        Err(TransferError::Run(RunError::RunPaused))
    ));
}

#[test]
fn nested_resources_refuse_but_unrelated_affine_globals_are_omitted() {
    const SIGNATURE: &str = "pub type resource File\npub open: () -> File";
    let calls = Rc::new(Cell::new(0));
    let domain = value::resource::ResourceDomain::new();
    let checked_declarations =
        CheckedDeclarations::check(&header(SIGNATURE), &[], Limits::default())
            .unwrap();
    let selector = checked_declarations
        .members()
        .iter()
        .position(|member| member.member.name == "open")
        .unwrap();
    let seen = Rc::clone(&calls);
    let entry = Entry::new(
        checked_declarations.declaration(selector).unwrap(),
        Transport::Value,
        move |&mut (), mut call: Invocation<'_>| {
            seen.set(seen.get() + 1);
            let ty = call.pending_resource_type().unwrap();
            Reply::Value(Ok(domain.issue(&ty, Rc::from(&b"owned-file"[..]))))
        },
    );
    let source_profile = Rc::new(
        Profile::new(
            checked_declarations,
            vec![entry],
            ProfileLimits::default(),
        )
        .unwrap(),
    );
    let mut source = CheckedSession::new(
        header(SIGNATURE),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(source_profile, None);
    let first = code(&mut source, "use io\nowned = io.open ()\nowned");
    assert!(matches!(
        machine.run(&first, RunLimits::default()).unwrap(),
        Outcome::Request(_)
    ));
    assert_eq!(calls.get(), 0);
    let (call, reply) = machine
        .dispatch(&mut (), RunLimits::default())
        .unwrap()
        .into_parts();
    assert!(matches!(
        machine.reply(&call, reply, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Resource(_)))
    ));
    assert_eq!(calls.get(), 1);
    calls.set(0);
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    for text in [
        "nested = [[owned]]\nnested",
        "make = captured => (_ => captured)\nmake owned",
    ] {
        let code = code(&mut source, text);
        assert!(matches!(
            machine.run(&code, RunLimits::default()).unwrap(),
            Outcome::Done(Ok(_))
        ));
        let root = machine.retain_result().unwrap();
        assert!(matches!(
            machine.export(&root, limits),
            Err(TransferError::Affinity { .. })
        ));
        assert_eq!(calls.get(), 0, "refusal cannot call the issuer");
    }
    let code = code(&mut source, "pure: Integer -> Integer = n => n + 1\npure");
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let packet = machine.export(&root, limits).unwrap();
    let (destination, _root) =
        unwrap_import(CheckedMachine::import(packet, profile(), None, limits));
    assert!(
        destination
            .globals()
            .all(|(_, value)| !matches!(value, Value::Resource(_))),
        "omitted resources are unavailable"
    );
    assert_eq!(calls.get(), 0);
}

#[test]
fn callable_packet_reconstructs_checked_source_on_another_thread() {
    let mut source = session();
    let code = code(
        &mut source,
        "identity: Integer -> Integer = n => n\nidentity",
    );
    let mut machine = CheckedMachine::new(profile(), None);
    assert!(matches!(
        machine.run(&code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Function(_)))
    ));
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let packet = machine.export(&root, limits).unwrap();
    let charges = packet.charges();
    std::thread::spawn(move || {
        let (machine, root) = unwrap_import(CheckedMachine::import(
            packet,
            profile(),
            None,
            limits,
        ));
        let copied = machine.export(&root, limits).unwrap();
        assert_eq!(copied.charges().bytes, charges.bytes);
        assert_eq!(copied.charges().payload, charges.payload);
    })
    .join()
    .unwrap();
}

#[test]
fn measured_standard_word_count_roundtrips_at_default_limits() {
    // Exact namespaces/order from the Standard host's SOURCES, including the
    // original declarations even though this callable uses only Prelude code.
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
    let report = Executable::check_script(
        include_str!("../../../../Documentation/dogfood/wc.fipe"),
        "",
        Vec::new(),
        &declarations,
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
    let profile = Rc::new(
        Profile::<(), ()>::new(
            CheckedDeclarations::check(&declarations, &[], Limits::default())
                .unwrap(),
            Vec::new(),
            ProfileLimits::default(),
        )
        .unwrap(),
    );
    let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
    let value = machine
        .run(report.executable().unwrap(), RunLimits::default())
        .unwrap();
    assert!(matches!(value, Outcome::Done(Ok(Value::Function(_)))));
    let root = machine.retain_result().unwrap();
    let packet = machine.export(&root, TransferLimits::default()).unwrap();
    let (mut destination, root) = unwrap_import(CheckedMachine::import(
        packet,
        profile,
        None,
        TransferLimits::default(),
    ));
    assert!(matches!(destination.run_root(
        &root, Some(Value::text("one two\nthree\n")), RunLimits::default(),
    ).unwrap(), Outcome::Done(Ok(Value::Text(text))) if &*text == "2 3 14"));
}

fn header(signature: &str) -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("io", signature).unwrap();
    declarations
}

fn counting_profile(
    signature: &str,
    bound: bool,
    calls: Rc<Cell<usize>>,
) -> Rc<Profile<'static, (), Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&header(signature), &[], Limits::default())
            .unwrap();
    let entries = if bound {
        let selector = checked_declarations
            .members()
            .iter()
            .position(|member| member.member.name == "echo")
            .unwrap();
        vec![Entry::new(
            checked_declarations.declaration(selector).unwrap(),
            Transport::Value,
            move |&mut (), call: Invocation<'_>| {
                calls.set(calls.get() + 1);
                Reply::Value(Ok(call.arguments()[0].clone()))
            },
        )]
    } else {
        Vec::new()
    };
    Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
    )
}

#[test]
fn destination_profile_refusal_returns_callable_packet_without_effects() {
    const SIGNATURE: &str = "pub echo: Integer -> Integer";
    let source_calls = Rc::new(Cell::new(0));
    let mut source = CheckedSession::new(
        header(SIGNATURE),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let code = code(
        &mut source,
        "use io\ngo: Integer -> Integer = n => io.echo n\ngo",
    );
    let preparation = code.preparation_charges();
    let mut machine = CheckedMachine::new(
        counting_profile(SIGNATURE, true, Rc::clone(&source_calls)),
        None,
    );
    assert!(matches!(
        machine.run(&code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Function(_)))
    ));
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let packet = machine.export(&root, limits).unwrap();
    let charges = packet.charges();
    let destination_calls = Rc::new(Cell::new(0));
    let Err(failure) = CheckedMachine::import(
        packet,
        counting_profile(SIGNATURE, false, Rc::clone(&destination_calls)),
        None,
        limits,
    ) else {
        panic!("missing destination binding")
    };
    let (packet, error) = failure.into_parts();
    assert!(
        matches!(error, TransferError::Run(RunError::MissingMember { .. })),
        "{error:?}"
    );
    assert_eq!(packet.charges(), charges);
    let Err(failure) = CheckedMachine::import(
        packet,
        counting_profile(
            "pub echo: String -> String",
            true,
            Rc::clone(&destination_calls),
        ),
        None,
        limits,
    ) else {
        panic!("incompatible destination contract")
    };
    let (packet, error) = failure.into_parts();
    assert!(
        matches!(
            error,
            TransferError::Run(RunError::IncompatibleInterface { .. })
        ),
        "{error:?}"
    );
    assert_eq!(packet.charges(), charges);
    let (_destination, _root) = unwrap_import(CheckedMachine::import(
        packet,
        counting_profile(SIGNATURE, true, Rc::clone(&destination_calls)),
        None,
        limits,
    ));
    assert_eq!(source_calls.get(), 0);
    assert_eq!(destination_calls.get(), 0);
    assert_eq!(code.preparation_charges(), preparation);
    assert_eq!(machine.export(&root, limits).unwrap().charges(), charges);
}

#[test]
fn recursive_code_global_and_nominal_type_survive_snapshot() {
    let mut source = session();
    let code = code(&mut source, "type Tree { Leaf(value: Integer), Branch(children: Vec<Tree>) }\ndown: Integer -> Integer = n => if n == 0 { 0 } else { down (n - 1) }\n(down, Branch [Leaf 7])");
    let mut machine = CheckedMachine::new(profile(), None);
    assert!(matches!(
        machine.run(&code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Tuple(_)))
    ));
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let packet = machine.export(&root, limits).unwrap();
    let charges = packet.charges();
    let (machine, root) =
        unwrap_import(CheckedMachine::import(packet, profile(), None, limits));
    let rebuilt = machine.export(&root, limits).unwrap();
    assert_eq!(rebuilt.charges().bytes, charges.bytes);
    assert_eq!(rebuilt.charges().payload, charges.payload);
}

#[test]
fn live_prefix_root_survives_a_retired_return_line_but_not_its_definition() {
    let mut source = session();
    let Outcome::Done(Ok(definition)) =
        source.line("f: Integer -> Integer = n => n + 1")
    else {
        panic!("definition")
    };
    let mut machine = CheckedMachine::new(profile(), None);
    let _ = machine
        .run(definition.executable().unwrap(), RunLimits::default())
        .unwrap();
    let Outcome::Done(Ok(returned)) = source.line("f") else {
        panic!("return line")
    };
    let _ = machine
        .run(returned.executable().unwrap(), RunLimits::default())
        .unwrap();
    let root = machine.retain_result().unwrap();
    let withdrawn = source
        .withdraw(returned.accepted().unwrap())
        .unwrap()
        .unwrap();
    machine.withdraw(&withdrawn).unwrap();
    let Outcome::Done(Ok(unjoined)) =
        source.line("g: String -> String = s => s")
    else {
        panic!("reused source positions")
    };
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    assert!(matches!(
        machine
            .run_root(&root, Some(Value::Int(7)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(Value::Int(8)))
    ));
    let packet = machine.export(&root, limits).unwrap();
    let (mut destination, imported_root) =
        unwrap_import(CheckedMachine::import(packet, profile(), None, limits));
    assert!(matches!(
        destination
            .run_root(&imported_root, Some(Value::Int(7)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(Value::Int(8)))
    ));
    source
        .withdraw(unjoined.accepted().unwrap())
        .unwrap()
        .unwrap();
    let mut retired_source = session();
    let Outcome::Done(Ok(retired)) =
        retired_source.line("f: Integer -> Integer = n => n + 1\nf")
    else {
        panic!("retirable definition")
    };
    let mut retired_machine = CheckedMachine::new(profile(), None);
    let _ = retired_machine
        .run(retired.executable().unwrap(), RunLimits::default())
        .unwrap();
    let retired_root = retired_machine.retain_result().unwrap();
    let withdrawn = retired_source
        .withdraw(retired.accepted().unwrap())
        .unwrap()
        .unwrap();
    retired_machine.withdraw(&withdrawn).unwrap();
    assert!(matches!(
        retired_machine.begin_root(
            &retired_root,
            Some(Value::Int(7)),
            RunLimits::default()
        ),
        Err(RunError::StaleContext { .. })
    ));
    let refusal = retired_machine.export(&retired_root, limits).err();
    assert!(
        matches!(
            refusal,
            Some(TransferError::Run(RunError::StaleContext { .. }))
        ),
        "{refusal:?}"
    );
}

#[test]
fn retained_walk_rows_prove_destination_members_before_effects() {
    let show = "type P: Show { x: Integer }\nimpl P: Show { show = self => show (io.echo self.x) }\n";
    let eq = "type P: Eq { x: Integer }\nimpl P: Eq { eq = other self => (io.echo self.x) == other.x }\n";
    let cmp = "type P: Ord { x: Integer }\nimpl P: Ord { cmp = other self => (io.echo self.x).cmp other.x }\n";
    let read = "type P: Read { x: Integer }\nimpl P: Read { read = s => Ok (P (io.echo (len s))) }\n";
    let sum = "type P: Add & Zero { x: Integer }\nimpl P: Add { add = self other => P ((io.echo self.x) + other.x) }\nimpl P: Zero { zero = P (io.echo 0) }\n";
    for (prefix, body, input) in [
        (show.to_owned(), "f: Integer -> String = n => show (P n)\nf", Value::Int(4)),
        (format!("{show}type Outer: Show {{ inner: P }}\n"), "f: Integer -> String = n => show (Outer (P n))\nf", Value::Int(4)),
        (show.to_owned(), "f: Integer -> String = n => show [P n]\nf", Value::Int(4)),
        (eq.to_owned(), "f: Integer -> Bool = n => (P n) == (P n)\nf", Value::Int(4)),
        (eq.to_owned(), "f: Integer -> Vec<Count<P>> = n => [P n, P n] | count\nf", Value::Int(4)),
        (cmp.to_owned(), "f: Integer -> Ordering = n => (P n).cmp (P n)\nf", Value::Int(4)),
        (read.to_owned(), "f: String -> Integer = s => read<P> s | { Ok p => p.x, Err e => 0 }\nf", Value::text("abcd")),
        (sum.to_owned(), "f: Integer -> Integer = n => { xs: Vec<P> = [P n, P n]\n(xs | sum).x }\nf", Value::Int(4)),
        (sum.to_owned(), "f: Integer -> Integer = n => { xs: Vec<P> = []\n(xs | sum).x }\nf", Value::Int(4)),
    ] {
        let mut session = CheckedSession::new(header("pub echo: Integer -> Integer"), check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let source = code(&mut session, &format!("use io\n{prefix}{body}"));
        let mut machine = CheckedMachine::new(tracing_profile(), None);
        let mut calls = Vec::new();
        let outcome = machine.run(&source, RunLimits::default()).unwrap();
        let _ = finish_trace(&mut machine, &mut calls, outcome);
        let root = machine.retain_result().unwrap();
        calls.clear();
        let outcome = machine.run_root(&root, Some(input.clone()), RunLimits::default()).unwrap();
        let expected = finish_trace(&mut machine, &mut calls, outcome);
        let packet = machine.export(&root, TransferLimits::default()).unwrap();
        let charges = packet.charges();
        let destination_calls = Rc::new(Cell::new(0));
        let mut packet = packet;
        for (signature, bound) in [("pub echo: Integer -> Integer", false), ("pub echo: String -> String", true)] {
            let Err(failure) = CheckedMachine::import(packet, counting_profile(signature, bound, Rc::clone(&destination_calls)), None, TransferLimits::default()) else { panic!("row requirements: {body}") };
            let (returned, error) = failure.into_parts();
            assert!(matches!(error, TransferError::Run(RunError::MissingMember { .. } | RunError::IncompatibleInterface { .. })), "{body}: {error:?}");
            assert_eq!(returned.charges(), charges);
            assert_eq!(destination_calls.get(), 0);
            packet = returned;
        }
        let (mut destination, root) = unwrap_import(CheckedMachine::import(packet, tracing_profile(), None, TransferLimits::default()));
        let outcome = destination.run_root(&root, Some(input), RunLimits::default()).unwrap();
        let mut destination_calls = Vec::new();
        assert_eq!(finish_trace(&mut destination, &mut destination_calls, outcome), expected, "{body}");
        assert_eq!(destination_calls, calls, "{body}");
    }
}

#[test]
fn transferred_default_chains_keep_precedence_and_destination_proof() {
    let leaf = "type Leaf: Default { n: Integer = 5 }";
    let effect = "type Leaf: Default { n: Integer = (io.echo 5) }";
    let member = "type P { x: Integer }\nimpl P { mk = self => Leaf self.x }";
    let wrapper = "type W: Default { leaf: Leaf }";
    for (program, expected, expected_calls) in [
        (format!("{leaf}\nimpl Leaf: Default {{ default = Leaf 73 }}"), "(Leaf n).default.n", 73, &[][..]),
        (format!("{leaf}\n{member}"), "(P n).mk.default.n", 5, &[][..]),
        (format!("{leaf}\ntype H {{ leaf: Leaf }}"), "(H (Leaf n)).leaf.default.n", 5, &[][..]),
        (format!("{leaf}\ntype W<T: Default>: Default {{ t: T, k: Integer = 9 }}"), "(W (Leaf n) n).default.t.n", 5, &[][..]),
        (format!("{leaf}\n{wrapper}\ntype P {{ x: Integer }}\nimpl P {{ mk = self => W (Leaf self.x) }}\nimpl Leaf: Default {{ default = Leaf (io.echo 73) }}"), "(P n).mk.default.leaf.n", 73, &[73][..]),
        (format!("{effect}\n{member}"), "(P n).mk.default.n", 5, &[5][..]),
        (format!("{effect}\ntype H {{ leaf: Leaf }}"), "(H (Leaf n)).leaf.default.n", 5, &[5][..]),
        (format!("{effect}\ntype W<T: Default>: Default {{ t: T, k: Integer = 9 }}"), "(W (Leaf n) n).default.t.n", 5, &[5][..]),
        (format!("{effect}\nimpl Leaf: Default {{ default = Leaf 73 }}\n{member}"), "(P n).mk.default.n", 73, &[][..]),
        (format!("{effect}\n{wrapper}\ntype Outer: Default {{ w: W }}"), "(Outer (W (Leaf n))).default.w.leaf.n", 5, &[5][..]),
    ].into_iter().map(|(prefix, expression, expected, calls)| {
        (format!("use io\n{prefix}\nf: Integer -> Integer = n => {expression}\nf"), expected, calls)
    }).chain(core::iter::once((
        // Session mode retains a generated row before the written one arrives.
        format!("use io\n{leaf}\nf: Integer -> Integer = n => (Leaf n).default.n\nimpl Leaf: Default {{ default = Leaf (io.echo 73) }}\nf"),
        73,
        &[73][..],
    ))) {
        // Both a single checked build and accumulated session rows travel.
        for joined in [false, true] {
            let mut source = CheckedSession::new(header("pub echo: Integer -> Integer"), check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
            let mut machine = CheckedMachine::new(tracing_profile(), None);
            let mut calls = Vec::new();
            let entries: Vec<_> = if joined { program.lines().collect() } else { vec![program.as_str()] };
            for entry in entries {
                let executable = code(&mut source, entry);
                let outcome = machine.run(&executable, RunLimits::default()).unwrap();
                let _ = finish_trace(&mut machine, &mut calls, outcome);
            }
            assert!(calls.is_empty(), "defaults remain inside the retained body");
            let root = machine.retain_result().unwrap();
            let outcome = machine.run_root(&root, Some(Value::Int(13)), RunLimits::default()).unwrap();
            assert_eq!(finish_trace(&mut machine, &mut calls, outcome), Value::Int(expected), "{program}");
            assert_eq!(calls, expected_calls, "{program}");
            let fuel = machine.charged();
            let mut packet = machine.export(&root, TransferLimits::default()).unwrap();
            let charges = packet.charges();
            let destination_calls = Rc::new(Cell::new(0));
            let unbound = counting_profile("pub echo: Integer -> Integer", false, Rc::clone(&destination_calls));
            if expected_calls.is_empty() {
                let (mut destination, imported) = unwrap_import(CheckedMachine::import(packet, unbound, None, TransferLimits::default()));
                assert!(matches!(destination.run_root(&imported, Some(Value::Int(13)), RunLimits::default()).unwrap(), Outcome::Done(Ok(Value::Int(value))) if value == expected), "{program}");
                assert_eq!(destination_calls.get(), 0);
                assert_eq!(destination.charged(), fuel);
                packet = machine.export(&root, TransferLimits::default()).unwrap();
            } else {
                let Err(failure) = CheckedMachine::import(packet, unbound, None, TransferLimits::default()) else { panic!("unproved default: {program}") };
                let (returned, error) = failure.into_parts();
                assert!(matches!(error, TransferError::Run(RunError::MissingMember { .. })), "{program}: {error:?}");
                assert_eq!(returned.charges(), charges);
                assert_eq!(destination_calls.get(), 0);
                packet = returned;
            }
            let (mut destination, root) = unwrap_import(CheckedMachine::import(packet, tracing_profile(), None, TransferLimits::default()));
            let mut destination_calls = Vec::new();
            let outcome = destination.run_root(&root, Some(Value::Int(13)), RunLimits::default()).unwrap();
            assert_eq!(finish_trace(&mut destination, &mut destination_calls, outcome), Value::Int(expected), "{program}");
            assert_eq!(destination_calls, expected_calls, "{program}");
            assert_eq!(destination.charged(), fuel, "{program}");
        }
    }
}

#[test]
fn host_nonfinite_values_refuse_both_captured_and_data_exports() {
    for (ty, value) in [
        ("F32", Value::F32(f32::NAN)),
        ("F32", Value::F32(f32::INFINITY)),
        ("F64", Value::F64(f64::NAN)),
        ("F64", Value::F64(f64::NEG_INFINITY)),
    ] {
        let mut source = session();
        let code = code(
            &mut source,
            &format!("hold: {ty} -> (Integer -> {ty}) = x => (n => x)\nhold"),
        );
        let mut machine = CheckedMachine::new(profile(), None);
        let _ = machine.run(&code, RunLimits::default()).unwrap();
        let hold = machine.retain_result().unwrap();
        let outcome = machine
            .run_root(&hold, Some(value), RunLimits::default())
            .unwrap();
        assert!(matches!(&outcome, Outcome::Done(Ok(Value::Function(_)))));
        let captured = machine.retain_result().unwrap();
        drop(outcome);
        assert!(matches!(
            machine.export(&captured, TransferLimits::default()),
            Err(TransferError::InvalidPacket { .. })
        ));
        let outcome = machine
            .run_root(&captured, Some(Value::Int(0)), RunLimits::default())
            .unwrap();
        assert!(
            matches!(&outcome, Outcome::Done(Ok(Value::F32(value))) if !value.is_finite())
                || matches!(&outcome, Outcome::Done(Ok(Value::F64(value))) if !value.is_finite())
        );
        let data = machine.retain_result().unwrap();
        assert!(matches!(
            machine.export(&data, TransferLimits::default()),
            Err(TransferError::InvalidPacket { .. })
        ));
    }
}

#[test]
fn distinct_text_captures_fit_the_default_work_limit() {
    let mut source = session();
    let code = code(
        &mut source,
        "hold: Vec<String> -> (Integer -> Vec<String>) = xs => (n => xs)\nhold",
    );
    let mut machine = CheckedMachine::new(profile(), None);
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let hold = machine.retain_result().unwrap();
    let values = Value::seq(
        (0..10_000)
            .map(|index| Value::text(&index.to_string()))
            .collect(),
    );
    let outcome = machine
        .run_root(&hold, Some(values), RunLimits::default())
        .unwrap();
    assert!(matches!(&outcome, Outcome::Done(Ok(Value::Function(_)))));
    let root = machine.retain_result().unwrap();
    let packet = machine
        .export(
            &root,
            TransferLimits {
                allocations: 16 * 1024 * 1024 * 1024,
                ..TransferLimits::default()
            },
        )
        .unwrap();
    assert!(packet.charges().run.work < TransferLimits::default().run.work);
}

#[test]
fn data_allocation_allowances_stay_within_measured_envelopes() {
    // The integer ceiling retains the original three-times envelope.
    // The string reference measures the shared registry on a 64-bit build.
    for (kind, values, actual, ratio) in [
        (
            "Integer",
            Value::seq((0..100_000).map(Value::Int).collect()),
            4_800_872usize,
            3,
        ),
        (
            "String",
            Value::seq(
                (0..100_000)
                    .map(|index| Value::text(&index.to_string()))
                    .collect(),
            ),
            16_475_674usize,
            6,
        ),
    ] {
        let mut source = session();
        let code = code(
            &mut source,
            &format!("identity: Vec<{kind}> -> Vec<{kind}> = v => v\nidentity"),
        );
        let mut machine = CheckedMachine::new(profile(), None);
        let _ = machine.run(&code, RunLimits::default()).unwrap();
        let function = machine.retain_result().unwrap();
        let outcome = machine
            .run_root(
                &function,
                Some(values),
                RunLimits {
                    nodes: 4_000_000,
                    edges: 8_000_000,
                    ..RunLimits::default()
                },
            )
            .unwrap();
        assert!(matches!(&outcome, Outcome::Done(Ok(Value::Seq(_)))));
        let root = machine.retain_result().unwrap();
        let packet = machine.export(&root, TransferLimits::default()).unwrap();
        assert!(
            packet.charges().allocations <= actual * ratio,
            "{kind}: {:?}",
            packet.charges()
        );
    }
}

#[test]
fn captured_allocation_allowances_stay_within_measured_envelopes() {
    // Counting-allocator reference requests on the qualified 64-bit build.
    for (kind, values, actual) in [
        (
            "Integer",
            Value::seq((0..100_000).map(Value::Int).collect()),
            204_397_889usize,
        ),
        (
            "String",
            Value::seq(
                (0..5_000)
                    .map(|index| Value::text(&index.to_string()))
                    .collect(),
            ),
            83_620_555usize,
        ),
    ] {
        let mut source = session();
        let code = code(
            &mut source,
            &format!("hold: Vec<{kind}> -> (Integer -> Vec<{kind}>) = xs => (n => xs)\nhold"),
        );
        let mut machine = CheckedMachine::new(profile(), None);
        let _ = machine.run(&code, RunLimits::default()).unwrap();
        let hold = machine.retain_result().unwrap();
        let limits = RunLimits {
            nodes: 4_000_000,
            edges: 8_000_000,
            ..RunLimits::default()
        };
        let outcome = machine.run_root(&hold, Some(values), limits).unwrap();
        assert!(matches!(&outcome, Outcome::Done(Ok(Value::Function(_)))));
        let root = machine.retain_result().unwrap();
        let packet = machine
            .export(
                &root,
                TransferLimits {
                    run: limits,
                    ..TransferLimits::default()
                },
            )
            .unwrap();
        assert!(
            packet.charges().allocations <= actual * 3,
            "{kind}: {:?}",
            packet.charges()
        );
    }
}

#[cfg(target_pointer_width = "64")]
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "keep measured fixtures beside their transactional charge assertions"
)]
fn allocation_allowances_pin_export_and_import_layouts() {
    // An external Rust 1.98.1 counting allocator measured the two calls
    // five times on a 64-bit build, excluding profile construction.
    for (
        kind,
        values,
        captured,
        export,
        import,
        export_actual,
        import_actual,
    ) in [
        (
            "String",
            Value::text(&"x".repeat(4 << 20)),
            false,
            4_195_264,
            4_194_584,
            4_194_776,
            4_194_536,
        ),
        (
            "Vec<Integer>",
            Value::seq((0..100_000).map(Value::Int).collect()),
            false,
            8_801_504,
            8_000_280,
            2_400_696,
            1_600_232,
        ),
        (
            "Vec<Integer>",
            Value::seq((0..100_000).map(Value::Int).collect()),
            true,
            312_419_690,
            312_397_686,
            179_927_612,
            193_735_945,
        ),
        (
            "Vec<String>",
            Value::seq(
                (0..5_000)
                    .map(|index| Value::text(&index.to_string()))
                    .collect(),
            ),
            true,
            157_071_422,
            155_026_496,
            81_345_976,
            96_083_067,
        ),
        (
            "Vec<Vec<Integer>>",
            Value::seq(
                (0..300)
                    .map(|_| Value::seq((0..300).map(Value::Int).collect()))
                    .collect(),
            ),
            true,
            290_391_414,
            291_423_158,
            131_978_933,
            147_305_478,
        ),
    ] {
        let text = if captured {
            format!(
                "hold: {kind} -> (Integer -> {kind}) = xs => (n => xs)\nhold"
            )
        } else {
            format!("identity: {kind} -> {kind} = v => v\nidentity")
        };
        let mut source = session();
        let executable = code(&mut source, &text);
        let mut machine = CheckedMachine::new(profile(), None);
        let _ = machine.run(&executable, RunLimits::default()).unwrap();
        let function = machine.retain_result().unwrap();
        let run = RunLimits {
            nodes: 4_000_000,
            edges: 8_000_000,
            ..RunLimits::default()
        };
        let outcome = machine.run_root(&function, Some(values), run).unwrap();
        assert!(matches!(outcome, Outcome::Done(Ok(_))));
        let root = machine.retain_result().unwrap();
        let limits = TransferLimits {
            run,
            ..TransferLimits::default()
        };
        let mut packet = machine.export(&root, limits).unwrap();
        assert_eq!(
            packet.charges().allocations,
            export,
            "{kind}, captured={captured}"
        );
        assert!(
            export >= export_actual,
            "export charge below allocator requests"
        );
        assert!(
            import >= import_actual,
            "import charge below allocator requests"
        );
        if !captured && kind == "Vec<Integer>" {
            // The public export visits each value, then copies the one
            // vector backing. Integers are inline.
            let charges = packet.charges().run;
            assert_eq!(charges.nodes, 100_002);
            assert_eq!(charges.edges, 200_001);
            assert!(charges.work <= 400_100);
        }
        let charges = packet.charges();
        for allocations in [import_actual - 1, import - 1] {
            let Err(failure) = CheckedMachine::import(
                packet,
                profile(),
                None,
                TransferLimits {
                    allocations,
                    ..limits
                },
            ) else {
                panic!("import accepted less than the reference: {kind}, captured={captured}")
            };
            let (returned, error) = failure.into_parts();
            assert!(
                matches!(
                    error,
                    TransferError::LimitExceeded {
                        bound: TransferBound::Allocations,
                        ..
                    }
                ),
                "{kind}: {error:?}"
            );
            assert_eq!(returned.charges(), charges);
            packet = returned;
        }
        let (mut destination, imported) =
            unwrap_import(CheckedMachine::import(
                packet,
                profile(),
                None,
                TransferLimits {
                    allocations: import,
                    ..limits
                },
            ));
        let input = captured.then_some(Value::Int(0));
        let Outcome::Done(Ok(expected)) =
            machine.run_root(&root, input.clone(), run).unwrap()
        else {
            panic!("source result")
        };
        let Outcome::Done(Ok(actual)) =
            destination.run_root(&imported, input, run).unwrap()
        else {
            panic!("imported result")
        };
        assert_eq!(actual, expected, "{kind}, captured={captured}");
    }
}

#[test]
fn stored_alias_transfers_later_delivered_member_bodies() {
    // Exercise export from both the writing unit and a following unit. Unit's
    // delivery list is consumed before Code/Program enter the packet graph.
    for return_with_member in [false, true] {
        let mut source = CheckedSession::new(
            header("pub echo: Integer -> Integer"),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut machine = CheckedMachine::new(tracing_profile(), None);
        let mut calls = Vec::new();
        let implementation =
            "impl P: Show { show = self => show (io.echo self.n) }";
        let writing_line = if return_with_member {
            format!("{implementation}\nh")
        } else {
            implementation.to_owned()
        };
        let mut entries = vec![
            "use io",
            "type P: Show { n: Integer }",
            "g: Integer -> String = n => (P n).show",
            "h = g",
            writing_line.as_str(),
        ];
        if !return_with_member {
            entries.push("h");
        }
        for entry in entries {
            let executable = code(&mut source, entry);
            let outcome =
                machine.run(&executable, RunLimits::default()).unwrap();
            let _ = finish_trace(&mut machine, &mut calls, outcome);
        }
        assert!(calls.is_empty());
        let root = machine.retain_result().unwrap();
        let outcome = machine
            .run_root(&root, Some(Value::Int(13)), RunLimits::default())
            .unwrap();
        assert_eq!(
            finish_trace(&mut machine, &mut calls, outcome),
            Value::text("13")
        );
        assert_eq!(calls, [13]);
        let packet = machine.export(&root, TransferLimits::default()).unwrap();
        let charges = packet.charges();
        let destination_calls = Rc::new(Cell::new(0));
        let Err(failure) = CheckedMachine::import(
            packet,
            counting_profile(
                "pub echo: Integer -> Integer",
                false,
                Rc::clone(&destination_calls),
            ),
            None,
            TransferLimits::default(),
        ) else {
            panic!("unbound delivered body")
        };
        let (packet, error) = failure.into_parts();
        assert!(
            matches!(error, TransferError::Run(RunError::MissingMember { .. })),
            "{error:?}"
        );
        assert_eq!(destination_calls.get(), 0);
        assert_eq!(packet.charges(), charges);
        let (mut destination, imported) =
            unwrap_import(CheckedMachine::import(
                packet,
                tracing_profile(),
                None,
                TransferLimits::default(),
            ));
        let outcome = destination
            .run_root(&imported, Some(Value::Int(13)), RunLimits::default())
            .unwrap();
        let mut calls = Vec::new();
        assert_eq!(
            finish_trace(&mut destination, &mut calls, outcome),
            Value::text("13")
        );
        assert_eq!(calls, [13]);
    }
}

#[test]
fn retained_collection_walk_keeps_its_proof_after_transfer() {
    let mut source = CheckedSession::new(
        header(
            "pub echo: Integer -> Integer\npub sentinel: Integer -> Integer",
        ),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(tracing_profile(), None);
    let mut calls = Vec::new();
    for entry in [
        "use io", "type P: Show { n: Integer }",
        "g: Integer -> String = n => (P n).show", "fs = [g, g]",
        "impl P: Show { show = self => show (if False { io.sentinel 0 } else { io.echo self.n }) }",
        "fold: Integer -> String = n => fs.fold \"\" (s f => f n)\nfold",
    ] {
        let executable = code(&mut source, entry);
        let outcome = machine.run(&executable, RunLimits::default()).unwrap();
        let _ = finish_trace(&mut machine, &mut calls, outcome);
    }
    assert!(calls.is_empty());
    let root = machine.retain_result().unwrap();
    let outcome = machine
        .run_root(&root, Some(Value::Int(13)), RunLimits::default())
        .unwrap();
    assert_eq!(
        finish_trace(&mut machine, &mut calls, outcome),
        Value::text("13")
    );
    assert_eq!(calls, [13, 13]);
    let packet = machine.export(&root, TransferLimits::default()).unwrap();
    let destination_calls = Rc::new(Cell::new(0));
    let Err(failure) = CheckedMachine::import(
        packet,
        counting_profile(
            "pub echo: Integer -> Integer",
            false,
            Rc::clone(&destination_calls),
        ),
        None,
        TransferLimits::default(),
    ) else {
        panic!("unbound written body")
    };
    let (packet, error) = failure.into_parts();
    assert!(
        matches!(error, TransferError::Run(RunError::MissingMember { .. })),
        "{error:?}"
    );
    assert_eq!(destination_calls.get(), 0);
    let (mut destination, imported) = unwrap_import(CheckedMachine::import(
        packet,
        tracing_profile(),
        None,
        TransferLimits::default(),
    ));
    let outcome = destination
        .run_root(&imported, Some(Value::Int(13)), RunLimits::default())
        .unwrap();
    let mut calls = Vec::new();
    assert_eq!(
        finish_trace(&mut destination, &mut calls, outcome),
        Value::text("13")
    );
    assert_eq!(calls, [13, 13]);
}

#[test]
fn source_carrying_payload_has_exact_boundaries() {
    for (text, payload) in [
        ("f = n => n + 1\nf", 35_631_797),
        ("f = u => \"text\"\nf", 35_624_416),
        (
            "type P: Show { n: Integer }\ng: () -> String = u => (P 1).show\ng",
            35_627_875,
        ),
    ] {
        let mut source = session();
        let code = code(&mut source, text);
        let mut machine = CheckedMachine::new(profile(), None);
        let _ = machine.run(&code, RunLimits::default()).unwrap();
        let root = machine.retain_result().unwrap();
        let packet = machine.export(&root, TransferLimits::default()).unwrap();
        assert_eq!(packet.charges().payload, payload, "{text}");
        let exact = TransferLimits {
            payload,
            ..TransferLimits::default()
        };
        let short = TransferLimits {
            payload: payload - 1,
            ..exact
        };
        assert!(machine.export(&root, exact).is_ok());
        assert!(matches!(
            machine.export(&root, short),
            Err(TransferError::LimitExceeded {
                bound: TransferBound::Payload,
                ..
            })
        ));
        let packet =
            match CheckedMachine::import(packet, profile(), None, short) {
                Ok(_) => panic!(
                    "import must refuse one byte below the exact payload"
                ),
                Err(error) => {
                    let (packet, error) = error.into_parts();
                    assert!(matches!(
                        error,
                        TransferError::LimitExceeded {
                            bound: TransferBound::Payload,
                            ..
                        }
                    ));
                    packet
                }
            };
        let _ = unwrap_import(CheckedMachine::import(
            packet,
            profile(),
            None,
            exact,
        ));
    }
}
