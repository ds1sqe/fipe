use super::*;
use crate::{
    admission::{Locator, RunError, RunLimits},
    compile::admission::HiddenRole,
};
use alloc::{boxed::Box, vec, vec::Vec};

const RECEIVER: HiddenRole = HiddenRole {
    length: false,
    receiver: true,
    callable: false,
};
const CALLABLE: HiddenRole = HiddenRole {
    length: false,
    receiver: false,
    callable: true,
};
const LENGTH: HiddenRole = HiddenRole {
    length: true,
    receiver: false,
    callable: false,
};
const PLAIN: HiddenRole = HiddenRole {
    length: false,
    receiver: false,
    callable: false,
};
const INVALID: Result<Option<u64>, RunError> =
    Err(RunError::InvalidInputReference {
        at: Locator {
            body: None,
            block: None,
            node: None,
            source: None,
            member: None,
            span: crate::token::Span { start: 0, end: 0 },
        },
    });

fn check(
    roles: Option<&[HiddenRole]>,
    position: usize,
    used: HiddenUse,
    actual: Option<&[Type]>,
) -> Result<Option<u64>, RunError> {
    let meter = RunMeter::new(RunLimits::default());
    hidden_witness(roles, position, used, actual, &|units| {
        meter.work(units).map_err(Into::into)
    })
}

fn arrow(parameter: Type, result: Type) -> Type {
    Type::Function {
        parameter: Box::new(parameter),
        result: Box::new(result),
    }
}

fn meaning() -> Type {
    Type::Meaning {
        index: 0,
        arguments: vec![],
    }
}

/// The adapter layout the compiler emits: receiver, an operation
/// witness, then the caller callable.
const ROLES: [HiddenRole; 3] = [RECEIVER, PLAIN, CALLABLE];
const CALLABLE_2: HiddenUse = HiddenUse::Callable { arity: 2 };

#[test]
fn receiver_and_callable_roles_are_read() {
    let actual = [
        meaning(),
        Type::Unit,
        arrow(Type::Unit, arrow(meaning(), Type::Unit)),
    ];
    assert_eq!(
        check(Some(&ROLES), 0, HiddenUse::Receiver, Some(&actual)),
        Ok(None)
    );
    assert_eq!(check(Some(&ROLES), 2, CALLABLE_2, Some(&actual)), Ok(None));
    // An unresolved receiver is unknown; the callable's tail may be.
    let open = [
        Type::Parameter(4),
        Type::Unit,
        arrow(Type::Unit, arrow(Type::Unit, Type::Parameter(1))),
    ];
    assert_eq!(check(None, 0, HiddenUse::Receiver, Some(&open)), Ok(None));
    assert_eq!(check(None, 2, CALLABLE_2, Some(&open)), Ok(None));
    // The length role keeps its own reading through the same check.
    let lengths = [LENGTH];
    let three = [Type::Number(3.into())];
    assert_eq!(
        check(Some(&lengths), 0, HiddenUse::Length, Some(&three)),
        Ok(Some(3))
    );
}

#[test]
fn wrong_kind_receiver_witness_is_refused() {
    for receiver in [
        Type::Number(3.into()),
        Type::Sum(vec![Type::Number(1.into()), Type::Parameter(0)]),
    ] {
        let actual = [receiver, Type::Unit, Type::Unit];
        assert_eq!(
            check(Some(&ROLES), 0, HiddenUse::Receiver, Some(&actual)),
            INVALID
        );
    }
}

#[test]
fn out_of_range_receiver_witness_is_refused() {
    // Past the actual witnesses, and past the body's recorded roles.
    assert_eq!(
        check(Some(&ROLES), 0, HiddenUse::Receiver, Some(&[])),
        INVALID
    );
    assert_eq!(check(Some(&[]), 0, HiddenUse::Receiver, None), INVALID);
    assert_eq!(
        check(None, 1, HiddenUse::Receiver, Some(&[meaning()])),
        INVALID
    );
}

#[test]
fn misplaced_receiver_role_is_refused() {
    // Not at position 0, where `adapter_prefix` writes it; or the record
    // there is another role, or two roles at once.
    assert_eq!(
        check(Some(&[PLAIN, RECEIVER]), 1, HiddenUse::Receiver, None),
        INVALID
    );
    for role in [
        PLAIN,
        LENGTH,
        CALLABLE,
        HiddenRole {
            receiver: true,
            callable: true,
            length: false,
        },
    ] {
        assert_eq!(
            check(Some(&[role, CALLABLE]), 0, HiddenUse::Receiver, None),
            INVALID
        );
    }
}

#[test]
fn wrong_kind_callable_witness_is_refused() {
    for callable in [
        Type::Unit,
        meaning(),
        Type::Number(2.into()),
        // An unknown head is not a callable the VM can peel.
        Type::Parameter(0),
        Type::Session(0),
        // One arrow short of the protocol arity.
        arrow(Type::Unit, Type::Unit),
        arrow(Type::Unit, Type::Parameter(0)),
    ] {
        let actual = [meaning(), Type::Unit, callable];
        assert_eq!(check(Some(&ROLES), 2, CALLABLE_2, Some(&actual)), INVALID);
    }
}

#[test]
fn out_of_range_callable_witness_is_refused() {
    let callable = arrow(Type::Unit, arrow(Type::Unit, Type::Unit));
    assert_eq!(
        check(Some(&ROLES), 2, CALLABLE_2, Some(&[meaning(), callable])),
        INVALID
    );
    assert_eq!(check(Some(&ROLES), 3, CALLABLE_2, None), INVALID);
    assert_eq!(check(None, 5, CALLABLE_2, Some(&[])), INVALID);
}

