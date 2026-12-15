//! Purity of limit tests through selected calls and constructors.

use super::*;

#[test]
fn purity_follows_called_and_passed_functions() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("cli", "pub port: Integer").unwrap();
    let mut session = fipe::session::Session::new(declarations);
    for text in [
        "use cli",
        "effect = n => cli.port + n",
        "alias = effect",
        "apply = f n => f n",
        "pure = n => n + 1",
        "answer = Compile (apply pure 2)",
        "root = Compile (sqrt 4.0)",
    ] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
    }
    for text in [
        "answer = Compile (effect 2)",
        "answer = Compile (alias 2)",
        "answer = Compile (apply effect 2)",
        "answer = Compile (sin 0.0)",
        "answer = Compile (log 1)",
    ] {
        assert_ne!(line(&mut session, text).diagnostics, [], "{text}");
    }
}

#[test]
fn operator_purity_uses_the_selected_meaning() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("cli", "pub port: Integer").unwrap();
    let mut session = fipe::session::Session::new(declarations);
    for text in [
        "use cli",
        "type V: Add { n: Integer }",
        "impl V: Add { add = other self => V cli.port }",
        "type P: Add { n: Integer }",
        "impl P: Add { add = other self => P (self.n + other.n) }",
    ] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
    }
    assert_ne!(
        line(&mut session, "bad = Compile ((V 1) + (V 2))").diagnostics,
        []
    );
    assert_eq!(
        line(&mut session, "good = Compile ((P 1) + (P 2))").diagnostics,
        []
    );
}

#[test]
fn prelude_calls_follow_claim_member_purity() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("cli", "pub port: Integer").unwrap();
    let mut session = fipe::session::Session::new(declarations);
    for text in [
        "use cli",
        "type V: Zero & Add { x: Integer }",
        "impl V: Add { add = o self => V (self.x + o.x + cli.port) }",
        "impl V: Zero { zero = V 0 }",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, [], "{text}");
    }
    assert_ne!(
        line(&mut session, "y: Compile & V = sum [V 1, V 2]").diagnostics,
        []
    );
}

#[test]
fn impure_limit_tests_are_check_errors() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("cli", "pub port: Integer").unwrap();
    let mut session = fipe::session::Session::new(declarations);
    assert_eq!(line(&mut session, "use cli").diagnostics, []);
    for text in [
        "type T: Integer where (log self) > 0",
        "type T: Integer where self > cli.port",
    ] {
        assert_ne!(line(&mut session, text).diagnostics, [], "{text}");
    }
}

const MEMBER_PURITY_CASES: &[(&str, &str, &str, &[&str])] = &[
    (
        "Eq",
        "eq",
        "self other => $n == other.n",
        &[
            "(W (K 1)) == (W (K 1))",
            "(Other 1) == (Other 1)",
            "(Just (K 1)) == (Just (K 1))",
            "(make 1) == (make 1)",
            "([K 1, K 1] | count | len) > 0",
        ],
    ),
    (
        "Ord",
        "cmp",
        "self other => $n.cmp other.n",
        &[
            "(W (K 1)) <= (W (K 1))",
            "([K 1, K 1] | sort | len) > 0",
            "([1, 2] | sort -by (x => K x) | len) > 0",
        ],
    ),
    (
        "Show",
        "show",
        "self => (show $n)",
        &["((W (K 1)).show | len) > 0", "((W (K 1)) | show | len) > 0"],
    ),
    (
        "Len",
        "len",
        "self => if $n > 0 { 1 } else { 0 }",
        &["((K 1) | len) > 0"],
    ),
];
#[test]
fn compile_phase_member_purity_follows_derived_and_native_calls() {
    for &(class, member, body, predicates) in MEMBER_PURITY_CASES {
        for impure in [false, true] {
            let mut declarations = fipe::decl::Declarations::new();
            declarations
                .module("host", "pub good: Integer -> Integer")
                .unwrap();
            let mut session = fipe::session::Session::new(declarations);
            let n = if impure {
                "(host.good self.n)"
            } else {
                "self.n"
            };
            let mut setup = vec![
                "use host".to_owned(),
                format!("type K: {class} {{ n: Integer }}"),
                format!(
                    "impl K: {class} {{ {member} = {} }}",
                    body.replace("$n", n)
                ),
            ];
            if class != "Len" {
                setup.push(format!("type W: {class} {{ inner: K }}"));
            }
            if class == "Eq" {
                setup.push("type Other: Eq { n: Integer }".to_owned());
                setup.push(
                    "make: Integer -> Result<K, Integer> = n => Ok (K n)"
                        .to_owned(),
                );
            }
            for entry in setup {
                assert_eq!(
                    line(&mut session, &entry).diagnostics,
                    [],
                    "{entry}"
                );
            }
            if class == "Ord" {
                let keyed = "Compile ([K 2, K 1] | sort -by (x => x.n) | len)";
                assert_eq!(
                    line(&mut session, keyed).diagnostics,
                    [],
                    "{keyed}"
                );
            }
            if class == "Len" {
                assert_eq!(
                    line(&mut session, "Compile (len [1, 2])").diagnostics,
                    []
                );
            }
            for (i, predicate) in predicates.iter().enumerate() {
                for (form, expected) in [
                    (
                        format!("type Gate{i}: Integer where {predicate}"),
                        "a limit test must be pure",
                    ),
                    (format!("Compile ({predicate})"), "is not pure"),
                    (
                        format!("x{i}: Compile & Bool = {predicate}"),
                        "is not pure",
                    ),
                ] {
                    let diagnostics = line(&mut session, &form).diagnostics;
                    if impure {
                        assert!(
                            format!("{diagnostics:?}").contains(expected),
                            "{form}: {diagnostics:?}"
                        );
                    } else {
                        assert_eq!(diagnostics, [], "{form}");
                    }
                }
            }
        }
    }
}

