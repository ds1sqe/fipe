use super::catalog::Space;
use super::checked_session::{CheckedReport, CheckedSession};
use super::code::Code;
use super::preparation::CompileContext;
use super::*;
use crate::check;
use crate::check::Preparation;
use crate::embed::{Outcome, Reply, Request};
use crate::hir;
use crate::{
    admit::{Limits, ProducerLimits, RunLimits},
    value::{resource::Values, Value},
    vm::Machine,
};

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn stored_closure_identity_initializer_and_original_fuel_survive_checked_witnesses(
) {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub tick: () -> Integer").unwrap();
    let mut checked = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(report))=checked.line("cached = { ignored = tick ()\n x => x }\n(cached, cached, cached 7, cached \"s\")") else {panic!("source")};
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = &report.executable().unwrap().0;
    let run = |guarded: bool, budget: Option<u64>| {
        let mut machine = Machine::new(budget);
        let mut outcome = if guarded {
            let context = CompileContext::new(
                Rc::clone(&checked.owner),
                Rc::new(RunMeter::new(ProducerLimits::default())),
                Limits::default(),
            );
            crate::vm::retained::evaluate_prepared(
                &mut machine,
                &code.program,
                |machine, program, mapping| {
                    crate::vm::retained::install_shapes(
                        machine,
                        program,
                        mapping,
                        &code.shapes,
                        context.meter(),
                    )?;
                    context.install(
                        machine,
                        program,
                        checked.source.admission_declarations(),
                        checked.source.admission_sources(),
                    )?;
                    crate::vm::retained::install_meter(
                        machine,
                        Rc::new(RunMeter::new(RunLimits::default())),
                    );
                    Ok::<_, crate::admit::PrepareError>(())
                },
            )
            .unwrap()
        } else {
            machine.run(&code.program)
        };
        let mut ticks = 0;
        loop {
            match outcome {
                Outcome::Request(Request::Call {
                    arguments,
                    environment,
                    ..
                }) => {
                    assert_eq!(arguments, [Value::Unit]);
                    assert!(environment.is_empty());
                    ticks += 1;
                    drop(Values(arguments));
                    outcome = machine
                        .reply(&code.program, Reply::Value(Ok(Value::Int(0))));
                }
                Outcome::Done(result) => {
                    return (result, machine.charged(), ticks)
                }
                Outcome::Request(_) => panic!("only genuine tick"),
            }
        }
    };
    let (ordinary, fuel, ticks) = run(false, None);
    assert_eq!(ticks, 1, "stored initializer runs once");
    let validate = |value: Value| {
        let Value::Tuple(parts) = &value else {
            panic!("known result")
        };
        let (Value::Function(first), Value::Function(second)) =
            (&parts[0], &parts[1])
        else {
            panic!("shared closure")
        };
        assert!(
            Rc::ptr_eq(first, second),
            "metadata must not recreate the stored function"
        );
        assert_eq!(parts[2], Value::Int(7));
        assert_eq!(parts[3], Value::text("s"));
        Values::drain(value);
    };
    validate(ordinary.unwrap());
    for guarded in [false, true] {
        for budget in [None, Some(fuel)] {
            let (result, charged, ticks) = run(guarded, budget);
            validate(result.unwrap());
            assert_eq!(charged, fuel);
            assert_eq!(ticks, 1);
        }
        for budget in [0, fuel - 1] {
            let (result, charged, ticks) = run(guarded, Some(budget));
            assert!(matches!(
                result,
                Err(crate::vm::Fault {
                    reason: crate::value::Reason::Budget,
                    ..
                })
            ));
            assert_eq!(charged, budget);
            let (ordinary, ordinary_charged, ordinary_ticks) =
                run(false, Some(budget));
            assert!(matches!(
                ordinary,
                Err(crate::vm::Fault {
                    reason: crate::value::Reason::Budget,
                    ..
                })
            ));
            assert_eq!(charged, ordinary_charged);
            assert_eq!(ticks, ordinary_ticks);
        }
    }
}

#[test]
fn actual_captured_partial_returned_and_native_callback_with_types_survive_erasure(
) {
    for (case,source,expected,roots) in [
        (0,"make = x => { y z => with marker (x, y, z) { inspect () } }\nf = make 7\np = f \"s\"\n(p True, (make 8) \"t\" False)","(42, 42)",2),
        (1,"use_value = x => with marker x { inspect () }\n(map use_value [7,8], map use_value [\"s\",\"t\"])","([42, 42], [42, 42])",4),
        (2,"make = x => { y => with marker (x, y) { inspect () } }\nmap (make 7) [\"s\",\"t\"]","[42, 42]",2),
        (3,"make = x => { _ => with marker x { inspect () } }\nfs = map make [7,8]\nmap (f => f ()) fs","[42, 42]",2),
        (4,"type Token<T> { unit: () }\nx: Token<Integer> = Token ()\ny: Token<String> = Token ()\nuse_value = x => with marker x { inspect () }\n(use_value x, use_value y)","(42, 42)",2),
        (6,"(Just 7).then (x => with marker x { n = inspect ()\nJust n })","Just 42",1),
        (7,"fold 0 (acc x => with marker (acc, x) { inspect () }) [1,2]","42",2),
        (8,"filter (x => with marker x { n = inspect ()\nn == 42 }) [7,8]","[7, 8]",2),
        (9,"[7,8] | sort --by (x => with marker x { inspect () })","[7, 8]",2),
    ] {callback_source(case,source,expected,roots);}
}

