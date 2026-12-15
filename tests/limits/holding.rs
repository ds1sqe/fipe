//! Holding widths, representation and compatibility.

use super::*;

#[test]
fn holding_fit_and_agreement() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type Flag: Bool & Bits<1>",
        "type Mode: Size<1> { read: Flag, write: Flag, exec: Flag }",
        "type Pixel { rgb: [U8; 3] }",
    ] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
    }
    for text in [
        "type Odd8: Integer & Bits<8>",
        "b: Bool & Bits<8> & Bits<16> = True",
        "type Nib: U8 & Bits<4>",
    ] {
        assert_ne!(line(&mut session, text).diagnostics, [], "{text}");
    }
}

#[test]
fn holding_widths_are_type_facts_not_value_ranges() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("pixels", "pub rgb: [U8; 3]").unwrap();
    let mut session = fipe::session::Session::new(declarations);
    for text in [
        "use pixels",
        "rgb = pixels.rgb",
        "type Flag: Bool & Bits<1>",
        "type Mode: Size<1> { read: Flag, write: Flag, exec: Flag }",
        "m = Mode -read -write=False -exec",
        "type Byte: Integer & Bits<8> where 0 <= self, self <= 255",
    ] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
    }
    for (text, expected) in
        [("rgb", "held Size<3>"), ("m", "held Size<1>, 3 of 8 bits")]
    {
        let report = line(&mut session, text);
        let fipe::ast::Entry::Line(id) =
            report.module.as_ref().unwrap().entries[0]
        else {
            panic!()
        };
        assert_eq!(
            report
                .typed
                .unwrap()
                .known(id)
                .unwrap()
                .holding
                .as_ref()
                .unwrap()
                .to_string(),
            expected
        );
    }
    for text in ["type Clash: U8 & U16", "type TooBig: Integer & Bits<8> where -129 <= self, self <= 127", "type Huge: Integer & Bits<64> where 0 <= self, self <= 18446744073709551616", "type Payload: Bits<8> { A(x: U8), B }"] {
        assert_ne!(line(&mut session, text).diagnostics, [], "{text}");
    }
    assert_eq!(line(&mut session, "type Fits: Integer & Bits<65> where 0 <= self, self <= 18446744073709551616").diagnostics, []);
}

#[test]
fn holding_fit_ignores_member_limit_order() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "type Flag2: Show & Bool & Bits<1>").diagnostics,
        []
    );
}

#[test]
fn nested_instantiations_must_fit_their_holdings() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "type Packed<T>: Bits<8> { v: T }").diagnostics,
        []
    );
    for text in [
        "f: Packed<U16> -> Integer = _ => 1",
        "xs: Vec<Packed<U16>> = []",
    ] {
        assert_ne!(line(&mut session, text).diagnostics, [], "{text}");
    }
}

#[test]
fn unit_and_timed_types_keep_holdings() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in ["t: U8 * () = (1, ())", "f: Compile & F64 = 1.5"] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, []);
        let fipe::ast::Entry::Line(id) = report.module.unwrap().entries[0]
        else {
            panic!()
        };
        assert!(
            report.typed.unwrap().known(id).unwrap().holding.is_some(),
            "{text}"
        );
    }
}

#[test]
fn type_printer_preserves_grouping() {
    use fipe::{resolve::Origin, types::Type};
    let integer = Type::named(Origin::Prelude, "Integer", vec![]);
    let function = Type::function(integer.clone(), integer.clone());
    let both = Type::Both(vec![
        Type::named(Origin::Prelude, "Compile", vec![]),
        function,
    ]);
    assert_eq!(both.to_string(), "Compile & (Integer -> Integer)");
    let negated = Type::Not(Box::new(Type::Either(vec![
        integer,
        Type::named(Origin::Prelude, "String", vec![]),
    ])));
    assert_eq!(negated.to_string(), "!(Integer | String)");
}

#[test]
fn holding_only_types_have_no_implicit_gate() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "type Flag: Bool & Bits<1>").diagnostics,
        []
    );
    assert!(
        matches!(&line(&mut session, "Flag True").diagnostics[..], [fipe::session::Diagnostic::Resolve(fipe::resolve::Error { reason: fipe::resolve::Reason::NoGate { name }, .. })] if name == "Flag")
    );
}
