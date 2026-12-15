//! Rechecking source declarations and defaults through bound names.

use super::*;

#[test]
fn source_owned_defaults_annotations_and_written_constructors_recheck() {
    let mut sources = SMALL.to_vec();
    sources[2].text = r#"use path
pub type Defaulted { pub p: path.Path = (path.Path "field") }
pub type Written { pub p: path.Path }
impl Written { s => Self { p: path.Path s } }
pub read: path.Path -> String = p => p.text"#;
    let input = prepared(&sources, &[ROW]).unwrap();
    assert_eq!(
        run(&input, "use std.env\nenv.read (env.Defaulted {}).p"),
        Value::text("field")
    );
    assert_eq!(
        run(&input, "use std.env\nenv.read (env.Written \"written\").p"),
        Value::text("written")
    );
    let mut session = Session::with_prepared(input);
    line(&mut session, "use std.env");
    line(&mut session, "first = env.Defaulted {}");
    line(&mut session, "second = env.Written \"written\"");
    line(&mut session, "env.read second.p");
}

const FIELD_DEFAULT: (&str, &str) = (
    "use o.value\npub type R { pub n: Integer = value }",
    "use h.R\n(R {}).n",
);
const WRITTEN_VALUE: (&str, &str) =
    ("use o.value\npub seed: Integer = value", "use h.seed\nseed");
const WRITTEN_CONSTRUCTOR: (&str, &str) = (
    "use o.value\npub type W { pub n: Integer }\nimpl W { s => Self { n: value } }",
    "use h.W\n(W 1).n",
);
const TYPE_DEFAULT: (&str, &str) = (
    "use o.T\npub type R { pub t: T = T {} }",
    "use h.R\n(R {}).t.n",
);
const GROUP_DEFAULT: (&str, &str) = (
    "use o.value\npub type A { pub n: Integer }\nimpl A { f: () -> Integer = _ => entry 7 }\npub entry: (seed: Integer) -> (n: Integer = value) -> Integer",
    "use h\nh.A.f ()",
);

fn declared_recheck(
    (host, main): (&str, &str),
    defines: bool,
) -> [Outcome<Result<Value, Fault>>; 2] {
    let mut declarations = Declarations::new();
    declarations.module("h", host).unwrap();
    let mut results = Vec::new();
    for bound in [false, true] {
        let owner = match (defines, bound) {
            (false, false) => "pub use t.value\npub use t.T",
            (false, true) => "pub use leaf.value\npub use leaf.T",
            (true, false) => "use t.value as v\npub value = v\npub type T { pub n: Integer = v }",
            (true, true) => "use leaf.value as v\npub value = v\npub type T { pub n: Integer = v }",
        };
        let sources = [
            Source {
                name: "o",
                text: owner,
                dependencies: &["t"],
            },
            Source {
                name: "t",
                text: "pub value = 7\npub type T { pub n: Integer = 3 }",
                dependencies: &[],
            },
        ];
        let row = [Binding {
            owner: "o",
            local: "leaf",
            target: "t",
        }];
        let input = library::prepare_bound(
            &sources,
            &["o"],
            &declarations,
            LIMITS,
            if bound { &row } else { &[] },
        )
        .unwrap();
        let module = parse(lex(main)).unwrap();
        let unit = check::check_prepared_at(
            &module,
            &input,
            check::Options::default(),
            None,
        )
        .unwrap();
        let script = Machine::new(Some(1_000_000)).run(&check::program(&unit));
        let mut session = Session::with_prepared(input);
        let mut machine = Machine::new(Some(1_000_000));
        let mut session_result = Outcome::Done(Ok(Value::Unit));
        for source in main.lines() {
            if let Some(unit) = line(&mut session, source).unit {
                session_result = machine.run(&check::program(&unit));
            }
        }
        assert_eq!(script, session_result);
        results.push([script, session_result]);
    }
    assert_eq!(results[0], results[1], "bound and raw differ");
    results.pop().unwrap()
}

#[test]
fn declaration_field_default_follows_bound_reexport() {
    for outcome in declared_recheck(FIELD_DEFAULT, false) {
        assert_eq!(outcome, Outcome::Done(Ok(Value::Int(7))));
    }
}

#[test]
fn declaration_written_value_follows_bound_reexport() {
    for outcome in declared_recheck(WRITTEN_VALUE, false) {
        assert_eq!(outcome, Outcome::Done(Ok(Value::Int(7))));
    }
}

#[test]
fn declaration_constructor_group_follows_bound_reexport() {
    for outcome in declared_recheck(WRITTEN_CONSTRUCTOR, false) {
        assert_eq!(outcome, Outcome::Done(Ok(Value::Int(7))));
    }
}

#[test]
fn declaration_type_default_follows_bound_reexport() {
    for outcome in declared_recheck(TYPE_DEFAULT, false) {
        assert_eq!(outcome, Outcome::Done(Ok(Value::Int(3))));
    }
}

#[test]
fn declaration_group_call_default_follows_bound_reexport() {
    for outcome in declared_recheck(GROUP_DEFAULT, false) {
        assert!(matches!(outcome,
            Outcome::Request(fipe::embed::Request::Call { arguments, .. })
            if arguments == [Value::Int(7), Value::Int(7)]));
    }
}

#[test]
fn declaration_rechecks_keep_owner_defined_names() {
    for case in [
        FIELD_DEFAULT,
        WRITTEN_VALUE,
        WRITTEN_CONSTRUCTOR,
        TYPE_DEFAULT,
    ] {
        for outcome in declared_recheck(case, true) {
            assert_eq!(outcome, Outcome::Done(Ok(Value::Int(7))));
        }
    }
    for outcome in declared_recheck(GROUP_DEFAULT, true) {
        assert!(matches!(outcome,
            Outcome::Request(fipe::embed::Request::Call { arguments, .. })
            if arguments == [Value::Int(7), Value::Int(7)]));
    }
}
