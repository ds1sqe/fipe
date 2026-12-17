use super::*;

#[test]
fn absent_source_text_has_no_coordinates_but_empty_text_does() {
    let sources = CheckSources {
        main: "x",
        host: &[("empty".into(), String::new())],
        files: &[],
        prepared: &[],
    };
    for (origin, location) in [
        (Origin::File("lost".into()), "lost"),
        (Origin::Host("absent".into()), "absent"),
        (Origin::Commands, "commands"),
        (Origin::Host("empty".into()), "empty:1:1"),
    ] {
        let error = check::Error::Compile {
            origin,
            span: Span { start: 36, end: 37 },
            what: check::Evaluated::Demand,
            reason: Reason::DivideByZero,
        };
        assert_eq!(
            sources.diagnostics(&[error]),
            format!("{location}: error[CHK002] check.divide-by-zero: the value demanded at compile time Faults: division by zero")
        );
    }
}

#[test]
fn encoded_reply_limit_accepts_true_boundary_and_refuses_larger_payloads() {
    let maximum = usize::try_from(MAX_REPLY_BYTES).unwrap();
    for size in [maximum - 25, maximum - 24, maximum - 23] {
        let reply = Ok(Value::Text(Rc::new("x".repeat(size))));
        let encoded = encode_reply(&reply);
        if size + 24 > maximum {
            assert_eq!(encoded, Err(Error::TooLong(MAX_REPLY_BYTES + 1)));
        } else {
            let encoded = encoded.unwrap();
            assert_eq!(encoded.len(), size + 24);
            assert_eq!(decode_reply(&encoded).unwrap(), reply);
        }
    }
}

