//! Packed receiver dispatch, equality and ordering on live payloads.
use super::*;

#[test]
fn resource_packed_declared_member_preserves_concrete_receiver_alias() {
    let declarations="pub type Probe where self.inspect: Integer\npub type resource Rd<T>\npub open: Rd<()>\nimpl Rd<a>: Probe { inspect: (self: Self) -> Integer }";
    let program = program(
        declarations,
        "use csv\ng: csv.Probe -> Integer = x => x.inspect\ng csv.open",
    );
    let mut machine = Machine::new(None);
    let domain = ResourceDomain::new();
    let Outcome::Request(fipe::embed::Request::Call {
        declaration: open, ..
    }) = machine.run(&program)
    else {
        panic!("open")
    };
    assert_eq!(program.tables.borrow().declarations[open].label, "open");
    let ty = machine.pending_resource_type().unwrap();
    let alias = domain.issue(&ty, Rc::from(&b"entry"[..]));
    let outcome = machine.reply(&program, Reply::Value(Ok(alias.clone())));
    let Outcome::Request(fipe::embed::Request::Call {
        declaration: inspect,
        arguments,
        ..
    }) = outcome
    else {
        panic!("packed member must reach declared inspect: {outcome:?}")
    };
    assert_eq!(
        program.tables.borrow().declarations[inspect].label,
        "inspect"
    );
    assert_eq!(arguments, vec![alias]);
    assert!(
        machine.pending_resource_type().is_err(),
        "inspect returns Integer"
    );
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(9)))),
        Outcome::Done(Ok(Value::Int(9)))
    ));
}
#[test]
fn resource_dispatch_keeps_ordinary_packed_control() {
    for marker in ["", "pub type resource Unused\n"] {
        let declarations = format!("{marker}pub number: Integer");
        let program=program(&declarations,"use csv\ntype Probe where self.inspect: Integer\ntype Box: Probe { value: Integer }\nimpl Box: Probe { inspect = self => self.value + 1 }\ng: Probe -> Integer = x => x.inspect\ng (Box csv.number)");
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        assert!(matches!(
            machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
            Outcome::Done(Ok(Value::Int(8)))
        ));
    }
}

#[test]
fn resource_packed_retired_argument_refuses_before_member_effect() {
    let declarations="pub type Probe where self.inspect: Integer\npub type resource Rd<T>\npub open: () -> Rd<a>\npub function: () -> ((() -> Integer) * ())\nimpl Rd<a>: Probe { inspect: (self: Self) -> Integer }";
    let mut host = Declarations::new();
    host.module("csv", declarations).unwrap();
    let mut session = fipe::session::Session::new(host);
    let mut machine = Machine::new(None);
    let setup=session_program(&mut session,"use csv\nkeep: csv.Rd<()> -> csv.Rd<()> = x => x\nmake: csv.Probe -> (() -> Integer) = p => (_ => p.inspect)");
    assert!(matches!(machine.run(&setup), Outcome::Done(Ok(_))));
    let root = setup
        .tables
        .borrow()
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Rd")
        .unwrap();
    assert!(matches!(
        session.line(
            "use tags\nentry: csv.Rd<tags.Mark> = csv.open ()\nmake entry"
        ),
        Outcome::Request(_)
    ));
    let Outcome::Done(report) =
        session.reply(Reply::File(Some("pub type Mark {}".into())))
    else {
        panic!("checked resource argument")
    };
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let acquisition = check::program(report.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&acquisition), Outcome::Request(_)));
    let reference = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"entry"[..]),
    );
    let Outcome::Done(Ok(function @ Value::Function(_))) =
        machine.reply(&acquisition, Reply::Value(Ok(reference)))
    else {
        panic!("capturing function")
    };
    // Its body was defined in setup, so withdrawing acquisition leaves the body
    // valid while retiring only the resource's ordinary type argument.
    let withdrawn = session.withdraw(report.accepted.unwrap()).unwrap();
    machine.withdraw(&withdrawn);
    assert_eq!(setup.tables.borrow().meanings[root].label, "Rd");
    assert!(!setup
        .tables
        .borrow()
        .meanings
        .iter()
        .any(|meaning| meaning.label == "Mark"));
    let replay =
        session_program(&mut session, "(thunk, _) = csv.function ()\nthunk ()");
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        machine.run(&replay)
    else {
        panic!("function delivery")
    };
    assert_eq!(
        replay.tables.borrow().declarations[declaration].label,
        "function"
    );
    // A typed Function may carry the old alias; actual member dispatch must then
    // refuse its retired argument before requesting inspect from the Host.
    assert!(
        matches!(machine.reply(&replay,Reply::Value(Ok(Value::Tuple(Rc::new(vec![function,Value::Unit]))))),Outcome::Done(Err(fipe::vm::Fault{reason:fipe::value::Reason::Host(ref message),..})) if message.contains("retired or different context"))
    );
}

