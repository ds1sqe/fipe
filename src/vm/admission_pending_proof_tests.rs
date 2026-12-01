use super::*;
use crate::vm::shape::InvocationShape;
use crate::{
    admission::{producer::Executable, Limits, ProducerLimits, RunLimits},
    embed::{Outcome, Reply, Request},
    value::{
        resource::{ResourceDomain, ResourceError, ResourceStep},
        Value,
    },
    vm::Machine,
};

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
fn pure_owed_projection_and_fit_preserve_waiting_until_original_reply() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module(
            "host",
            "pub type resource Handle\npub make: () -> (Handle * Integer)",
        )
        .unwrap();
    let code = Executable::check_source(
        "use host\nhost.make ()",
        declarations,
        alloc::vec::Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut ordinary = Machine::new(None);
    assert!(matches!(
        ordinary.run(&code.0.program),
        Outcome::Request(Request::Call { .. })
    ));
    let mut machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let ready = prepare_program(&machine, &code, &[], None, true, &setup)
        .unwrap()
        .finish(&[], &setup)
        .unwrap();
    let (program, _owners, _lease) = ready.install(&mut machine);
    assert!(matches!(
        run_installed(&mut machine),
        Outcome::Request(Request::Call { .. })
    ));
    let state = |machine: &Machine| {
        let owed = machine.waiting.as_ref().unwrap();
        let shape = owed
            .shape
            .as_ref()
            .expect("checked call retains its original shape");
        (
            machine.charged(),
            core::ptr::from_ref::<super::super::Owed>(owed) as usize,
            &raw const owed.expected as usize,
            (
                core::ptr::from_ref::<InvocationShape>(shape) as usize,
                shape.types.0.as_ptr() as usize,
            ),
            owed.refused,
            Rc::as_ptr(machine.program.as_ref().unwrap()) as usize,
            (machine.frames.as_ptr() as usize, machine.frames.len()),
            (machine.globals.as_ptr() as usize, machine.globals.len()),
            (
                Rc::as_ptr(&machine.natives.as_ref().unwrap().1) as usize,
                Rc::as_ptr(&machine.prelude.as_ref().unwrap().1) as usize,
            ),
            (machine.stage, machine.stepping, machine.stops.len()),
        )
    };
    let before = state(&machine);
    let path = [ResourceStep::Tuple(0)];
    let projection = Rc::new(RunMeter::new(RunLimits::default()));
    let witness =
        pending_projection(&machine, &path, Rc::clone(&projection)).unwrap();
    let value = Value::Tuple(Rc::new(alloc::vec![
        ResourceDomain::new()
            .issue(&witness, Rc::from(&b"actual private handle"[..])),
        Value::Int(7),
    ]));
    let fit = Rc::new(RunMeter::new(RunLimits::default()));
    assert!(pending_result_fits(&machine, &value, &fit).unwrap());
    assert!(!pending_result_fits(
        &machine,
        &Value::Unit,
        &Rc::new(RunMeter::new(RunLimits::default()))
    )
    .unwrap());
    assert!(matches!(
        pending_projection(
            &machine,
            &[ResourceStep::Tuple(99)],
            Rc::new(RunMeter::new(RunLimits::default()))
        ),
        Err(ResourceError::InvalidPath { .. })
    ));
    assert_eq!(state(&machine), before);
    for (project, used) in
        [(true, projection.charges()), (false, fit.charges())]
    {
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        let meter = Rc::new(RunMeter::new(exact));
        if project {
            assert_eq!(
                pending_projection(&machine, &path, meter).unwrap(),
                witness
            );
        } else {
            assert!(pending_result_fits(&machine, &value, &meter).unwrap());
        }
        assert!(used.nodes > 0 && used.edges > 0 && used.work > 0);
        for (bound, count) in [
            (RunBound::Nodes, used.nodes as u64),
            (RunBound::Edges, used.edges as u64),
            (RunBound::Work, used.work),
        ] {
            for limit in [0, count - 1] {
                let mut limits = RunLimits::default();
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = usize::try_from(limit).unwrap();
                    }
                    RunBound::Edges => {
                        limits.edges = usize::try_from(limit).unwrap();
                    }
                    RunBound::Work => limits.work = limit,
                    RunBound::Members => unreachable!(),
                }
                let meter = Rc::new(RunMeter::new(limits));
                if project {
                    assert_eq!(
                        pending_projection(&machine, &path, Rc::clone(&meter)),
                        Err(ResourceError::Budget)
                    );
                } else {
                    assert!(
                        matches!(pending_result_fits(&machine, &value, &meter),
                        Err(crate::admission::RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
                    );
                }
                assert_eq!(meter.exhausted(), Some(bound));
                assert_eq!(state(&machine), before);
            }
        }
    }
    let expected =
        ordinary.reply(&code.0.program, Reply::Value(Ok(value.clone())));
    let actual = machine.reply(&program, Reply::Value(Ok(value)));
    assert_eq!(actual, expected);
    assert!(matches!(actual, Outcome::Done(Ok(Value::Tuple(_)))));
    assert_eq!(machine.charged(), ordinary.charged());
    assert!(machine.waiting.is_none());
    assert!(matches!(
        pending_result_fits(
            &machine,
            &Value::Unit,
            &Rc::new(RunMeter::new(RunLimits::default()))
        ),
        Err(crate::admission::RunError::InvalidReply)
    ));
}
