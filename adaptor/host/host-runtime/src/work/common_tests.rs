use super::*;
use fipe_embed::embed::Outcome;
use fipe_semantic::decl;
use fipe_session::session;
use fipe_value::value;

#[test]
fn work_refusals_keep_their_program_labels() {
    for (reason, label) in [
        (Refusal::Source, "Source"),
        (Refusal::Profile, "Profile"),
        (Refusal::Context, "Context"),
        (Refusal::Busy, "Busy"),
        (Refusal::from(AccountingError::Exhausted), "Exhausted"),
        (Refusal::Limit, "Limit"),
        (Refusal::Name, "Name"),
        (Refusal::Type, "Type"),
        (Refusal::Issuer, "Issuer"),
        (Refusal::Key, "Key"),
        (Refusal::Session, "Session"),
        (Refusal::Grant, "Grant"),
        (Refusal::Closed, "Closed"),
        (Refusal::Setup, "Setup"),
        (Refusal::Association, "Association"),
        (Refusal::Input, "Input"),
        (Refusal::Member, "Member"),
        (Refusal::Range, "Range"),
        (Refusal::Stale, "Stale"),
        (Refusal::Clock, "Clock"),
        (
            Refusal::from(AccountingError::Budget(Dimension::PhysicalJobs)),
            "Budget(PhysicalJobs)",
        ),
    ] {
        assert_eq!(reason.label(), label);
    }
}