const RESOURCE_EQ:&str="pub type resource Rd<T>\npub integer: Rd<Integer>\npub text: Rd<String>\npub unit: Rd<()>\npub open: () -> Rd<a>\npub function: () -> ((() -> Bool) * ())\nimpl Rd<a>: Eq { eq: Self -> (self: Self) -> Bool }";
#[test]
fn resource_packed_eq_calls_same_type_row_once_and_skips_different_arguments() {
    for same in [false, true] {
        let right = if same { "integer" } else { "text" };
        let program = program(
            RESOURCE_EQ,
            &format!(
                "use csv\nx: Eq = csv.integer\ny: Eq = csv.{right}\nx == y"
            ),
        );
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let left = ResourceDomain::new().issue(
            &machine.pending_resource_type().unwrap(),
            Rc::from(&b"left"[..]),
        );
        assert!(matches!(
            machine.reply(&program, Reply::Value(Ok(left.clone()))),
            Outcome::Request(_)
        ));
        let right = ResourceDomain::new().issue(
            &machine.pending_resource_type().unwrap(),
            Rc::from(&b"right"[..]),
        );
        let result = machine.reply(&program, Reply::Value(Ok(right.clone())));
        let prelude = fipe::value::Prelude::new(&program.tables.borrow());
        if same {
            let Outcome::Request(fipe::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) = result
            else {
                panic!("supplied equality")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "eq"
            );
            assert_eq!(arguments,vec![right,left],"the declared other/self order and exact issued aliases must survive");
            assert!(
                matches!(machine.reply(&program,Reply::Value(Ok(prelude.bool(true)))),Outcome::Done(Ok(value)) if value==prelude.bool(true))
            );
        } else {
            assert!(
                matches!(&result,Outcome::Done(Ok(value)) if *value==prelude.bool(false)),
                "{result:?}"
            );
        }
    }
}
#[test]
fn resource_packed_eq_rejects_retired_right_argument_before_row_effect() {
    let mut host = Declarations::new();
    host.module("csv", RESOURCE_EQ).unwrap();
    let mut session = fipe::session::Session::new(host);
    let mut machine = Machine::new(None);
    let setup=session_program(&mut session,"use csv\nkeep: csv.Rd<()> -> csv.Rd<()> = x => x\nmake: Eq -> Eq -> (() -> Bool) = a b => (_ => a == b)");
    assert!(matches!(machine.run(&setup), Outcome::Done(Ok(_))));
    assert!(matches!(session.line("use tags\nleft=csv.unit\nright: csv.Rd<tags.Mark> = csv.open ()\nmake left right"),Outcome::Request(_)));
    let Outcome::Done(report) =
        session.reply(Reply::File(Some("pub type Mark {}".into())))
    else {
        panic!("checked acquisition")
    };
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let acquisition = check::program(report.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&acquisition), Outcome::Request(_)));
    let domain = ResourceDomain::new();
    let left_type = machine.pending_resource_type().unwrap();
    let left = domain.issue(&left_type, Rc::from(&b"left"[..]));
    assert!(matches!(
        machine.reply(&acquisition, Reply::Value(Ok(left.clone()))),
        Outcome::Request(_)
    ));
    let right = domain.issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"right"[..]),
    );
    let Outcome::Done(Ok(function @ Value::Function(_))) =
        machine.reply(&acquisition, Reply::Value(Ok(right)))
    else {
        panic!("captured comparison")
    };
    let withdrawn = session.withdraw(report.accepted.unwrap()).unwrap();
    machine.withdraw(&withdrawn);
    assert!(!setup
        .tables
        .borrow()
        .meanings
        .iter()
        .any(|meaning| meaning.label == "Mark"));
    // Reuse the original live entry, not a newly issued replacement. This would
    // fail if withdrawal accidentally retired the LEFT/root stamp as well.
    let healthy = session_program(&mut session, "csv.unit");
    assert!(matches!(machine.run(&healthy), Outcome::Request(_)));
    assert_eq!(left_type, machine.pending_resource_type().unwrap());
    assert!(
        matches!(machine.reply(&healthy,Reply::Value(Ok(left.clone()))),Outcome::Done(Ok(value)) if value==left)
    );
    let replay =
        session_program(&mut session, "(thunk, _) = csv.function ()\nthunk ()");
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        machine.run(&replay)
    else {
        panic!("function delivery")
    };
    assert_eq!(
        replay.tables.borrow().declarations[declaration].label,
        "function"
    );
    let outcome = machine.reply(
        &replay,
        Reply::Value(Ok(Value::Tuple(Rc::new(vec![function, Value::Unit])))),
    );
    assert!(
        matches!(&outcome,Outcome::Done(Err(fipe::vm::Fault{reason:fipe::value::Reason::Host(message),..})) if message.contains("retired or different context")),
        "{outcome:?}"
    );
}

