use super::checked_session::CheckedSession;
use super::preparation::CompileContext;
use super::*;
use crate::check;
use crate::check::Preparation;
use crate::embed::{Outcome, Reply, Request};
use crate::hir;
use crate::{
    admit::{Limits, ProducerLimits, RunError, RunLimits},
    value::{resource::Values, Value},
    vm::{Frame, Machine},
};

/// Body, block, statement and local, capture and meaning counts.
type FrameShape = (usize, usize, usize, usize, usize, usize);

fn frames(machine: &Machine) -> Vec<Option<FrameShape>> {
    machine
        .frames()
        .iter()
        .map(|frame| match frame {
            Frame::Body(frame) => Some((
                frame.body,
                frame.block,
                frame.statement,
                frame.locals.len(),
                frame.captures.len(),
                frame.meanings.len(),
            )),
            Frame::Native(_) => None,
        })
        .collect()
}

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn actual_generic_captured_shadowed_with_projects_original_types_while_suspended(
) {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub inspect: () -> Integer").unwrap();
    let mut checked = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let source="bounce = _ => inspect ()\ncapture = x => { _ => with marker x { bounce () } }\nwalk = x => with marker x { (capture (x, \"inner\")) () }\nwith marker \"outer\" { walk 7 }\nwith marker \"second\" { walk \"s\" }";
    let Outcome::Done(Ok(report)) = checked.line(source) else {
        panic!("genuine With source")
    };
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = &report.executable().unwrap().0;
    let context = CompileContext::new(
        Rc::clone(&checked.owner),
        Rc::new(RunMeter::new(ProducerLimits::default())),
        Limits::default(),
    );
    let execution = Rc::new(RunMeter::new(RunLimits::default()));
    let mut machine = Machine::new(None);
    let mut outcome = crate::vm::retained::evaluate_prepared(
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
            crate::vm::retained::install_meter(machine, Rc::clone(&execution));
            Ok::<_, crate::admit::PrepareError>(())
        },
    )
    .unwrap();
    for (position, scalar) in ["Integer", "String"].into_iter().enumerate() {
        let Outcome::Request(Request::Call {
            arguments,
            environment,
            ..
        }) = outcome
        else {
            panic!("actual suspended inspect request")
        };
        assert_eq!(arguments, [Value::Unit]);
        assert_eq!(environment.len(), 3);
        assert!(
            environment.iter().all(|(key, _)| *key == environment[0].0),
            "nested scopes shadow one original key"
        );
        let program = machine.program().unwrap();
        let before_frames = frames(&machine);
        let before_fuel = machine.charged();
        let before_execution = execution.charges();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut visited = 0;
        crate::vm::retained::visit_environment(&machine,program,&meter,|key,value,ty| {
            assert_eq!(key,environment[visited].0);
            assert_eq!(value,&environment[visited].1);
            let tables=program.tables.borrow();
            let named=|ty:&hir::Type,label:&str| matches!(ty,hir::Type::Meaning {index,arguments} if arguments.is_empty() && tables.meanings[*index].label==label);
            match visited {
                0=>assert!(named(&ty.0[0],"String")),
                1=>assert!(named(&ty.0[0],scalar),"expected {scalar}, projected {:?}; frames {:?}",ty.0,machine.frames().iter().filter_map(|frame|if let Frame::Body(frame)=frame {Some((frame.body,program.bodies[frame.body].hidden.as_slice(),frame.meanings.as_slice()))}else{None}).collect::<Vec<_>>()),
                2=>assert!(matches!(&ty.0[0],hir::Type::Tuple(parts) if parts.len()==2 && named(&parts[0],scalar) && named(&parts[1],"String"))),
                _=>panic!("one root per original With"),
            }
            visited+=1;
            Ok(())
        }).unwrap();
        assert_eq!(visited, 3);
        let charges = meter.charges();
        let exact = RunLimits {
            nodes: charges.nodes,
            edges: charges.edges,
            members: charges.members,
            work: charges.work,
        };
        crate::vm::retained::visit_environment(
            &machine,
            program,
            &Rc::new(RunMeter::new(exact)),
            |_, _, _| Ok(()),
        )
        .unwrap();
        for (limits, bound) in [
            (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
            (
                RunLimits {
                    nodes: exact.nodes - 1,
                    ..exact
                },
                RunBound::Nodes,
            ),
            (RunLimits { edges: 0, ..exact }, RunBound::Edges),
            (
                RunLimits {
                    edges: exact.edges - 1,
                    ..exact
                },
                RunBound::Edges,
            ),
            (RunLimits { work: 0, ..exact }, RunBound::Work),
            (
                RunLimits {
                    work: exact.work - 1,
                    ..exact
                },
                RunBound::Work,
            ),
        ] {
            assert!(
                matches!(crate::vm::retained::visit_environment(&machine,program,&Rc::new(RunMeter::new(limits)),|_,_,_|Ok(())),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
            );
            assert_eq!(frames(&machine), before_frames);
            assert_eq!(machine.charged(), before_fuel);
            assert_eq!(execution.charges(), before_execution);
            assert!(crate::admit::machine::pending_shape(&machine).is_some());
        }
        drop(Values(arguments));
        for (_, value) in environment {
            Values::drain(value);
        }
        outcome = machine.reply(
            &code.program,
            Reply::Value(Ok(Value::Int(if position == 0 { 7 } else { 42 }))),
        );
    }
    assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(42)))));
    assert!(machine.frames().is_empty());
    crate::vm::retained::visit_environment(
        &machine,
        machine.program().unwrap(),
        &Rc::new(RunMeter::new(RunLimits::default())),
        |_, _, _| panic!("Pop retired every entry"),
    )
    .unwrap();
}