#[test]
fn selection_replies_quote_the_callers_text() {
    for (text, label) in [
        (
            "io requires native-io",
            r#"Selection("io requires native-io")"#,
        ),
        (
            "app.work requires native-io",
            r#"Selection("app.work requires native-io")"#,
        ),
        (
            "app.data requires data",
            r#"Selection("app.data requires data")"#,
        ),
        ("", r#"Selection("")"#),
        (
            "a b\tété ' \" \\\n e\u{301}\r\0 42",
            r#"Selection("a b\tété ' \" \\\n e\u{301}\r\0 42")"#,
        ),
    ] {
        assert_eq!(Refusal::Selection(text).label(), label);
    }
}

#[test]
fn scoped_input_refuses_ordinary_graphs_before_charging_tasks() {
    let mut context = Context::default();
    let checked = context.prepare("{ x => x }").unwrap();
    let mut host = Host::with_limits(Limits::default()).unwrap();
    let mut scope = host.scope(Limits::default()).unwrap();
    for input in [
        Value::Int(7),
        Value::Unit,
        Value::seq(vec![Value::Int(1)]),
        Value::Tuple(Rc::new(vec![])),
        Value::Tuple(Rc::new(vec![Value::Int(1)])),
        Value::Tuple(Rc::new(vec![Value::Int(1), Value::Int(2)])),
        Value::Tuple(Rc::new(vec![Value::Tuple(Rc::new(vec![])), Value::Unit])),
    ] {
        assert_eq!(
            scope
                .execute(
                    &mut context,
                    &mut host,
                    &checked,
                    Some(input),
                    OperationOptions::None,
                )
                .err(),
            Some(Refusal::Input),
        );
    }
    assert_eq!(host.accounting().unwrap().live(Dimension::Tasks), 0);
    assert_eq!(scope.status().tasks, 0);
}

#[test]
fn scoped_input_preserves_resource_identity_refusals() {
    let mut declarations = decl::Declarations::new();
    declarations
        .module("test", "pub type resource Token\npub token: () -> Token")
        .unwrap();
    let mut session = session::Session::new(declarations);
    let Outcome::Done(report) = session.line("test.token ()") else {
        panic!("checked resource witness")
    };
    let witness = value::resource::ResourceType::registered(
        &report.unit.unwrap().tables(),
        "test",
        "Token",
    )
    .unwrap();
    let mut context = Context::default();
    let checked = context.prepare("{ x => x }").unwrap();
    let mut host = Host::with_limits(Limits::default()).unwrap();
    let mut scope = host.scope(Limits::default()).unwrap();
    let state = host.state.borrow();
    let key = [state.generation.to_le_bytes(), 0_u64.to_le_bytes()].concat();
    let previous_key = [0_u64.to_le_bytes(), 0_u64.to_le_bytes()].concat();
    let foreign = ResourceDomain::new().issue(&witness, Rc::from(key.clone()));
    let unregistered = state.domain.issue(&witness, Rc::from(key));
    let cases = [
        (foreign.clone(), Refusal::Issuer),
        (
            ResourceDomain::new().issue(&witness, Rc::from(&b"bad"[..])),
            Refusal::Issuer,
        ),
        (
            state.domain.issue(&witness, Rc::from(&b"bad"[..])),
            Refusal::Key,
        ),
        (
            state.domain.issue(&witness, Rc::from(previous_key)),
            Refusal::Session,
        ),
        (unregistered.clone(), Refusal::Type),
        (
            Value::Tuple(Rc::new(vec![unregistered, foreign.clone()])),
            Refusal::Type,
        ),
        (
            Value::Tuple(Rc::new(vec![foreign.clone(), foreign.clone()])),
            Refusal::Issuer,
        ),
        (
            Value::Tuple(Rc::new(vec![foreign.clone(), Value::Unit])),
            Refusal::Input,
        ),
        (Value::Tuple(Rc::new(vec![foreign; 3])), Refusal::Input),
    ];
    drop(state);
    for (input, expected) in cases {
        assert_eq!(
            scope
                .execute(
                    &mut context,
                    &mut host,
                    &checked,
                    Some(input),
                    OperationOptions::None,
                )
                .err(),
            Some(expected),
        );
    }
    assert_eq!(host.accounting().unwrap().live(Dimension::Tasks), 0);
    assert_eq!(scope.status().tasks, 0);
}

#[cfg(feature = "data")]
#[test]
fn scoped_input_refuses_data_resources_with_the_original_issuer_error() {
    use crate::data::{DataGrants, DataLimits, SharedRecord};
    let record = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
    let mut host = Host::with_limits(Limits::default()).unwrap();
    host.register_data(
        "r",
        record
            .attach(DataGrants {
                schema: true,
                read: true,
                write: true,
                atomic: true,
            })
            .unwrap()
            .0,
    )
    .unwrap();
    let mut context = Context::default();
    let checked = context.prepare("{ x => x }").unwrap();
    let mut scope = host.scope(Limits::default()).unwrap();
    for source in [
        "data.record \"r\"",
        "data.field (data.record \"r\") \"counter\"",
    ] {
        let resource = context.prepare(source).unwrap();
        let (_, Progress::Done(Ok(input))) =
            context.execute(&mut host, &resource, None).unwrap()
        else {
            panic!("data resource")
        };
        assert_eq!(
            scope
                .execute(
                    &mut context,
                    &mut host,
                    &checked,
                    Some(input),
                    OperationOptions::None,
                )
                .err(),
            Some(Refusal::Issuer),
        );
    }
    assert_eq!(host.accounting().unwrap().live(Dimension::Tasks), 0);
    assert_eq!(scope.status().tasks, 0);
}

#[test]
fn pure_scoped_execution_releases_accounting_without_native_work() {
    let mut context = Context::default();
    let checked = context.prepare("40 + 2").unwrap();
    let mut host = Host::with_limits(Limits::default()).unwrap();
    let retirement = host.retirement();
    let mut scope = host.scope(Limits::default()).unwrap();
    let (task, _) = scope
        .execute(
            &mut context,
            &mut host,
            &checked,
            None,
            OperationOptions::None,
        )
        .unwrap();
    let mut completed = false;
    for _ in 0..100 {
        if let ScopedProgress::Done(report) =
            scope.observe(&mut host, &task).unwrap()
        {
            assert!(matches!(
                report.end,
                TaskEnd::Computed {
                    value: Value::Int(42),
                    ..
                }
            ));
            assert_eq!(report.publications, 1);
            completed = true;
            break;
        }
    }
    assert!(completed);
    assert!(matches!(scope.join(&mut host).unwrap(), Join::Done(_)));
    assert_eq!(retirement.physical(), 0);
    assert_eq!(retirement.drive().pending, 0);
    assert_eq!(scope.accounting().live(Dimension::Tasks), 1);
    drop(scope);
    assert_eq!(host.accounting().unwrap().live(Dimension::Tasks), 0);
    assert!(context.reset(&mut host).unwrap().is_empty());
    drop(host);
    assert_eq!(retirement.accounting().unwrap().live(Dimension::Tasks), 0);
}

#[test]
fn scope_cancellation_and_deadlines_need_no_io_facet() {
    let mut context = Context::default();
    let checked = context.prepare("42").unwrap();
    let mut host = Host::with_limits(Limits::default()).unwrap();
    host.grant_cancel(true);
    for timed_out in [false, true] {
        let mut scope = host.scope(Limits::default()).unwrap();
        let options = if timed_out {
            OperationOptions::After(Duration::ZERO)
        } else {
            OperationOptions::None
        };
        let (task, _) = scope
            .execute(&mut context, &mut host, &checked, None, options)
            .unwrap();
        if !timed_out {
            scope.cancel(&mut host).unwrap();
        }
        let ScopedProgress::Done(report) =
            scope.observe(&mut host, &task).unwrap()
        else {
            panic!("stopped task")
        };
        assert!(matches!(
            (timed_out, report.end),
            (true, TaskEnd::TimedOut { .. })
                | (false, TaskEnd::Cancelled { .. })
        ));
        assert_eq!(report.publications, 1);
        assert_eq!(scope.status().physical, 0);
        assert!(matches!(scope.join(&mut host).unwrap(), Join::Done(_)));
    }
}