#[test]
fn local_annotation_keeps_its_fresh_phantom_read_distinct_from_owner() {
    callback_source(10,"type W<T> { unit: () }\nimpl W<a> { probe: () -> Integer = _ => { token: W<a> = W ()\nwith marker token { inspect () } }, call: Self -> Integer = self => Self.probe () }\nx: W<Integer> = W ()\ny: W<String> = W ()\n(x.call, y.call)","(42, 42)",2);
}

#[test]
fn direct_owner_instantiation_survives_a_receiverless_call() {
    callback_source(5,"type W<T> { unit: () }\nimpl W<a> { probe: () -> Integer = _ => with marker (W<a> ()) { inspect () }, call: Self -> Integer = self => Self.probe () }\nx: W<Integer> = W ()\ny: W<String> = W ()\n(x.call, y.call)","(42, 42)",2);
}

#[test]
fn local_phantom_annotation_quantifies_its_own_fresh_read() {
    let source="type W<T> { unit: () }\nimpl W<a> { probe: () -> Integer = _ => { token: W<a> = W ()\nwith marker token { inspect () } }, call: Self -> Integer = self => Self.probe () }\nx: W<Integer> = W ()\ny: W<String> = W ()\n(x.call, y.call)";
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub inspect: () -> Integer").unwrap();
    let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
    let resolved =
        crate::resolve::resolve(&module, &declarations, &[]).unwrap();
    let (typed, errors) =
        crate::infer::infer_partial(&module, &resolved, &declarations, &[]);
    assert!(errors.is_empty(), "{errors:?}");
    let (_,scheme)=typed.bindings().find(|(id,_)|matches!(&module.expressions[id.0].kind,crate::ast::ExprKind::Bind {pattern,..} if matches!(&module.patterns[pattern.0].kind,crate::ast::PatternKind::Name(name) if name.segments.as_slice()==["token"])) ).expect("original token binding");
    assert_eq!(
        scheme.variables.len(),
        1,
        "the local annotation quantifies its a"
    );
    let crate::types::Type::Named { arguments, .. } = &scheme.ty else {
        panic!("W scheme")
    };
    assert_eq!(
        arguments.as_slice(),
        [crate::types::Type::Var(scheme.variables[0])]
    );
    let read=module.expressions.iter().enumerate().find_map(|(index,expression)|matches!(&expression.kind,crate::ast::ExprKind::Name(name) if name.segments.as_slice()==["token"]).then_some(crate::ast::ExprId(index))).unwrap();
    let crate::types::Type::Named { arguments, .. } = typed.expr(read).unwrap()
    else {
        panic!("W read")
    };
    // The read instantiates the local scheme, not the impl owner; its
    // fresh variable is phantom only, so the line settles it to Unit.
    assert_eq!(arguments.as_slice(), [crate::types::Type::Unit]);
    let span = module.expressions[read.0].span;
    assert_eq!(
        typed.meaning_arguments[&(span.start, span.end)].as_slice(),
        arguments.as_slice()
    );
}

const WRITTEN_ROW:&str="type Token<T>: Eq { unit: () }\nimpl Token<a>: Eq { eq = other self => with marker (Token<a> ()) { ignored = inspect ()\nTrue } }\nsame = a b => a == b\nx: Token<Integer> = Token ()\ny: Token<Integer> = Token ()\ns: Token<String> = Token ()\nt: Token<String> = Token ()\n(same x y, same s t)";

#[test]
fn written_generic_row_keeps_original_binders_at_real_callbacks() {
    callback_source(11, WRITTEN_ROW, "(True, True)", 2);
}