#[test]
fn derived_purity_includes_checked_members_from_host_modules() {
    for (operand, pure) in [("self.n", true), ("(good self.n)", false)] {
        let mut declarations = fipe::decl::Declarations::new();
        declarations.module("h", &format!(
            "pub good: Integer -> Integer\npub type K: Eq {{ pub n: Integer }}\nimpl K: Eq {{ eq: Self -> (self: Self) -> Bool = other self => {operand} == other.n }}"
        )).unwrap();
        let mut session = fipe::session::Session::new(declarations);
        for entry in [
            "use h",
            "type W: Eq { k: h.K }",
            "chk: Integer -> Bool = n => (W (h.K n)) == (W (h.K n))",
        ] {
            assert_eq!(line(&mut session, entry).diagnostics, [], "{entry}");
        }
        let diagnostics =
            line(&mut session, "type T: Integer where chk self").diagnostics;
        if pure {
            assert_eq!(diagnostics, []);
        } else {
            assert!(
                format!("{diagnostics:?}")
                    .contains("a limit test must be pure"),
                "{diagnostics:?}"
            );
        }
    }
}

#[test]
fn called_functions_keep_written_form_purity() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type Buf<T>: Sequence<T> { len: Integer }",
        "impl Buf<T>: Sequence<T> { sequence = slots => Self (log 1000) }",
        "make: Integer -> Buf<Integer> = x => [x]",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, [], "{text}");
    }
    assert_ne!(
        line(&mut session, "b: Compile & Buf<Integer> = make 1").diagnostics,
        []
    );
}

#[test]
fn written_constructors_follow_body_guard_and_default_purity() {
    for definition in [
        "impl C { n => Self { n: log n } }",
        "impl C { n if (log n) > 0 => Self n, _ => Self 0 }",
        "impl C { (n = (log 1)) => Self n }",
    ] {
        let mut session =
            fipe::session::Session::new(fipe::decl::Declarations::new());
        assert_eq!(line(&mut session, "type C { n: Integer }").diagnostics, []);
        assert_eq!(
            line(&mut session, definition).diagnostics,
            [],
            "{definition}"
        );
        assert_ne!(
            line(&mut session, "x: Compile & C = C 1").diagnostics,
            [],
            "{definition}"
        );
    }
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    // The pure constructor builds by braces, so the demand is prepared.
    for source in [
        "type C { n: Integer }",
        "impl C { n => Self { n: n } }",
        "x: Compile & C = C 1",
    ] {
        assert_eq!(line(&mut session, source).diagnostics, [], "{source}");
    }
}