#[test]
fn misplaced_callable_role_is_refused() {
    // Not last, where `adapter_meanings` writes it; at 0, the receiver's
    // place; or the record there is another role.
    assert_eq!(
        check(Some(&[RECEIVER, CALLABLE, PLAIN]), 1, CALLABLE_2, None),
        INVALID
    );
    assert_eq!(check(Some(&[CALLABLE]), 0, CALLABLE_2, None), INVALID);
    for role in [PLAIN, LENGTH, RECEIVER] {
        assert_eq!(
            check(Some(&[RECEIVER, role]), 1, CALLABLE_2, None),
            INVALID
        );
    }
}

/// One compiled receiver-first adapter with a protocol result.
fn adapter() -> (crate::compile::admission::Compiled, usize) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module(
            "host",
            "pub type M { pub n: Integer }\nimpl M { op: Integer -> (self: Self) -> Integer }",
        )
        .unwrap();
    let module = crate::parse::parse(crate::lex::lex(
        "use host\napply = m x => m.op x\napply (host.M 7) 3",
    ))
    .unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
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
    let body = compiled
        .program
        .receiver_adapters
        .iter()
        .map(|adapter| adapter.body)
        .find(|body| {
            compiled.program.receiver_contexts[*body]
                .as_ref()
                .is_some_and(|context| context.protocol_result.is_some())
        })
        .expect("a receiver-first adapter with a protocol result");
    (compiled, body)
}

fn scan(
    compiled: &crate::compile::admission::Compiled,
    body: usize,
) -> Result<(), RunError> {
    let shapes = compiled
        .shapes
        .iter()
        .map(|shape| Some(Rc::clone(shape)))
        .collect::<Vec<_>>();
    program_references(
        &compiled.program,
        &shapes,
        &[body],
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .map(drop)
}

#[test]
fn compiled_adapter_roles_pass_the_code_scan() {
    let (compiled, body) = adapter();
    let context = compiled.program.receiver_contexts[body].clone().unwrap();
    let result = context.protocol_result.as_ref().unwrap();
    let roles = &compiled.shapes[body].roles;
    assert_eq!(context.receiver_meaning, 0);
    assert_eq!(result.meaning + 1, roles.len());
    assert_eq!(result.arity, compiled.program.bodies[body].arity);
    assert_eq!((roles[0], roles[result.meaning]), (RECEIVER, CALLABLE));
    assert_eq!(scan(&compiled, body), Ok(()));
}

#[test]
fn actual_adapter_closures_check_their_witness_kinds() {
    let (compiled, body) = adapter();
    let shapes = compiled
        .shapes
        .iter()
        .map(|shape| Some(Rc::clone(shape)))
        .collect::<Vec<_>>();
    let hidden = compiled.program.bodies[body].hidden.len();
    let callable = arrow(Type::Unit, arrow(Type::Unit, Type::Unit));
    let context = |receiver: Type, callable: Type| {
        let mut meanings = vec![Type::Unit; hidden];
        meanings[0] = receiver;
        meanings[hidden - 1] = callable;
        let closure = crate::value::Closure {
            body,
            captures: Vec::new(),
            meanings,
            filled: Vec::new(),
            guards: Vec::new(),
        };
        closure_context(
            &compiled.program,
            &shapes,
            &closure,
            None,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .map(drop)
    };
    assert_eq!(context(Type::Unit, callable.clone()), Ok(()));
    let refused = Err(RunError::InvalidInputReference {
        at: Locator {
            body: Some(body),
            ..Locator::default()
        },
    });
    // An unresolved receiver: the VM's call-context projection could not
    // resolve it either, so it is refused here, before any effect.
    for receiver in
        [Type::Number(1.into()), Type::Parameter(9), Type::Session(0)]
    {
        assert_eq!(context(receiver, callable.clone()), refused);
    }
    assert_eq!(context(Type::Unit, arrow(Type::Unit, Type::Unit)), refused);
}

#[test]
fn code_scan_refuses_receiver_contexts_that_disagree_with_roles() {
    let invalid = |result: Result<(), RunError>| {
        assert!(
            matches!(result, Err(RunError::InvalidReference { .. })),
            "{result:?}"
        );
    };
    let (base, body) = adapter();
    let last = base.shapes[body].roles.len() - 1;
    let edits: [&dyn Fn(&mut crate::mir::ReceiverContext); 5] = [
        // Receiver at the callable, or out of range.
        &|context| context.receiver_meaning = last,
        &|context| context.receiver_meaning = last + 1,
        // Callable at the receiver, out of range, or a wrong arity.
        &|context| context.protocol_result.as_mut().unwrap().meaning = 0,
        &|context| {
            context.protocol_result.as_mut().unwrap().meaning = last + 1;
        },
        &|context| context.protocol_result.as_mut().unwrap().arity += 1,
    ];
    for edit in edits {
        let (mut compiled, _) = adapter();
        edit(compiled.program.receiver_contexts[body].as_mut().unwrap());
        invalid(scan(&compiled, body));
    }
    // A callable role the context no longer names.
    let (mut compiled, _) = adapter();
    compiled.program.receiver_contexts[body]
        .as_mut()
        .unwrap()
        .protocol_result = None;
    invalid(scan(&compiled, body));
    // A role record that no longer matches its context.
    for (position, role) in
        [(0, PLAIN), (0, CALLABLE), (last, PLAIN), (last, LENGTH)]
    {
        let (mut compiled, _) = adapter();
        Rc::get_mut(&mut compiled.shapes[body]).unwrap().roles[position] = role;
        invalid(scan(&compiled, body));
    }
}
