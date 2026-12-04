use super::super::*;
use super::support::*;
use crate::hir::Derived;
use crate::{
    admission::{producer::Executable, Limits, ProducerLimits, RunLimits},
    embed::Outcome,
    value::Closure,
    vm::Machine,
};
use alloc::{boxed::Box, vec};

fn preflight_trace<'a>(
    program: &'a crate::mir::Program,
    machine: &'a Machine,
) -> Trace<'a> {
    InputRoots {
        callables: Vec::new(),
    }
    .calls(
        program,
        &[],
        &[],
        machine,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap()
}

#[test]
fn stored_preflight_memo_pays_first_traversal_and_each_lookup() {
    let code = Executable::check_source(
        "()",
        crate::decl::Declarations::new(),
        Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let machine = Machine::new(None);
    let value = Value::seq(vec![Value::Unit; 100]);
    let program = &code.0.program;
    let mut trace = preflight_trace(program, &machine);
    let direct = Rc::new(RunMeter::new(RunLimits::default()));
    crate::admission::machine::preflight_value(program, &value, &direct)
        .unwrap();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    trace.preflight_stored(&value, &meter).unwrap();
    let first = meter.charges();
    let paid = direct.charges();
    assert_eq!(
        (first.nodes, first.edges, first.work),
        (paid.nodes + 1, paid.edges + 1, paid.work + 4)
    );
    let hit = Rc::new(RunMeter::new(RunLimits {
        nodes: 0,
        edges: 0,
        members: 0,
        work: 2,
    }));
    trace.preflight_stored(&value, &hit).unwrap();
    assert_eq!(hit.charges().work, 2);
    let short = Rc::new(RunMeter::new(RunLimits {
        work: 1,
        ..RunLimits::default()
    }));
    assert!(matches!(
        trace.preflight_stored(&value, &short),
        Err(RunError::LimitExceeded {
            bound: RunBound::Work,
            ..
        })
    ));
    assert_eq!(machine.charged(), 0);
}

#[test]
fn stored_preflight_memo_separates_packed_views_and_never_retains_refusal() {
    let code = Executable::check_source(
        "()",
        crate::decl::Declarations::new(),
        Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let machine = Machine::new(None);
    let payload = Value::seq(vec![Value::Unit; 3]);
    let packed = |source| {
        Value::Packed(Rc::new(
            crate::value::Packed::from_data(source, hir::Type::Unit, &payload)
                .unwrap(),
        ))
    };
    let valid = packed(hir::Type::Unit);
    let invalid = packed(hir::Type::Meaning {
        index: usize::MAX,
        arguments: Vec::new(),
    });
    let (Value::Packed(a), Value::Packed(b)) = (&valid, &invalid) else {
        unreachable!()
    };
    let (Value::Seq(a), Value::Seq(b)) = (a.value(), b.value()) else {
        unreachable!()
    };
    assert!(Rc::ptr_eq(a, b));
    let mut trace = preflight_trace(&code.0.program, &machine);
    let fresh = || Rc::new(RunMeter::new(RunLimits::default()));
    assert!(trace.preflight_stored(&invalid, &fresh()).is_err());
    assert!(trace.preflight_values.is_empty());
    trace.preflight_stored(&valid, &fresh()).unwrap();
    assert!(trace.preflight_stored(&invalid, &fresh()).is_err());
    assert!(trace.preflight_stored(&invalid, &fresh()).is_err());
    assert_eq!(trace.preflight_values.len(), 1);
}

#[test]
fn stored_preflight_memo_separates_expected_types() {
    let code = Executable::check_source(
        "()",
        crate::decl::Declarations::new(),
        Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let machine = Machine::new(None);
    let stored = Value::seq(vec![Value::Unit; 10]);
    let array = |element| hir::Type::Array {
        element: Box::new(element),
        length: Box::new(hir::Type::Number(10.into())),
    };
    let valid = array(hir::Type::Unit);
    let invalid = array(hir::Type::Tuple(vec![hir::Type::Unit]));
    let mut trace = preflight_trace(&code.0.program, &machine);
    let fresh = || Rc::new(RunMeter::new(RunLimits::default()));
    assert!(trace
        .retain_stored_roots(&stored, &invalid, &fresh())
        .is_err());
    assert!(trace.stored_roots.is_empty());
    trace
        .retain_stored_roots(&stored, &valid, &fresh())
        .unwrap();
    trace
        .retain_stored_roots(&stored, &valid, &fresh())
        .unwrap();
    assert!(trace
        .retain_stored_roots(&stored, &invalid, &fresh())
        .is_err());
    assert_eq!(trace.stored_roots.len(), 1);
}

#[test]
fn stored_preflight_memo_revalidates_replaced_value_in_next_proof() {
    use crate::value::resource::{Descriptor, ResourceDomain, ResourceType};
    let code = Executable::check_source(
        "()",
        crate::decl::Declarations::new(),
        Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let machine = Machine::new(None);
    let stale = ResourceType(Rc::new(Descriptor {
        root: Forest(vec![hir::Type::Meaning {
            index: 0,
            arguments: Vec::new(),
        }]),
        stamps: vec![Rc::new(())],
    }));
    let mut stored = Value::seq(vec![Value::Unit; 100]);
    let address = core::ptr::from_ref(&stored);
    let expected = hir::Type::Array {
        element: Box::new(hir::Type::Unit),
        length: Box::new(hir::Type::Number(100.into())),
    };
    let fresh = || Rc::new(RunMeter::new(RunLimits::default()));
    {
        let mut first = preflight_trace(&code.0.program, &machine);
        first
            .retain_stored_roots(&stored, &expected, &fresh())
            .unwrap();
        assert!(first
            .preflight_source(
                ValueSource::Value(&stored),
                &code.0.program,
                &[],
                &fresh()
            )
            .unwrap());
    }
    let mut parts = vec![Value::Unit; 99];
    parts.push(ResourceDomain::new().issue(&stale, Rc::from(&b"late"[..])));
    stored = Value::seq(parts);
    assert_eq!(core::ptr::from_ref(&stored), address);
    let mut second = preflight_trace(&code.0.program, &machine);
    assert!(second
        .retain_stored_roots(&stored, &expected, &fresh())
        .is_err());
    assert!(second.stored_roots.is_empty());
    assert!(
        second
            .preflight_source(
                ValueSource::Value(&stored),
                &code.0.program,
                &[],
                &fresh()
            )
            .is_err(),
        "a stale resource only in the last element must be visited again"
    );
    assert!(second.preflight_values.is_empty());
    assert_eq!(machine.charged(), 0);
}

#[test]
fn entered_root_written_rows_keep_the_input_contract_exclusion() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub type Positive: Integer where self > 0\npub type M { pub n: Integer }\nimpl M { op: ((Positive -> Integer) -> Integer) -> (self: Self) -> Integer }").unwrap();
    let (machine, values, _) = stored_callback_fixture(
        "use host\nget_op = m => m.op\nguarded = get_op (host.M 7)\n(guarded, 7, \"s\")",
        &declarations,
    );
    let program = machine.program().unwrap();
    let Value::Function(guarded) = &values[0] else {
        panic!("guarded callable")
    };
    assert!(program.receiver_contexts[guarded.body]
        .as_ref()
        .is_some_and(|context| context.input_contract.is_some()));
    assert!(!guarded.guards.is_empty());
    let mut trace = preflight_trace(program, &machine);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let context = trace
        .insert(
            guarded.body,
            Rc::new(Forest::default()),
            None,
            Vec::new(),
            &meter,
        )
        .unwrap();
    trace.enter(context, EnteredBy::Root, &meter).unwrap();
    assert!(trace.enter_row(program, trace.contexts[context].entered_by.is_some(), guarded.body, Forest::default(), &meter).unwrap().is_none(),
        "Root entry cannot manufacture the input-contract guards a written walk does not attach");
}

#[test]
fn root_entry_does_not_grant_main_store_or_input_privileges() {
    let mut source = crate::admission::CheckedSession::new(
        crate::decl::Declarations::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(report)) =
        source.line("saved = 7\nf: () -> () = u => u\nf")
    else {
        panic!("entry")
    };
    let code = report.executable().unwrap();
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admission::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &meter)
    .unwrap();
    let main = trace
        .contexts
        .iter()
        .position(|context| {
            context.body == program.main
                && context.entered_by == Some(EnteredBy::Run)
        })
        .unwrap();
    let saved = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "saved")
        .unwrap();
    assert!(trace
        .stored_by_main(program, saved, &meter)
        .unwrap()
        .is_some());
    // Even at main's body, Root proves code without promising main ran.
    trace.contexts[main].entered_by = Some(EnteredBy::Root);
    assert!(trace
        .stored_by_main(program, saved, &meter)
        .unwrap()
        .is_none());
    let input = Value::Unit;
    trace.input = Some(&input);
    trace.input_complete = false;
    assert!(!trace
        .apply_input(program, &references, main, &meter)
        .unwrap());
    assert!(trace.applied.is_empty());
}

#[test]
fn ordinary_retained_root_enters_and_proves_its_written_walk() {
    use crate::admission::machine::{
        prepare_program, run_installed, ReferenceOrigins,
    };
    let mut source = crate::admission::CheckedSession::new(
        crate::decl::Declarations::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let mut owners = Vec::new();
    let mut catalog = None;
    for text in [
        "type P: Show { n: Integer }",
        "g: () -> String = u => (P 1).show",
        "fs = [g, g]",
        "impl P: Show { show = self => \"written\" }",
    ] {
        let Outcome::Done(Ok(report)) = source.line(text) else {
            panic!("prefix")
        };
        let code = report.executable().unwrap();
        let prepared = prepare_program(
            &machine,
            code,
            &owners,
            catalog.as_ref(),
            catalog.is_none(),
            &meter,
        )
        .unwrap();
        let (_, next_owners, _lease) =
            prepared.finish(&[], &meter).unwrap().install(&mut machine);
        assert!(matches!(run_installed(&mut machine), Outcome::Done(Ok(_))));
        owners = next_owners;
        catalog = Some(Rc::clone(&code.0.catalog));
    }
    let Outcome::Done(Ok(report)) = source.line("fs.fold \"\" (n f => f ())")
    else {
        panic!("fold")
    };
    let code = report.executable().unwrap();
    let prepared = prepare_program(
        &machine,
        code,
        &owners,
        catalog.as_ref(),
        false,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let roots = InputRoots {
        callables: Vec::new(),
    };
    let trace = roots
        .calls_prepared(&prepared, &references, &machine, &meter)
        .unwrap();
    let root = *trace
        .roots
        .iter()
        .find(|&&root| trace.contexts[root].entered_by == Some(EnteredBy::Root))
        .expect("retained collection root has proof entry");
    let walk = trace
        .calls
        .iter()
        .find(|call| {
            call.context == root
                && matches!(
                    program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {
                        callee: crate::mir::Callee::Derived {
                            kind: Derived::Show,
                            ..
                        },
                        ..
                    }
                )
        })
        .unwrap();
    assert!(walk.complete && !walk.targets.is_empty());
    for &target in &walk.targets {
        assert!(matches!(
            trace.contexts[target].entered_by,
            Some(EnteredBy::Call(_))
        ));
        assert!(trace.contexts[target].returned_complete);
    }
    assert!(trace.first_incomplete(program, &meter).unwrap().is_none());
}

#[test]
fn ordinary_retained_root_cannot_hide_an_unbound_written_body() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub sentinel: Integer -> Integer")
        .unwrap();
    let interface = crate::infer::catalog::Interface::check(
        &declarations,
        &[],
        Limits::default(),
    )
    .unwrap();
    let profile = Rc::new(
        crate::admission::Profile::<(), crate::embed::Reply>::new(
            interface,
            Vec::new(),
            crate::admission::ProfileLimits::default(),
        )
        .unwrap(),
    );
    let mut source = crate::admission::CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = crate::admission::CheckedMachine::new(profile, None);
    for text in [
        "use host",
        "type P: Show { n: Integer }",
        "g: () -> String = u => (P 1).show",
        "fs = [g, g]",
        "impl P: Show { show = self => show (host.sentinel self.n) }",
    ] {
        let Outcome::Done(Ok(report)) = source.line(text) else {
            panic!("prefix")
        };
        assert!(matches!(
            machine.run(report.executable().unwrap(), RunLimits::default()),
            Ok(Outcome::Done(Ok(_)))
        ));
    }
    let Outcome::Done(Ok(report)) = source.line("fs.fold \"\" (n f => f ())")
    else {
        panic!("fold")
    };
    let fuel = machine.charged();
    assert!(matches!(
        machine.run(report.executable().unwrap(), RunLimits::default()),
        Err(RunError::MissingMember { .. })
    ));
    assert_eq!(machine.charged(), fuel);
    assert!(machine.dispatch(&mut (), RunLimits::default()).is_err());
}

#[test]
fn actual_call_edges_activate_existing_contexts_without_reentering_retained_code(
) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub echo: Integer -> Integer")
        .unwrap();
    let mut source = crate::admission::producer::CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(report) = source.line("use host\nleaf: Integer -> Integer = value => host.echo value\nrelay: Integer -> Integer = value => leaf value\n(relay, (relay 7))") else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.executable().unwrap();
    let machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        code,
        &[],
        None,
        true,
        &setup,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admission::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &setup,
    )
    .unwrap();
    let roots = InputRoots {
        callables: Vec::new(),
    };
    let mut trace = roots
        .calls_prepared(&prepared, &references, &machine, &setup)
        .unwrap();
    let relay = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "relay")
        .unwrap();
    let body = program.definitions[relay].unwrap();
    let call = trace
        .calls
        .iter()
        .position(|call| call.site.0 == body && !call.targets.is_empty())
        .expect("original relay calls the leaf body");
    let relay = trace.calls[call].context;
    assert!(trace.contexts[relay].entered_by.is_some());
    let leaf = trace.calls[call].targets[0];
    assert!(
        trace.calls.iter().any(|call| call.context == leaf
            && matches!(
                program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {
                    callee: crate::mir::Callee::Host(_),
                    ..
                }
            )),
        "the recorded downstream body owns the actual Host obligation"
    );
    // Withhold only activation, preserving the complete, canonical retained
    // graph. A newly entering edge must not need a new Context to propagate.
    trace.contexts[leaf].entered_by = None;
    let count = trace.contexts.len();
    let proof = Rc::new(RunMeter::new(RunLimits::default()));
    assert!(trace.enter_call_targets(call, &proof).unwrap());
    assert_eq!(trace.contexts[leaf].entered_by, Some(EnteredBy::Call(call)));
    assert!(!trace.enter_call_targets(call, &proof).unwrap());
    assert_eq!(trace.contexts.len(), count);
    assert!(trace
        .calls
        .iter()
        .filter(|call| call.context == leaf)
        .all(|call| trace.contexts[call.context].entered_by.is_some()));
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

