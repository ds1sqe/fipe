use super::super::proof::ProvedCalls;
use super::super::*;
use super::support::{checked, meter};
use crate::admit::producer::CheckedSession;
use crate::admit::{Limits, OfferLimits, ProducerLimits};
use crate::embed::Outcome;

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn native_empty_default_output_has_actual_binding_and_no_mapper_entry() {
    use super::super::super::offers::{Offer, Transport};
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub echo: Integer -> Integer")
        .unwrap();
    let checked_declarations =
        crate::infer::catalog::CheckedDeclarations::check(
            &declarations,
            &[],
            Limits::default(),
        )
        .unwrap();
    let selector = checked_declarations
        .members()
        .iter()
        .position(|source| source.member.name == "echo")
        .unwrap();
    let offers = Rc::new(
        Offers::new(
            checked_declarations.clone(),
            Vec::from([Offer::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Scalar,
                |(): &mut (), _| (),
            )]),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let absent = Rc::new(
        Offers::new(
            checked_declarations,
            Vec::<Offer<'_, (), ()>>::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let owner = CheckedMachine::new(offers, None);
    let missing = CheckedMachine::new(absent, None);
    let mut producer = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let report = checked(&mut producer,
        "use host\nmapper: Integer -> Integer = value => host.echo value\ninput: Vec<Integer> = Vec.default\ninput | map mapper");
    let code = report.executable().unwrap();
    let mut control = crate::vm::Machine::new(None);
    assert!(
        matches!(control.run(&code.0.program), Outcome::Done(Ok(Value::Seq(values))) if values.is_empty()),
        "original native empty default and Map invoke no mapper or Host"
    );
    let proof = meter();
    let prepared = owner.prepare_code(code, &proof).unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &proof,
    )
    .unwrap();
    let trace = super::super::super::graph::InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &owner.machine, &proof)
    .unwrap();
    let default = trace
        .calls
        .iter()
        .find_map(|call| {
            let crate::mir::Terminator::Call {
                callee: crate::mir::Callee::Native(index),
                ..
            } = program.bodies[call.site.0].blocks[call.site.1].terminator
            else {
                return None;
            };
            crate::admit::machine::native_default(program, index, &proof)
                .unwrap()
                .then_some((call, index))
        })
        .expect(
            "the source emits an authenticated actual Native::Default Call",
        );
    assert!(default.0.shape.parameters().is_empty());
    assert!(
        matches!(default.0.shape.result(), crate::hir::Type::Meaning {index, arguments}
        if Some(*index) == prepared.prelude().vec && matches!(arguments.as_slice(),
            [crate::hir::Type::Meaning {index, arguments}] if Some(*index) == prepared.prelude().integer && arguments.is_empty()))
    );
    let map = trace
        .calls
        .iter()
        .find_map(|call| {
            match program.bodies[call.site.0].blocks[call.site.1].terminator {
                crate::mir::Terminator::Call {
                    callee: crate::mir::Callee::Native(index),
                    ..
                } if program.tables.borrow().declarations[index].label
                    == "map" =>
                {
                    Some((call, index))
                }
                _ => None,
            }
        })
        .unwrap();
    let mapper = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "mapper")
        .unwrap();
    let mapper = program.definitions[mapper].unwrap();
    assert!(trace.contexts.iter().any(|context| context.body == mapper));
    assert!(trace
        .contexts
        .iter()
        .filter(|context| context.body == mapper)
        .all(|context| context.entered_by.is_none()));
    let proved_calls =
        CheckedMachine::prove_calls(&owner.offers, &prepared, &trace, &proof)
            .unwrap();
    assert!(
        proved_calls.natives.contains(&default.1)
            && proved_calls.natives.contains(&map.1)
    );
    assert_eq!(proved_calls.hosts.len(), 1);
    assert!(proved_calls.deferred.is_empty());
    assert!(matches!(CheckedMachine::prove_calls(&missing.offers, &prepared, &trace, &meter()), Err(RunError::MissingMember {..})),
        "empty execution does not erase the retained mapper's actual binding requirement");
    assert!(
        default.0.complete && map.0.complete,
        "known native default output makes the empty Map ready"
    );
    assert!(owner.machine.program().is_none());
    assert_eq!(owner.machine.charged(), 0);
}

