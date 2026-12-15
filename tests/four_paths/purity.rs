//! Compile demands and host effects during checking.

use super::*;

const IMPURE_EQ: [&str; 4] = [
    "use host",
    "type K: Eq { n: Integer }",
    "impl K: Eq { eq = self other => (host.good self.n) == other.n }",
    "type W: Eq { inner: K }",
];

#[test]
fn a_derived_limit_test_is_rejected_even_for_a_runtime_value() {
    for argument in ["1", "(host.good 1)"] {
        let call = format!("f {argument}");
        let mut entries = IMPURE_EQ.to_vec();
        entries.extend([
            "chk: Integer -> Bool = x => (W (K x)) == (W (K x))",
            "type Pos: Integer where chk self",
            "f: Pos -> Integer = n => n",
            &call,
        ]);
        assert_diagnostic(&entries, &["a limit test must be pure"]);
    }
}

#[test]
fn both_compile_demands_reject_impure_derived_members() {
    for demand in [
        "x = Compile ((W (K 1)) == (W (K 1)))",
        "x: Compile & Bool = (W (K 1)) == (W (K 1))",
    ] {
        let mut entries = IMPURE_EQ.to_vec();
        entries.push(demand);
        assert_diagnostic(
            &entries,
            &["timing requires compile", "is not pure"],
        );
    }
}

#[test]
fn a_host_request_during_literal_evaluation_names_the_host_and_literal() {
    let entries = [
        "use host",
        "type M: Literal { n: Integer }",
        "impl M: Literal { literal = f => M (host.good 3) }",
        "m: M = 5",
        "m.n",
    ];
    assert_diagnostic(
        &entries,
        &["the compile phase reached the host at host.good", "Literal"],
    );
    let text = entries.join("\n");
    let ast = fipe::parse::parse(fipe::lex::lex(&text)).unwrap();
    let errors = check::check(&ast, &header(), &[], check::Options::default())
        .unwrap_err();
    let start = text.rfind('5').unwrap();
    assert_eq!(
        errors,
        [check::Error::Compile {
            origin: fipe::resolve::Origin::This,
            span: fipe::token::Span {
                start,
                end: start + 1
            },
            what: check::Evaluated::Literal {
                meaning: String::from("M")
            },
            reason: fipe::value::Reason::Host(String::from(
                "the compile phase reached the host at host.good"
            )),
        }]
    );
}