#[test]
fn typed_input_roots_preserve_domain_precedence_aliases_and_quotas() {
    let executable = Executable::check_source(
        "identity = x => x\n(identity 7, identity \"s\", identity)",
        crate::decl::Declarations::new(),
        Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let code = &executable.0;
    let mut machine = Machine::new(None);
    let Outcome::Done(Ok(Value::Tuple(result))) = machine.run(&code.program)
    else {
        panic!("original generic closure and primitive uses")
    };
    assert!(matches!(result[0], Value::Int(7)));
    assert!(matches!(&result[1],Value::Text(text) if text.as_str()=="s"));
    let function = result[2].clone();
    let Value::Function(closure) = &function else {
        panic!("function result")
    };
    let tables = code.program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let callable = |index| hir::Type::Function {
        parameter: Box::new(hir::Type::Meaning {
            index,
            arguments: Vec::new(),
        }),
        result: Box::new(hir::Type::Meaning {
            index,
            arguments: Vec::new(),
        }),
    };
    let expected = hir::Type::Tuple(vec![
        callable(prelude.integer.unwrap()),
        callable(prelude.string.unwrap()),
    ]);
    let input = Value::Tuple(Rc::new(vec![function.clone(), function.clone()]));
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let roots =
        InputRoots::collect(&input, &expected, &tables, &prelude, &meter)
            .unwrap();
    assert_eq!(
        roots.callables.len(),
        2,
        "one alias at two actual callable types"
    );
    for root in &roots.callables {
        let Value::Function(actual) = root.value else {
            panic!("typed callable root")
        };
        assert!(
            Rc::ptr_eq(actual, closure),
            "collection preserves original closure identity"
        );
    }
    assert!(
        matches!(&roots.callables[0].expected.as_ref().unwrap().0[0],hir::Type::Function {parameter,..} if matches!(parameter.as_ref(),hir::Type::Meaning {index,..} if Some(*index)==prelude.string))
    );
    assert!(
        matches!(&roots.callables[1].expected.as_ref().unwrap().0[0],hir::Type::Function {parameter,..} if matches!(parameter.as_ref(),hir::Type::Meaning {index,..} if Some(*index)==prelude.integer))
    );
    let used = meter.charges();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    InputRoots::collect(
        &input,
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(exact)),
    )
    .unwrap();
    for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
        let mut limits = exact;
        match bound {
            RunBound::Nodes => limits.nodes -= 1,
            RunBound::Edges => limits.edges -= 1,
            RunBound::Work => limits.work -= 1,
            RunBound::Members => unreachable!(),
        }
        assert!(
            matches!(InputRoots::collect(&input,&expected,&tables,&prelude,&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
        );
    }
    let malformed = Value::Function(Rc::new(Closure {
        body: usize::MAX,
        captures: Vec::new(),
        meanings: Vec::new(),
        filled: Vec::new(),
        guards: Vec::new(),
    }));
    let input = Value::Tuple(Rc::new(vec![Value::Int(7), malformed]));
    let expected = hir::Type::Tuple(vec![
        hir::Type::Unit,
        callable(prelude.integer.unwrap()),
    ]);
    assert!(matches!(InputRoots::collect(&input,&expected,&tables,&prelude,&Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InputMismatch {..})),"a collected malformed function cannot outrank the later domain mismatch");
    let opaque = InputRoots::collect(
        &input,
        &hir::Type::Parameter(0),
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    assert_eq!(
        opaque.callables.len(),
        1,
        "transparent Core function is still an actual reference root"
    );
    assert!(
        opaque.callables[0].expected.is_none(),
        "opaque data shape does not invent typed callback evidence"
    );
    for malformed in [
        Value::Record(Rc::new(crate::value::Record {
            meaning: usize::MAX,
            constructor: 0,
            fields: Vec::new(),
        })),
        Value::Meaning(Rc::new(crate::hir::owned::Meaning::new(
            hir::Type::Session(usize::MAX),
        ))),
        Value::Meaning(Rc::new(crate::hir::owned::Meaning::new(
            hir::Type::Meaning {
                index: prelude.integer.unwrap(),
                arguments: vec![hir::Type::Unit],
            },
        ))),
    ] {
        assert!(
            matches!(
                InputRoots::collect(
                    &malformed,
                    &hir::Type::Unit,
                    &tables,
                    &prelude,
                    &Rc::new(RunMeter::new(RunLimits::default()))
                ),
                Err(RunError::InputMismatch { .. })
            ),
            "domain mismatch precedes actual opaque reference validation"
        );
        assert!(matches!(
            InputRoots::collect(
                &malformed,
                &hir::Type::Parameter(0),
                &tables,
                &prelude,
                &Rc::new(RunMeter::new(RunLimits::default()))
            ),
            Err(RunError::InvalidInputReference { .. })
        ));
    }
    let nested = Value::Function(Rc::new(Closure {
        body: usize::MAX,
        captures: vec![function.clone()],
        meanings: Vec::new(),
        filled: vec![function.clone()],
        guards: Vec::new(),
    }));
    let opaque = Value::Tuple(Rc::new(vec![Value::F64(f64::NAN), nested]));
    let opaque = InputRoots::collect(
        &opaque,
        &hir::Type::Parameter(0),
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    assert_eq!(
        opaque.callables.len(),
        2,
        "captures and filled aliases share the actual-value traversal"
    );
    assert!(opaque.callables.iter().all(|root| root.expected.is_none()));
}

#[test]
fn capture_parts_require_actual_values_to_match_projected_places() {
    let module = crate::parse::parse(crate::lex::lex(
        "make = x => { y => (x,y) }\n(make 7, \"s\")",
    ))
    .unwrap();
    let unit = crate::check::check(
        &module,
        &crate::decl::Declarations::new(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let compiled = crate::compile::admission::compile(
        &unit,
        Rc::new(RunMeter::new(RunLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    let mut machine = Machine::new(None);
    let mut shapes = Vec::new();
    let outcome = crate::vm::retained::evaluate_prepared(
        &mut machine,
        &compiled.program,
        |_, program, mapping| {
            shapes.resize_with(program.bodies.len(), || None);
            for (original, physical) in mapping.iter().enumerate() {
                if let Some(physical) = physical {
                    shapes[*physical] =
                        Some(Rc::clone(&compiled.shapes[original]));
                }
            }
            Ok::<_, crate::admission::PrepareError>(())
        },
    )
    .unwrap();
    let Outcome::Done(Ok(Value::Tuple(result))) = outcome else {
        panic!("genuine returned capture")
    };
    let Value::Function(closure) = &result[0] else {
        panic!("returned function")
    };
    assert!(matches!(closure.captures.as_slice(), [Value::Int(7)]));
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let scalar = |index| hir::Type::Meaning {
        index,
        arguments: Vec::new(),
    };
    let expected = hir::Type::Function {
        parameter: Box::new(scalar(prelude.string.unwrap())),
        result: Box::new(hir::Type::Tuple(vec![
            scalar(prelude.integer.unwrap()),
            scalar(prelude.string.unwrap()),
        ])),
    };
    let mut valid = InputRoots::collect(
        &result[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    drop(tables);
    let fuel = machine.charged();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    valid
        .closure_parts(program, &shapes, &prelude, &meter)
        .unwrap();
    assert!(valid.callables.iter().all(|root| root.meanings.is_some()));
    let used = meter.charges();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    for bound in [
        None,
        Some(RunBound::Nodes),
        Some(RunBound::Edges),
        Some(RunBound::Work),
    ] {
        let mut limits = exact;
        match bound {
            Some(RunBound::Nodes) => limits.nodes -= 1,
            Some(RunBound::Edges) => limits.edges -= 1,
            Some(RunBound::Work) => limits.work -= 1,
            _ => (),
        }
        let mut roots = InputRoots::collect(
            &result[0],
            &expected,
            &program.tables.borrow(),
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let outcome = roots.closure_parts(
            program,
            &shapes,
            &prelude,
            &Rc::new(RunMeter::new(limits)),
        );
        if let Some(bound) = bound {
            assert!(
                matches!(outcome,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
            );
        } else {
            outcome.unwrap();
        }
        assert_eq!(
            machine.charged(),
            fuel,
            "pure capture traversal never charges original VM fuel"
        );
        assert!(matches!(closure.captures.as_slice(), [Value::Int(7)]));
    }
    let mut forged = closure.as_ref().clone();
    forged.captures[0] = result[1].clone();
    let forged = Value::Function(Rc::new(forged));
    let mut roots = InputRoots::collect(
        &forged,
        &expected,
        &program.tables.borrow(),
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    assert!(
        matches!(
            roots.closure_parts(
                program,
                &shapes,
                &prelude,
                &Rc::new(RunMeter::new(RunLimits::default()))
            ),
            Err(RunError::InvalidInputReference { .. })
        ),
        "matching callable syntax cannot certify a wrong actual capture"
    );
    assert!(roots.callables.iter().all(|root| root.meanings.is_none()));
    assert!(
        matches!(closure.captures.as_slice(), [Value::Int(7)]),
        "original surviving closure stays healthy"
    );
}
