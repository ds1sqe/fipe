use fipe::{admission::RunError, value::Value};
use fipe_env_host_proof::{run, script, Environment, MEMBERS};

#[test]
fn supplied_arguments_belong_to_each_invocation() {
    let code = script("use std.env\nshow (env.args ())");
    for (args, expected) in [
        (&["input.csv"][..], r#"Ok ["input.csv"]"#),
        (&["second.csv"], r#"Ok ["second.csv"]"#),
        (&[], "Ok []"),
    ] {
        let mut host = Environment::new(args, None);
        assert_eq!(
            run(&mut host, &["args"], &code).unwrap(),
            Value::text(expected)
        );
        assert_eq!(host.calls, 1);
    }
}

#[test]
fn get_observes_live_values_and_current_permissions() {
    let mut host = Environment::default();
    host.rows = Some(vec![("FIXTURE_A", "one"), ("EMPTY", "")]);
    host.readable = &["FIXTURE_A", "EMPTY", "FIXTURE_MISSING"];
    let code = script(
        r#"use std.env
[show (env.get "FIXTURE_A"), show (env.get "EMPTY"), show (env.get "FIXTURE_MISSING")]"#,
    );
    let original = run(&mut host, &["get"], &code).unwrap();
    assert_eq!(host.reads, 3);
    host.rows.as_mut().unwrap()[0].1 = "two";
    let results = |present: &str| {
        Value::seq(vec![
            Value::text(present),
            Value::text(r#"Ok (Just "")"#),
            Value::text("Ok Nothing"),
        ])
    };
    assert_eq!(
        run(&mut host, &["get"], &code).unwrap(),
        results(r#"Ok (Just "two")"#)
    );
    assert_eq!(original, results(r#"Ok (Just "one")"#));
    host.readable = &[];
    assert_eq!(
        run(&mut host, &["get"], &code).unwrap(),
        Value::seq(vec![Value::text("Err Denied"); 3])
    );
    host.rows = None;
    assert_eq!(
        run(&mut host, &["get"], &code).unwrap(),
        Value::seq(vec![Value::text("Err Unavailable"); 3])
    );
    assert_eq!(host.reads, 6);
}

#[test]
fn vars_sorts_the_current_rows_and_refuses_duplicate_names() {
    let code = script("use std.env\nshow (env.vars ())");
    let mut host = Environment::default();
    host.rows = Some(vec![("B", "b"), ("A", "a")]);
    host.enumerate = true;
    let original = run(&mut host, &["vars"], &code).unwrap();
    host.rows.as_mut().unwrap().push(("B", "another"));
    assert_eq!(
        run(&mut host, &["vars"], &code).unwrap(),
        Value::text("Err InvalidName")
    );
    host.rows.as_mut().unwrap()[2] = ("C", "c");
    assert_eq!(
        run(&mut host, &["vars"], &code).unwrap(),
        Value::text(r#"Ok [("A", "a"), ("B", "b"), ("C", "c")]"#)
    );
    assert_eq!(original, Value::text(r#"Ok [("A", "a"), ("B", "b")]"#));
    host.enumerate = false;
    host.readable = &["A"];
    assert_eq!(
        run(&mut host, &["vars"], &code).unwrap(),
        Value::text("Err Denied")
    );
    assert_eq!(host.reads, 3);
}

#[test]
fn cwd_uses_the_supplied_base_with_only_one_handler() {
    let code = script(
        r#"use std.env
use std.path
env.cwd () | { Ok p => [path.text p, show (path.name p)], Err _ => fault "cwd failed" }"#,
    );
    let mut host = Environment::new(&[], Some("workspace/./data"));
    host.cwd_granted = true;
    assert_eq!(
        run(&mut host, &["cwd"], &code).unwrap(),
        Value::seq(vec![
            Value::text("workspace/./data"),
            Value::text(r#"Just "data""#)
        ])
    );
    assert_eq!(host.calls, 1);
}

#[test]
fn missing_member_refuses_before_an_earlier_installed_call() {
    for (missing, call) in MEMBERS.into_iter().zip([
        "env.args ()",
        r#"env.get "KEY""#,
        "env.vars ()",
        "env.cwd ()",
    ]) {
        let first = if missing == "args" {
            "env.vars ()"
        } else {
            "env.args ()"
        };
        let code = script(&format!("use std.env\n({first}, {call})"));
        let others: Vec<_> =
            MEMBERS.into_iter().filter(|m| *m != missing).collect();
        let mut host = Environment::default();
        assert!(
            matches!(
                run(&mut host, &others, &code),
                Err(RunError::MissingMember { .. })
            ),
            "{missing}"
        );
        assert_eq!(host.calls, 0, "{missing}");
    }
}

#[test]
fn invalid_or_oversized_supplied_data_returns_typed_errors() {
    let code = script(
        r#"use std.env
[show (env.args ()), show (env.get "BAD="), show (env.get "A"), show (env.vars ()), show (env.cwd ())]"#,
    );
    let args = ["bad\0arg"];
    let mut host = Environment::new(&args, Some("bad\0base"));
    host.cwd_granted = true;
    host.rows = Some(vec![("A", "one"), ("A", "two")]);
    host.readable = &["A", "BAD="];
    host.enumerate = true;
    let expected = |items: &[&str]| {
        Value::seq(items.iter().map(|item| Value::text(item)).collect())
    };
    assert_eq!(
        run(&mut host, &MEMBERS, &code).unwrap(),
        expected(&[
            "Err InvalidText",
            "Err InvalidName",
            "Err InvalidName",
            "Err InvalidName",
            "Err InvalidPath"
        ])
    );

    let text = "a".repeat(65_537);
    let args = [text.as_str()];
    let mut host = Environment::new(&args, Some(&text));
    host.cwd_granted = true;
    host.rows = Some(vec![("A", &text)]);
    host.readable = &["A"];
    host.enumerate = true;
    assert_eq!(
        run(&mut host, &MEMBERS, &code).unwrap(),
        expected(&[
            "Err LimitExceeded",
            "Err Denied",
            "Err LimitExceeded",
            "Err LimitExceeded",
            "Err LimitExceeded"
        ])
    );
}
