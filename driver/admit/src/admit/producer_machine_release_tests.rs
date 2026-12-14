use super::checked_session::CheckedSession;
use super::*;
use crate::check;
use crate::embed::{Outcome, Reply, Request};
use crate::{
    admit::{Limits, ProducerLimits},
    value::{resource::Values, Value},
    vm::Machine,
};

#[test]
fn genuine_global_replacement_withdraw_and_context_reset_release_old_values() {
    let mut session = CheckedSession::new(
        crate::decl::Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(report)) =
        session.line("make = n => [n, n + 1]\nk = make 1\nk")
    else {
        panic!("source")
    };
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let accepted = report.accepted().unwrap().clone();
    let code = &report.executable().unwrap().0;
    let mut machine = Machine::new(None);
    let run = |machine: &mut Machine| {
        let Outcome::Done(Ok(value)) = machine.run(&code.program) else {
            panic!("known array")
        };
        assert!(
            matches!(&value,Value::Seq(parts) if parts.as_slice()==[Value::Int(1),Value::Int(2)])
        );
        Values::drain(value);
        machine
            .globals()
            .find_map(|(_, value)| {
                if let Value::Seq(parts) = value {
                    Some(Rc::downgrade(parts))
                } else {
                    None
                }
            })
            .unwrap()
    };
    let first = run(&mut machine);
    let second = run(&mut machine);
    assert!(
        first.upgrade().is_none(),
        "original Store retired the previous runtime array"
    );
    assert!(second.upgrade().is_some());
    let withdrawal = session.withdraw(&accepted).unwrap().unwrap();
    machine.withdraw(&withdrawal.original);
    assert_eq!(machine.globals().count(), 0);
    let Outcome::Done(Ok(report)) = session.line("7") else {
        panic!("new context")
    };
    assert!(report.diagnostics().is_empty());
    assert!(matches!(
        machine.run(&report.executable().unwrap().0.program),
        Outcome::Done(Ok(Value::Int(7)))
    ));
    assert!(
        second.upgrade().is_none(),
        "reset retires retained old line values"
    );
}

#[test]
fn genuine_environment_pop_and_fault_cleanup_keep_request_order() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub inspect: () -> Integer").unwrap();
    let mut session = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(report)) =
        session.line("with marker [1,2] { inspect () }\ninspect ()")
    else {
        panic!("source")
    };
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = &report.executable().unwrap().0;
    let mut machine = Machine::new(None);
    let Outcome::Request(Request::Call {
        arguments,
        environment,
        ..
    }) = machine.run(&code.program)
    else {
        panic!("first request")
    };
    assert_eq!(arguments, [Value::Unit]);
    assert_eq!(environment.len(), 1);
    assert!(
        matches!(&environment[0].1,Value::Seq(parts) if parts.as_slice()==[Value::Int(1),Value::Int(2)])
    );
    let weak = if let Value::Seq(parts) = &environment[0].1 {
        Rc::downgrade(parts)
    } else {
        unreachable!()
    };
    for (_, value) in environment {
        Values::drain(value);
    }
    let Outcome::Request(Request::Call {
        arguments,
        environment,
        ..
    }) = machine.reply(&code.program, Reply::Value(Ok(Value::Int(7))))
    else {
        panic!("second request")
    };
    assert_eq!(arguments, [Value::Unit]);
    assert!(
        environment.is_empty(),
        "Pop removed the actual with environment"
    );
    assert!(
        matches!(machine.reply(&code.program,Reply::Value(Err(String::from("stop")))),Outcome::Done(Err(crate::vm::Fault {reason:crate::value::Reason::Host(message),..})) if message=="stop")
    );
    assert!(machine.frames().is_empty());
    assert!(weak.upgrade().is_none(), "fault/end retired the original local as well as the popped environment alias");
}
