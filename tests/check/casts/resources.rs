//! Cast and construction restrictions for resources and opaque types.

use super::*;

#[test]
fn resource_types_exclude_automatic_codec_and_data_construction() {
    let mut host = Declarations::new();
    host.commands("pub type resource Table").unwrap();
    for source in [
        "x: Table = b\"x\"",
        "bytes = b\"x\"\nx: Table = bytes",
        "f = _ => b\"x\"\nx: Table = f ()",
        "x: Table = 1",
        "x: Table = \"x\"",
        "x = Table {}",
        "x = Table ()",
        "x = Table.default",
    ] {
        let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
        assert!(
            fipe::check::check(
                &module,
                &host,
                &[],
                fipe::check::Options::default()
            )
            .is_err(),
            "{source}"
        );
    }
    host.module("data", "pub type Table").unwrap();
    assert!(check("use data\nx: data.Table = b\"x\"", &host)
        .1
        .casts
        .iter()
        .flatten()
        .any(|c| c.row == CastRow::Codec));
}

#[test]
fn resource_supplied_operations_and_containing_alias_types_stay_legal() {
    let mut host = Declarations::new();
    host.commands("pub type resource Table\npub get: Table\nimpl Table: Read { read: String -> Result<Self, ParseError> }\nimpl Table: Default { default: Self }\nimpl Table: Show { show: Self -> String }").unwrap();
    for (source, row) in [
        ("x: Table = \"source\"", CastRow::Read),
        ("x: String = get", CastRow::Show),
    ] {
        let (_, typed, errors) = check(source, &host);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        assert!(typed.casts.iter().flatten().any(|c| c.row == row));
    }
    for source in [
        "f: Table -> Vec<Table> = x => [x]",
        "f: Table -> (() -> Table) = x => (_ => x)",
        "type Holder { value: Table }\nf: Table -> Holder = x => Holder x",
        "f = _ => Table.default",
        "f: () -> Vec<Table> = _ => Vec.default",
    ] {
        let (_, _, errors) = check(source, &host);
        assert!(errors.is_empty(), "{source}: {errors:?}");
    }
    let module = fipe::parse::parse(fipe::lex::lex("x = Compile get")).unwrap();
    let errors = fipe::check::check(
        &module,
        &host,
        &[],
        fipe::check::Options::default(),
    )
    .unwrap_err();
    assert!(errors.iter().any(|e| matches!(e, fipe::check::Error::Type(fipe::infer::Error { reason: fipe::infer::Reason::Limit { message }, .. }) if message.starts_with("timing requires compile") && message.contains("get"))), "{errors:?}");
}

#[test]
fn resource_aliases_cannot_restore_codec_but_packet_aliases_keep_it() {
    let mut host = Declarations::new();
    host.commands(
        "pub type resource Table\npub type resource Rd<A>\npub type Packet",
    )
    .unwrap();
    for (prefix, target, base) in [
        ("type Alias: Table where True\n", "Alias", "Table"),
        (
            "type Alias: Table where True\ntype Next: Alias where True\n",
            "Next",
            "Table",
        ),
        ("type Alias<A>: Rd<A> where True\n", "Alias<()>", "Rd<()>"),
    ] {
        let source = format!("{prefix}f: {target} -> {base} = x => x");
        let module = fipe::parse::parse(fipe::lex::lex(&source)).unwrap();
        fipe::check::check(
            &module,
            &host,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap();
        let source = format!("{prefix}bytes = b\"x\"\nx: {target} = bytes");
        let (_, typed, errors) = check(&source, &host);
        assert!(
            errors.iter().any(|e| matches!(
                e.reason,
                fipe::infer::Reason::Mismatch { .. }
                    | fipe::infer::Reason::Conversion { .. }
            )),
            "{source}: {errors:?}"
        );
        assert!(typed
            .casts
            .iter()
            .flatten()
            .all(|c| c.row != CastRow::Codec));
        let module = fipe::parse::parse(fipe::lex::lex(&source)).unwrap();
        assert!(fipe::check::check(
            &module,
            &host,
            &[],
            fipe::check::Options::default()
        )
        .unwrap_err()
        .iter()
        .any(|e| matches!(
            e,
            fipe::check::Error::Type(fipe::infer::Error {
                reason: fipe::infer::Reason::Mismatch { .. }
                    | fipe::infer::Reason::Conversion { .. },
                ..
            })
        )));
    }
    let (_, typed, errors) =
        check("type Alias: Packet where True\nx: Alias = b\"x\"", &host);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(typed
        .casts
        .iter()
        .flatten()
        .any(|c| c.row == CastRow::Codec));
}

#[test]
fn resource_record_syntax_also_rejects_ordinary_opaque_types() {
    for header in ["pub type Table", "pub type resource Table"] {
        let mut host = Declarations::new();
        host.commands(header).unwrap();
        for source in [
            "x = Table {}",
            "f: Table -> Integer = { Table {} => 1, _ => 2 }",
        ] {
            let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
            let errors = fipe::check::check(
                &module,
                &host,
                &[],
                fipe::check::Options::default(),
            )
            .unwrap_err();
            assert!(errors.iter().any(|e| matches!(e, fipe::check::Error::Type(fipe::infer::Error { span, reason: fipe::infer::Reason::NotRecord }) if &source[span.start..span.end] == "Table {}")), "{source}: {errors:?}");
        }
    }
    // Proper records and sum payload record patterns retain their full check.
    let host = Declarations::new();
    for source in [
        "type Point { value: Integer }\nf: Point -> Integer = Point { value } => value",
        "type Choice { Some(value: Integer), None }\nf: Choice -> Integer = { Some { value } => value, None => 0 }",
    ] {
        let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
        fipe::check::check(
            &module,
            &host,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap();
    }
    let module = fipe::parse::parse(fipe::lex::lex("x = Missing {}")).unwrap();
    let errors = fipe::check::check(
        &module,
        &host,
        &[],
        fipe::check::Options::default(),
    )
    .unwrap_err();
    assert!(
        matches!(
            errors.as_slice(),
            [fipe::check::Error::Resolve(fipe::resolve::Error {
                reason: fipe::resolve::Reason::UnknownType,
                ..
            })]
        ),
        "{errors:?}"
    );
}