#[test]
fn expanded_record_default_binds_its_actual_literal_native_child() {
    let mut producer = CheckedSession::new(
        crate::decl::Declarations::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let report = checked(
        &mut producer,
        "type Holder: Default { value: Vec<Integer> }\nHolder.default",
    );
    let code = report.executable().unwrap();
    let mut control = crate::vm::Machine::new(None);
    assert!(
        matches!(control.run(&code.0.program), Outcome::Done(Ok(Value::Record(value)))
            if matches!(value.fields.as_slice(), [Value::Seq(values)] if values.is_empty()))
    );
    let offers = Rc::new(
        Offers::new(
            (*code.0.catalog.checked_declarations).clone(),
            Vec::<super::super::super::offers::Offer<'_, (), ()>>::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let mut owner = CheckedMachine::new(offers, None);
    let proof = meter();
    let prepared = owner.prepare_code(code, &proof).unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &proof,
    )
    .unwrap();
    let trace = super::super::super::graph::InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &owner.machine, &proof)
    .unwrap();
    let holder = program
        .tables
        .borrow()
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Holder")
        .unwrap();
    assert!(program.bodies.iter().flat_map(|body| &body.blocks).flat_map(|block| &block.statements)
        .any(|statement| matches!(statement, crate::mir::Statement::Assign(_, crate::mir::Rvalue::Construct {meaning, ..}) if *meaning == holder)),
        "the original checker expands the record default into its actual constructor");
    let (call_index, call, declaration) = trace.calls.iter().enumerate().find_map(|(index, call)| {
        let crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(declaration), ..} =
            program.bodies[call.site.0].blocks[call.site.1].terminator else {return None;};
        crate::admit::machine::native_default(program, declaration, &proof).unwrap()
            .then_some((index, call, declaration))
    }).expect("the expanded record default emits its literal Native Default child");
    assert_eq!(trace.default_intrinsic(call_index, &proof).unwrap(), None,
        "a literal child uses its body catalog rather than a synthetic selected-row owner");
    assert!(call.complete);
    assert!(trace.contexts.iter().all(|context| !matches!(context.entered_by,
        Some(super::super::super::graph::EnteredBy::Call(index)) if index == call_index)));
    assert!(crate::admit::machine::native_default(
        program,
        declaration,
        &proof
    )
    .unwrap());
    let ProvedCalls {
        natives,
        deferred,
        hosts,
    } = CheckedMachine::prove_calls(&owner.offers, &prepared, &trace, &proof)
        .unwrap();
    assert!(hosts.is_empty() && deferred.is_empty());
    assert!(
        natives.contains(&declaration),
        "the literal declaration is installed rather than only classified"
    );
    drop(deferred);
    drop(trace);
    assert!(owner.machine.program().is_none());
    assert_eq!(owner.machine.charged(), 0);
    let ready = prepared.finish(&natives, &meter()).unwrap();
    let (_program, bodies, code) = ready.install(&mut owner.machine);
    owner.installed =
        Some(Installed::bare(code, bodies, Rc::clone(&owner.offers)));
    assert!(
        matches!(crate::admit::machine::run_installed(&mut owner.machine),
        Outcome::Done(Ok(Value::Record(value)))
            if matches!(value.fields.as_slice(), [Value::Seq(values)] if values.is_empty()))
    );
    assert_eq!(owner.machine.charged(), control.charged());
}

#[test]
fn native_empty_default_rejects_a_custom_incompatible_result_schema() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.prelude =
        crate::decl::Namespace::parse("prelude", "pub default: ()").unwrap();
    let mut producer = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let report = checked(&mut producer, "default");
    let code = report.executable().unwrap();
    let offers = Rc::new(
        Offers::new(
            (*code.0.catalog.checked_declarations).clone(),
            Vec::<super::super::super::offers::Offer<'_, (), ()>>::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let owner = CheckedMachine::new(offers, None);
    let proof = meter();
    let prepared = owner.prepare_code(code, &proof).unwrap();
    let program = prepared.program();
    let declaration = program.bodies.iter().flat_map(|body| &body.blocks).find_map(|block| {
        let crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..} = block.terminator
            else {return None;};
        crate::admit::machine::native_default(program, index, &proof).unwrap().then_some(index)
    }).expect("custom declaration still selects the original empty-sequence opcode");
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &proof,
    )
    .unwrap();
    let result = super::super::super::graph::InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &owner.machine, &proof);
    assert!(
        matches!(result, Err(RunError::IncompatibleIntrinsic {declaration: actual, ..}) if actual == declaration),
        "a recognized label cannot certify an empty Seq as Unit"
    );
    assert!(owner.machine.program().is_none());
    assert_eq!(owner.machine.charged(), 0);
}