#[test]
fn resource_packed_ord_does_not_inherit_binary_ordering() {
    let mut host = Declarations::new();
    host.module("csv", "pub type resource Rd<T>\npub integer: Rd<Integer>\nimpl Rd<a>: Eq { eq: Self -> (self: Self) -> Bool }\nimpl Rd<a>: Ord { cmp: Self -> (self: Self) -> Ordering }").unwrap();
    let source = "use csv\nx: Ord = csv.integer\ny: Ord = csv.integer\nx < y";
    let module = parse(lex(source)).expect("packed ordering source parses");
    let errors = check::check(&module, &host, &[], check::Options::default())
        .expect_err("packed Ord does not inherit binary Ord");
    assert_eq!(errors.len(), 1, "{errors:?}");
    let check::Error::Type(fipe::infer::Error {
        span,
        reason: fipe::infer::Reason::MissingClaim { ty, claim },
    }) = &errors[0]
    else {
        panic!("expected the established packed Ord refusal: {errors:?}")
    };
    let ord = fipe::types::Type::Named {
        name: fipe::types::TypeName {
            origin: fipe::resolve::Origin::Prelude,
            name: "Ord".into(),
        },
        arguments: vec![],
    };
    assert_eq!(ty, &ord);
    assert_eq!(claim, &ord);
    assert_eq!(&source[span.start..span.end], "<");
}

#[test]
fn resource_wrapper_owned_equality_keeps_different_live_payload_types() {
    for expression in ["same x y", "(x, 0) == (y, 0)"] {
        wrapper_owned_equality_retains_aliases(expression);
    }
}

fn wrapper_owned_equality_retains_aliases(expression: &str) {
    let mut host = Declarations::new();
    host.module("csv", "pub type Key: Eq\nimpl Key: Eq { eq: Self -> (self: Self) -> Bool }\npub type resource Rd<T>\npub integer: Rd<Integer>\npub text: Rd<String>\npub choose: () -> Bool\nimpl Rd<a>: Key { eq: Self -> (self: Self) -> Bool }").unwrap();
    let mut session = fipe::session::Session::new(host);
    let setup = session_program(
        &mut session,
        "use csv\nsame: Eq a => a -> a -> Bool = lhs rhs => lhs == rhs",
    );
    assert_generic_value_dispatch(&setup);
    let mut machine = Machine::new(None);
    assert!(matches!(
        machine.run(&setup),
        Outcome::Done(Ok(Value::Unit))
    ));
    let program = session_program(
        &mut session,
        &format!(
            "x: csv.Key = csv.integer\ny: csv.Key = csv.text\n{expression}"
        ),
    );
    let (key, expected) = {
        let tables = program.tables.borrow();
        let key = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Key")
            .unwrap();
        let target = tables.dispatch.iter().filter(|member| member.label == "eq").flat_map(|member| &member.rows).find_map(|row| {
        if matches!(row.receiver, fipe::hir::Type::Meaning { index, .. } if index == key) {
            if let fipe::hir::Implementation::Declared(declaration) = row.target { return Some(declaration); }
        }
        None
    }).expect("wrapper-owned supplied equality row");
        (key, target)
    };
    assert!(!program.tables.borrow().meanings[key].resource);
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        machine.run(&program)
    else {
        panic!("integer request")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "integer"
    );
    let left = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"left"[..]),
    );
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        machine.reply(&program, Reply::Value(Ok(left.clone())))
    else {
        panic!("text request")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "text"
    );
    let right = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"right"[..]),
    );
    let outcome = machine.reply(&program, Reply::Value(Ok(right.clone())));
    let Outcome::Request(fipe::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    else {
        panic!("wrapper equality must not shortcut to false: {outcome:?}")
    };
    assert_eq!(declaration, expected);
    let [Value::Packed(other), Value::Packed(receiver)] = arguments.as_slice()
    else {
        panic!("wrapper row must retain both packs")
    };
    assert_eq!(other.value(), &right);
    assert_eq!(receiver.value(), &left);
    let (Value::Resource(actual_right), Value::Resource(expected_right)) =
        (other.value(), &right)
    else {
        panic!("right resource")
    };
    let (Value::Resource(actual_left), Value::Resource(expected_left)) =
        (receiver.value(), &left)
    else {
        panic!("left resource")
    };
    assert!(Rc::ptr_eq(actual_right, expected_right));
    assert!(Rc::ptr_eq(actual_left, expected_left));
    let yes = fipe::value::Prelude::new(&program.tables.borrow()).bool(true);
    assert!(
        matches!(machine.reply(&program, Reply::Value(Ok(yes.clone()))), Outcome::Done(Ok(value)) if value == yes)
    );
}

fn assert_generic_value_dispatch(setup: &fipe::mir::Program) {
    let mut weak = Vec::new();
    for body in &setup.bodies {
        for block in &body.blocks {
            if let fipe::mir::Terminator::Call {
                callee:
                    fipe::mir::Callee::Dispatch {
                        witness:
                            fipe::mir::Witness::Value(fipe::mir::Operand::Local(
                                local,
                            )),
                        ..
                    },
                ..
            } = &block.terminator
            {
                if let fipe::hir::Type::Parameter(parameter) =
                    body.locals[*local].ty
                {
                    weak.push(parameter);
                }
            }
        }
    }
    assert!(!weak.is_empty(), "must exercise an existing generic dispatch body, not a direct known Host call");
}