fn row_record(code: &Code, label: &str) -> hir::Instantiation {
    let tables = code.catalog.tables.borrow();
    let record=tables.instantiations.iter().find(|record|record.row.is_some_and(|(member,row)|matches!(&tables.dispatch[member].rows[row].receiver,hir::Type::Meaning {index,..} if tables.meanings[*index].label==label))).expect("original generic row evidence").clone();
    let (member, row) = record.row.unwrap();
    let hir::InstantiationTarget::Definition(index) = record.target else {
        panic!("written row definition")
    };
    assert!(
        matches!(tables.nodes[record.node].kind,hir::Kind::Definition {index:actual,..} if actual==index)
    );
    assert!(
        matches!(tables.dispatch[member].rows[row].target,hir::Implementation::Definition {index:actual,..} if actual==index)
    );
    assert_eq!(
        record.bindings.parameters,
        tables.definitions[index].parameters
    );
    assert_eq!(record.bindings.parameters.len(), 1);
    let hir::Type::Meaning { arguments, .. } =
        &tables.dispatch[member].rows[row].receiver
    else {
        unreachable!()
    };
    assert_eq!(
        record.bindings.arguments.0.as_slice(),
        arguments.as_slice(),
        "actual row receiver binder, not a label-based reconstruction"
    );
    record
}

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn row_evidence_withdraw_reuse_and_limit_rollback_keep_original_snapshots() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub inspect: () -> Integer").unwrap();
    let mut session = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let done = |outcome: Outcome<
        Result<CheckedReport, crate::admit::PrepareError>,
    >| {
        let Outcome::Done(Ok(report)) = outcome else {
            panic!("accepted source")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        report
    };
    let base = done(session.line("identity = x => x\nidentity 7"));
    let base_code = base.executable().unwrap().clone();
    assert!(!base_code
        .0
        .catalog
        .tables
        .borrow()
        .instantiations
        .is_empty());
    let old = done(session.line(WRITTEN_ROW));
    let old_code = old.executable().unwrap().clone();
    let old_record = row_record(&old_code.0, "Token");
    let old_ticket = old.accepted().unwrap().clone();
    session.withdraw(&old_ticket).unwrap().unwrap();
    assert!(session
        .source
        .admission_tables()
        .unwrap()
        .instantiations
        .iter()
        .all(|record| record.row != old_record.row));
    let replacement = WRITTEN_ROW.replace("Token", "Other");
    let new = done(session.line(&replacement));
    let new_code = new.executable().unwrap().clone();
    let new_record = row_record(&new_code.0, "Other");
    assert_eq!(
        old_record.node, new_record.node,
        "original numeric node slot reused"
    );
    assert_eq!(
        old_record.row, new_record.row,
        "original numeric row slot reused"
    );
    let (member, row) = old_record.row.unwrap();
    assert_ne!(
        old_code.0.catalog.generations.row(member, row),
        new_code.0.catalog.generations.row(member, row)
    );
    assert_ne!(
        old_code
            .0
            .catalog
            .generations
            .get(Space::Node, old_record.node),
        new_code
            .0
            .catalog
            .generations
            .get(Space::Node, new_record.node)
    );
    assert!(!Rc::ptr_eq(&old_record.bindings, &new_record.bindings));
    row_record(&old_code.0, "Token");
    let before = session
        .source
        .admission_tables()
        .unwrap()
        .instantiations
        .clone();
    let before_generation = session.owner.published.borrow().next_generation;
    let ticket = new.accepted().unwrap().clone();
    let baseline = new_code.preparation_charges().work;
    let cap = baseline
        .saturating_mul(2)
        .min(ProducerLimits::default().work);
    session.limits.work = cap;
    let length = usize::try_from((cap - baseline) / 5).unwrap() + 64;
    let mut refused = String::from("ignored = identity 7\ntext = \"");
    refused.extend(core::iter::repeat_n('a', length));
    refused.push('"');
    assert!(matches!(
        session.line(&refused),
        Outcome::Done(Err(crate::admit::PrepareError::LimitExceeded {
            bound: RunBound::Work
        }))
    ));
    assert!(Rc::ptr_eq(
        session.owner.published.borrow().latest.as_ref().unwrap(),
        &new_code.0.catalog
    ));
    assert_eq!(
        session.owner.published.borrow().next_generation,
        before_generation
    );
    let tables = session.source.admission_tables().unwrap();
    assert_eq!(tables.instantiations.len(), before.len());
    for (actual, original) in tables.instantiations.iter().zip(&before) {
        assert_eq!(
            (actual.node, actual.target, actual.row),
            (original.node, original.target, original.row)
        );
        assert!(Rc::ptr_eq(&actual.bindings, &original.bindings));
    }
    drop(tables);
    session.limits = ProducerLimits::default();
    session.withdraw(&ticket).unwrap().unwrap();
    row_record(&old_code.0, "Token");
    row_record(&new_code.0, "Other");
    assert!(!base_code
        .0
        .catalog
        .tables
        .borrow()
        .instantiations
        .is_empty());
}

