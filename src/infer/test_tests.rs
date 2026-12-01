use crate::typed::files::FileCache;
extern crate std;
use super::*;

const HEADER: &str = "pub type Tagged<T>: Integer where self < 10\npub type M<T> { pub token: T }\nimpl M { op: Tagged<T> -> (self: Self) -> Integer }\n";
const MAIN: &str = "use methods\nget = m => m.op\nf = get (methods.M 7)\nf 3\n";

#[test]
fn closed_row_test_discovery_preserves_existing_caller_obligations() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("methods", HEADER).unwrap();
    let module = crate::parse::parse(crate::lex::lex(MAIN)).unwrap();
    let resolved =
        crate::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        crate::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let caller =
        crate::parse::parse(crate::lex::lex("plus = x y => x + y")).unwrap();
    let caller_resolved =
        crate::resolve::resolve(&caller, &declarations, &[]).unwrap();
    let caller_typed =
        crate::infer::infer(&caller, &caller_resolved, &declarations, &[])
            .unwrap();
    let mut frame = crate::frame::Frame::default();
    frame.accept(caller, caller_resolved, &caller_typed);
    let current = crate::parse::parse(crate::lex::lex("plus")).unwrap();
    let (resolved, errors) = crate::resolve::resolve_in(
        &current,
        &declarations,
        &[],
        Some(&frame.accepted),
    );
    assert!(errors.is_empty());
    let cache = FileCache::default();
    let mut infer = Infer::new(
        &current,
        &resolved,
        &declarations,
        &[],
        Some(&frame),
        &[],
        &cache,
    );
    let site = crate::token::Span { start: 0, end: 4 };
    let _callee = infer.local(site, current.span);
    assert!(
        !infer.state.obligations.is_empty(),
        "real accepted generic plus instantiates its Add obligation"
    );
    let count = infer.state.subst.count();
    let before: Vec<_> = (0..count)
        .map(|id| infer.apply(&Type::Var(crate::types::Var(id))))
        .collect();
    let snapshot_obligations = |infer: &Infer<'_>| {
        infer
            .state
            .obligations
            .iter()
            .map(|owed| {
                (
                    owed.obligation.clone(),
                    owed.span,
                    owed.solved,
                    owed.assumed,
                    owed.literal.is_some(),
                    owed.literal_argument,
                )
            })
            .collect::<Vec<_>>()
    };
    let owed = snapshot_obligations(&infer);
    infer.record_dispatch_input_tests(&typed.dispatch);
    assert!(infer.state.errors.is_empty());
    assert_eq!(
        (0..count)
            .map(|id| infer.apply(&Type::Var(crate::types::Var(id))))
            .collect::<Vec<_>>(),
        before
    );
    assert_eq!(snapshot_obligations(&infer), owed);
    assert!(infer.state.tests.iter().any(|test| test.origin == Origin::Host("methods".into())
        && matches!(&test.owner, Type::Named { name, .. } if name.name == "Tagged") && test.expression.is_some()));
    let tests = infer.state.tests.len();
    infer.record_dispatch_input_tests(&typed.dispatch);
    assert_eq!(
        infer.state.tests.len(),
        tests,
        "cached repeat does not duplicate owner tests"
    );
    assert_eq!(snapshot_obligations(&infer), owed);
}

#[test]
fn invalid_declared_row_input_test_is_a_check_error() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("methods", &HEADER.replace("self < 10", "self + True"))
        .unwrap();
    let module = crate::parse::parse(crate::lex::lex(MAIN)).unwrap();
    let errors = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap_err();
    assert!(errors.iter().any(|error| matches!(error,
        crate::check::Error::Type(crate::infer::Error { reason: crate::infer::Reason::DeclarationValue { name, origin, .. }, .. })
        if name == "Tagged" && *origin == Origin::Host("methods".into()))));
}