#[test]
fn resource_value_boundary_memo_counts_stored_edges_without_owned_copies() {
    let mut shared = Value::Tuple(Rc::new(vec![Value::Int(7)]));
    for _ in 0..12 {
        shared = Value::Tuple(Rc::new(vec![shared.clone(), shared]));
    }
    let (found, visits) = carrier_scan([&shared]);
    assert!(!found);
    assert!(visits <= 32, "shared graph revisited {visits} nodes");
    let Value::Tuple(parts) = &shared else {
        unreachable!()
    };
    let owners = Rc::strong_count(parts);
    assert!(!carrier_scan([&shared, &shared]).0);
    assert_eq!(Rc::strong_count(parts), owners);
    let mut declarations = Declarations::new();
    declarations
        .module("csv", "pub type resource Table\npub get: Table")
        .unwrap();
    let module = parse(lex("use csv\nf = _ => csv.get")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let ty = value::resource::ResourceType::registered(
        &unit.tables(),
        "csv",
        "Table",
    )
    .unwrap();
    let resource = value::resource::ResourceDomain::new()
        .issue(&ty, Rc::from(&b"memo-private-entry"[..]));
    let hidden = Value::Function(Rc::new(value::Closure {
        body: usize::MAX,
        captures: vec![resource],
        meanings: vec![],
        filled: vec![shared],
        guards: vec![],
    }));
    let aliases = Value::Tuple(Rc::new(vec![hidden.clone(), hidden.clone()]));
    assert_eq!(encode_reply(&Ok(aliases.clone())), Err(Error::Opaque));
    assert_eq!(
        Frame::Done {
            result: Ok(aliases.clone()),
            lines: vec![(0, aliases)],
            charged: 0
        }
        .encode(),
        Err(Error::Opaque)
    );
    let (found, visits) = carrier_scan([&hidden]);
    assert!(found);
    assert!(visits <= 36);
    assert_eq!(
        Frame::Done {
            result: Ok(Value::Unit),
            lines: vec![(0, hidden)],
            charged: 0
        }
        .encode(),
        Err(Error::Opaque)
    );
}

#[test]
fn a_second_main_is_refused_even_in_a_decoded_unit() {
    let host = vec![("main".into(), "pub n = 8".into())];
    let expected = "error[HST004] host.main: host file main.fipe conflicts with the program entry";
    assert_eq!(
        Unit::new_checked("91", host.clone(), vec![])
            .err()
            .as_deref(),
        Some(expected)
    );
    let unit = Unit {
        sources: vec![("main".into(), "91".into()), host[0].clone()],
        files: vec![],
        fingerprint: 0,
    };
    let decoded = Unit::decode(&unit.encode()).unwrap();
    assert_eq!(decoded.compile_checked().err().as_deref(), Some(expected));
    assert_eq!(decoded.standalone().err().as_deref(), Some(expected));
}

fn assert_repeated_unit_source(
    main: &str,
    host: Vec<(String, String)>,
    files: Vec<(String, String)>,
    expected: &str,
) {
    let store = Recorded::default();
    let raw = Unit::new(main, host.clone(), files.clone());
    assert_eq!(raw.err().as_deref(), Some(expected));
    let checked = Unit::new_checked(main, host.clone(), files.clone());
    assert_eq!(checked.err().as_deref(), Some(expected));
    let cached = Unit::new_cached(main, host.clone(), files.clone(), &store);
    assert_eq!(cached.err().as_deref(), Some(expected));
    let built =
        Unit::build("entry.fipe".as_ref(), main, host.clone(), files.clone());
    assert_eq!(built.err().as_deref(), Some(expected));

    let unit = Unit::from_sources(main, host, files);
    let bytes = unit.encode();
    let decoded = Unit::decode(&bytes).unwrap();
    for input in [&unit, &decoded] {
        assert_eq!(input.compile().err().as_deref(), Some(expected));
        assert_eq!(input.compile_checked().err().as_deref(), Some(expected));
        assert_eq!(input.standalone().err().as_deref(), Some(expected));
    }
    assert_eq!(rebuild(&bytes).err().as_deref(), Some(expected));
    assert_eq!(carried_bytes(&bytes).err().as_deref(), Some(expected));
}

#[test]
fn repeated_host_and_commands_sources_are_refused_on_every_unit_route() {
    for (name, main) in [
        ("commands", "x: Integer = Compile (boom 3)\nx"),
        (
            "helper",
            "use helper\nx: Integer = Compile (helper.boom 3)\nx",
        ),
    ] {
        for (first, second) in [
            ("# ok", "# a\n# b\n# c\n\npub boom: Integer -> Integer = n => fault \"bad\"\n"),
            ("pub boom: Integer -> Integer = _ => 7", "pub boom: Integer -> Integer = _ => 9"),
        ] {
            let host = vec![
                (name.into(), first.into()),
                (name.into(), second.into()),
            ];
            assert_repeated_unit_source(main, host, vec![], &format!("error[NAT006] native.repeated-host: repeated host source '{name}'"));
        }
    }
}

#[test]
fn repeated_file_modules_are_refused_on_every_unit_route() {
    let files = vec![
        ("helper".into(), "pub n = 7".into()),
        ("helper".into(), "pub n = 9".into()),
    ];
    assert_repeated_unit_source(
        "use helper\nhelper.n",
        vec![],
        files,
        "error[NAT007] native.repeated-file: repeated file module 'helper'",
    );
}

#[test]
fn done_frame_preserves_every_fault_reason_and_its_tag() {
    for (tag, reason) in [
        Reason::Budget,
        Reason::DivideByZero,
        Reason::NotFinite,
        Reason::NotExact {
            value: "2.5".into(),
            target: "Integer".into(),
        },
        Reason::Failed {
            entry: 3,
            value: "0".into(),
        },
        Reason::Cast,
        Reason::Defect("missing predicate witness".into()),
        Reason::Host("no entry".into()),
        Reason::Message("stop".into()),
    ]
    .into_iter()
    .enumerate()
    {
        let frame = Frame::Done {
            result: Err(Fault {
                span: Span { start: 7, end: 10 },
                namespace: 2,
                reason,
            }),
            lines: vec![(1, Value::Int(12))],
            charged: 42,
        };
        let bytes = frame.encode().unwrap();
        // The frame and result tags, span and namespace precede the reason.
        assert_eq!(bytes[40..48], (tag as u64).to_le_bytes());
        assert_eq!(Frame::decode(&bytes).unwrap(), frame);
    }
}

#[test]
fn codec_diagnostics_follow_the_reason_and_keep_the_original_values() {
    use fipe_base::error::Kind;

    let name = "é row\tfirst\nsecond";
    for (cause, id, kind) in [
        (Error::Short, "NAT001", Kind::Corrupt),
        (Error::TooLong(MAX_REPLY_BYTES + 1), "NAT002", Kind::Limit),
        (Error::Tag(10), "NAT003", Kind::Corrupt),
        (Error::Malformed, "NAT004", Kind::Corrupt),
        (Error::Opaque, "NAT005", Kind::Refused),
        (Error::RepeatedHost(name.into()), "NAT006", Kind::Name),
        (Error::RepeatedFile(name.into()), "NAT007", Kind::Name),
        (Error::RepeatedPrepared(name.into()), "LIB002", Kind::Name),
        (Error::RepeatedEntry(name.into()), "NAT008", Kind::Corrupt),
    ] {
        assert_eq!(cause.entry().id, id);
        assert_eq!(cause.kind(), kind);
        let line = cause.diagnostic().to_string();
        assert!(line.starts_with(&format!("error[{id}] ")));
        assert!(!line.contains(char::is_control));
    }
    let mut reply = Vec::new();
    number(&mut reply, 0);
    number(&mut reply, 10);
    assert_eq!(decode_reply(&reply), Err(Error::Tag(10)));
    assert_eq!(
        Error::Tag(10).diagnostic().to_string(),
        "error[NAT003] native.tag: tag 10 is not valid here"
    );
    let value = Err(name.to_owned());
    assert_eq!(decode_reply(&encode_reply(&value).unwrap()), Ok(value));
}

#[test]
fn unit_names_are_checked_after_decoding_in_source_order() {
    let row = |name: &str| (name.to_owned(), String::from(")"));
    let mut unit = Unit {
        sources: vec![row("first"), row("a"), row("a"), row("main")],
        files: vec![row("x"), row("x")],
        fingerprint: 0,
    };
    for (index, id) in
        ["NAT011", "HST004", "NAT006", "NAT007"].iter().enumerate()
    {
        let encoded = unit.encode();
        let decoded = Unit::decode(&encoded).unwrap();
        assert_eq!(unit, decoded);
        for error in [
            decoded.compile_checked().err(),
            decoded.standalone().err(),
            rebuild(&encoded).err(),
            carried_bytes(&encoded).err(),
        ] {
            assert!(error.unwrap().starts_with(&format!("error[{id}]")));
        }
        if index == 0 {
            unit.sources[0] = row("main");
        } else {
            unit.sources.pop();
        }
    }
}

#[test]
fn a_check_keeps_the_raw_name_for_lookup_and_shows_each_detail_once() {
    let name = "file é\tpart\nrow";
    let sources = CheckSources {
        main: "1",
        host: &[],
        files: &[(name.into(), "\n\ntext".into())],
        prepared: &[],
    };
    let error = check::Error::Compile {
        origin: Origin::File(name.into()),
        span: Span { start: 3, end: 5 },
        what: check::Evaluated::Demand,
        reason: Reason::Message("one\ntwo".into()),
    };
    assert_eq!(
        sources.diagnostics(&[error]),
        "file é\\tpart\\nrow:3:2: error[CHK009] check.message: the value demanded at compile time Faults: one\\ntwo"
    );
    assert_eq!(
        untransported(name, Span { start: 3, end: 5 }),
        "error[NAT010] native.transport: native execution cannot carry this program's values at file é\\tpart\\nrow bytes 3..5"
    );
}