#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn callback_source(case: usize, source: &str, expected: &str, roots: usize) {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub inspect: () -> Integer").unwrap();
    let mut checked = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(report)) = checked.line(source) else {
        panic!("source")
    };
    assert!(
        report.diagnostics().is_empty(),
        "{source}: {:?}",
        report.diagnostics()
    );
    let code = &report.executable().unwrap().0;
    if case == 11 {
        row_record(code, "Token");
    }
    let mut original_fuel = None;
    for guarded in [false, true] {
        let mut machine = Machine::new(None);
        let mut outcome = if guarded {
            let context = CompileContext::new(
                Rc::clone(&checked.owner),
                Rc::new(RunMeter::new(ProducerLimits::default())),
                Limits::default(),
            );
            crate::vm::retained::evaluate_prepared(
                &mut machine,
                &code.program,
                |machine, program, mapping| {
                    crate::vm::retained::install_shapes(
                        machine,
                        program,
                        mapping,
                        &code.shapes,
                        context.meter(),
                    )?;
                    context.install(
                        machine,
                        program,
                        checked.source.admission_declarations(),
                        checked.source.admission_sources(),
                    )?;
                    crate::vm::retained::install_meter(
                        machine,
                        Rc::new(RunMeter::new(RunLimits::default())),
                    );
                    Ok::<_, crate::admit::PrepareError>(())
                },
            )
            .unwrap()
        } else {
            machine.run(&code.program)
        };
        let mut calls = 0;
        loop {
            match outcome {
                Outcome::Request(Request::Call {
                    arguments,
                    environment,
                    ..
                }) => {
                    assert_eq!(arguments, [Value::Unit]);
                    assert_eq!(environment.len(), 1);
                    if guarded {
                        let mut visited = 0;
                        crate::vm::retained::visit_environment(&machine,machine.program().unwrap(),&Rc::new(RunMeter::new(RunLimits::default())),|_,value,ty| {
                            assert_eq!(value,&environment[0].1);
                            let program=machine.program().unwrap();
                            let tables=program.tables.borrow();
                            let named=|ty:&hir::Type,label:&str|matches!(ty,hir::Type::Meaning {index,arguments} if arguments.is_empty() && tables.meanings[*index].label==label);
                            match case {
                                0=>assert!(matches!(&ty.0[0],hir::Type::Tuple(parts) if parts.len()==3 && named(&parts[0],"Integer") && named(&parts[1],"String") && named(&parts[2],"Bool"))),
                                1=>assert!(named(&ty.0[0],if calls<2 {"Integer"} else {"String"})),
                                2=>assert!(matches!(&ty.0[0],hir::Type::Tuple(parts) if parts.len()==2 && named(&parts[0],"Integer") && named(&parts[1],"String"))),
                                3 | 6|8|9=>assert!(named(&ty.0[0],"Integer")),
                                4|5|11=>assert!(matches!(&ty.0[0],hir::Type::Meaning {index,arguments} if tables.meanings[*index].label==if case==4 || case==11 {"Token"} else {"W"} && arguments.len()==1 && named(&arguments[0],if calls==0 {"Integer"} else {"String"})),"actual phantom argument: {:?}",ty.0),
                                10=>{
                                    let record=tables.instantiations.iter().find(|record|matches!(record.target,hir::InstantiationTarget::Slot(slot) if tables.slots[slot].name.is_some_and(|(_,span)|source.get(span.start..span.end)==Some("token")))).expect("original token read evidence");
                                    // The local read's phantom argument settles to Unit, never the owner's Integer/String.
                                    assert_eq!(record.bindings.arguments.0.as_slice(),[hir::Type::Unit]);
                                    assert_eq!(record.bindings.parameters.len(),1);
                                    assert!(matches!(&ty.0[0],hir::Type::Meaning {index,arguments} if tables.meanings[*index].label=="W" && arguments.as_slice()==[hir::Type::Unit]),"settled phantom argument: {:?}",ty.0);
                                }
                                7=>assert!(matches!(&ty.0[0],hir::Type::Tuple(parts) if parts.len()==2 && parts.iter().all(|ty|named(ty,"Integer")))),
                                _=>unreachable!(),
                            }
                            visited+=1;
                            Ok(())
                        }).unwrap();
                        assert_eq!(visited, 1);
                    }
                    calls += 1;
                    drop(Values(arguments));
                    for (_, value) in environment {
                        Values::drain(value);
                    }
                    outcome = machine
                        .reply(&code.program, Reply::Value(Ok(Value::Int(42))));
                }
                Outcome::Done(Ok(value)) => {
                    assert_eq!(
                        crate::value::structural::show(
                            &value,
                            &machine.program().unwrap().tables.borrow()
                        ),
                        expected
                    );
                    Values::drain(value);
                    break;
                }
                Outcome::Done(Err(fault)) => panic!("{source}: {fault:?}"),
                _ => panic!("only inspect calls"),
            }
        }
        assert_eq!(calls, roots);
        if let Some(fuel) = original_fuel {
            assert_eq!(machine.charged(), fuel, "original callback fuel");
        }
        original_fuel = Some(machine.charged());
    }
}
