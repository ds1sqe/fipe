//! Inputs and globals kept live by the ordinary machine.

use super::*;

#[test]
fn input_application_is_traced() {
    let mut session = session();
    let increment =
        line(&mut session, "inc: Integer -> Integer = x => x + 1\ninc");
    let walks = line(
        &mut session,
        &format!("use methods\n{K_EQ}type W: Eq {{ inner: K }}\ng = methods.good 1\napply: (Integer -> Integer) -> Bool = f => (W (K (f 1))) == (W (K 1))\napply"),
    );
    let calls = line(
        &mut session,
        "use methods\napply: (Integer -> Integer) -> Integer = f => methods.good (f 1)\napply",
    );
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(offers(ECHO), Some(10_000_000));
    let Outcome::Done(Ok(callback)) = machine.run(&increment, limits).unwrap()
    else {
        panic!("a genuine callback")
    };
    let refused = machine.begin_with_input(&walks, callback.clone(), limits);
    assert!(
        matches!(refused, Err(RunError::MissingMember { .. })),
        "{refused:?}"
    );
    let mut host = Host::default();
    let mut outcome = machine.run_with_input(&calls, callback, limits).unwrap();
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(&mut host, limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    assert_eq!(host.calls, ["good"]);
    assert_eq!(outcome, Outcome::Done(Ok(Value::Int(2))));
}

#[test]
fn ordinary_retained_input_walk_proves_its_written_row() {
    let mut session = session();
    let first = line(&mut session, "use methods\ntype P: Show { x: Integer }\nimpl P: Show { show = self => show (methods.good self.x) }\nf: Integer -> String = n => show (P n)\nf");
    let second = line(
        &mut session,
        "ignore: (Integer -> String) -> Integer = _ => 0\nignore",
    );
    let mut machine = CheckedMachine::new(offers(ECHO), None);
    let Outcome::Done(Ok(callback)) =
        machine.run(&first, RunLimits::default()).unwrap()
    else {
        panic!("genuine callback")
    };
    // Even an unused input root is required complete by an ordinary proof.
    // Its written row is proved; main itself ignores the callable.
    assert!(matches!(
        machine.run_with_input(&second, callback, RunLimits::default()),
        Ok(Outcome::Done(Ok(Value::Int(0))))
    ));
    let mut host = Host::default();
    assert!(machine.dispatch(&mut host, RunLimits::default()).is_err());
    assert!(host.calls.is_empty());
}

#[test]
fn ordinary_primitive_walks_preserve_a_global() {
    // A complete walk over scalars enters no row, so it writes no global:
    // `h` read after it still holds the closure `mk 1` gave it.
    for walk in ["show 2", "2 == 3"] {
        assert_admitted_with(
            ECHO,
            &["echo", "good"],
            &format!("mk: Integer -> (Integer -> Integer) = k => (n => methods.echo (n + k))\nh = mk 1\nx = {walk}\nh 3"),
            1,
        );
    }
}

#[test]
fn ordinary_unused_higher_order_input_is_still_a_live_root() {
    let mut session = session();
    let first = line(
        &mut session,
        "bad: (Integer -> Integer) -> Integer = f => f 1\nbad",
    );
    let second = line(&mut session, "use methods\nignore: ((Integer -> Integer) -> Integer) -> Integer = _ => methods.good 2\nignore");
    let mut machine = CheckedMachine::new(offers(ECHO), None);
    let Outcome::Done(Ok(callback)) =
        machine.run(&first, RunLimits::default()).unwrap()
    else {
        panic!("genuine callback")
    };
    let fuel = machine.charged();
    assert!(matches!(
        machine.begin_with_input(&second, callback, RunLimits::default()),
        Err(RunError::Incomplete { .. })
    ));
    assert_eq!(machine.charged(), fuel);
    let mut host = Host::default();
    assert!(machine.dispatch(&mut host, RunLimits::default()).is_err());
    assert!(host.calls.is_empty());
}
