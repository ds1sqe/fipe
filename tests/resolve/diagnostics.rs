//! Diagnostics and hints for unchecked source forms.

use super::*;

/// A form the parser accepts and the checker cannot check yet is
/// one error that names it, never a panic and never silence.
#[test]
fn each_unchecked_form_is_reported_once() {
    use Unchecked as U;
    for text in [
        "pair = (1, 2)",
        "f = (a, b) => a",
        "f: I64 * I64 -> I64 = p => 1",
    ] {
        ok(text);
    }
    for (text, form, spelling) in [
        ("n = 10ms", U::Affix, "10ms"),
        ("r = re\"a+b\"i", U::Affix, "re\"a+b\"i"),
        ("f = n => n | { 0r7 => 1, _ => 0 }", U::Affix, "0r7"),
    ] {
        let reason = Reason::NotYetChecked { form };
        assert_eq!(errors(text), [(reason, Some(spelling))], "{text}");
    }
    for text in [
        "type U8: Integer where self <= 255",
        "type Odd\nwhere self % 2 == 1",
        "type Range { lo: I64 } where 0 <= self.lo",
        "f: I64 & U8 -> I64 = n => n",
        "f: !I64 -> I64 = n => 1",
        "f = n => n | { I64 m => m, _ => 0 }",
    ] {
        ok(text);
    }
    for text in [
        "type Pair<A, B> { first: A, second: B }",
        "f: Vec<8> -> I64 = n => 1",
        "f: [I64; n] -> I64 = a => 1",
        "f: (I64 & U8) * !I64 -> I64 = p => 1",
    ] {
        ok(text);
    }
    // `b"…"` stays bytes until the prelude claims its prefix.
    ok("b = b\"\\xFF\"");
}

/// A lowercase numeric name earns the hint of its uppercase type; a
/// misspelled uppercase one is unknown.
#[test]
fn a_lowercase_numeric_type_earns_its_hint() {
    assert_eq!(
        errors("x: i64 = 1"),
        [(
            Reason::NumericName {
                upper: "I64".into()
            },
            Some("i64")
        )]
    );
    assert_eq!(
        errors("g: I46 -> I46 = x => x"),
        [
            (Reason::UnknownType, Some("I46")),
            (Reason::UnknownType, Some("I46"))
        ]
    );
    ok("f: a -> a = x => x\nn: I64 = 1");
}
