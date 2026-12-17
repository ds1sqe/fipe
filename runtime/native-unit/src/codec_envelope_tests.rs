use super::*;

fn word(value: u64) -> [u8; 8] {
    value.to_le_bytes()
}

#[test]
fn legacy_unit_bytes_are_unchanged_and_a_magic_fingerprint_is_refused() {
    let unit = Unit {
        sources: vec![("main".into(), "42\n".into())],
        files: vec![("f".into(), "pub x = 1".into())],
        fingerprint: 0x0807_0605_0403_0201,
    };
    let golden = [
        &word(0x0807_0605_0403_0201)[..],
        &word(1),
        &word(4),
        b"main",
        &word(3),
        b"42\n",
        &word(1),
        &word(1),
        b"f",
        &word(9),
        b"pub x = 1",
    ]
    .concat();
    assert_eq!(unit.encode(), golden);
    assert_eq!(Unit::decode(&golden).as_ref(), Ok(&unit));
    let disguised = Unit {
        fingerprint: u64::from_le_bytes(ENVELOPE_MAGIC),
        ..unit
    };
    assert_eq!(
        rebuild(&disguised.encode()).err(),
        Some(Error::Malformed.diagnostic().to_string())
    );
}

fn sample_envelope() -> Envelope {
    Envelope {
        profile: SourceProfile::Standard,
        declarations: vec![("a".into(), "x".into())],
        prepared: vec![("std".into(), "t".into(), vec!["std.path".into()])],
        roots: vec!["std".into()],
        bindings: vec![("std".into(), "p".into(), "std.path".into())],
        main: "1".into(),
        files: vec![("f".into(), "y".into())],
        fingerprint: 7,
    }
}

#[test]
fn envelope_bytes_include_every_section_in_order() {
    let envelope = Envelope {
        profile: SourceProfile::None,
        ..sample_envelope()
    };
    let golden = [
        &b"\0fipenv\x01"[..],
        &word(1), // version
        &word(2), // profile
        &word(1), // declarations
        &word(1),
        b"a",
        &word(1),
        b"x",
        &word(1), // prepared sources
        &word(3),
        b"std",
        &word(1),
        b"t",
        &word(1), // dependencies
        &word(8),
        b"std.path",
        &word(1), // roots
        &word(3),
        b"std",
        &word(1), // bindings
        &word(3),
        b"std",
        &word(1),
        b"p",
        &word(8),
        b"std.path",
        &word(1), // main
        b"1",
        &word(1), // files
        &word(1),
        b"f",
        &word(1),
        b"y",
        &word(7), // fingerprint
    ]
    .concat();
    assert_eq!(envelope.encode(), golden);
    assert_eq!(Envelope::decode(&golden).as_ref(), Ok(&envelope));
}

#[test]
fn envelope_round_trips_and_decode_refuses_malformed_bytes() {
    let envelope = sample_envelope();
    let bytes = envelope.encode();
    assert!(bytes.starts_with(&ENVELOPE_MAGIC));
    assert_eq!(Envelope::decode(&bytes).as_ref(), Ok(&envelope));
    let with = |at: usize, value: u64| {
        let mut changed = bytes.clone();
        changed[at..at + 8].copy_from_slice(&word(value));
        changed
    };
    // magic 0..8, version 8..16, profile 16..24, the declarations'
    // count 24..32, then the first name's length 32..40.
    for bad in [
        with(0, 0),
        with(8, 2),
        with(16, 0),
        with(16, 3),
        with(24, u64::MAX),
        with(24, 2),
        with(32, 1 << 40),
        [&bytes[..], &[0]].concat(),
        bytes[..bytes.len() - 1].to_vec(),
    ] {
        assert!(Envelope::decode(&bad).is_err());
    }
    for (duplicated, cause) in [
        (
            Envelope {
                declarations: vec![envelope.declarations[0].clone(); 2],
                ..envelope.clone()
            },
            Error::RepeatedHost("a".into()),
        ),
        (
            Envelope {
                prepared: vec![envelope.prepared[0].clone(); 2],
                ..envelope.clone()
            },
            Error::RepeatedPrepared("std".into()),
        ),
        (
            Envelope {
                files: vec![envelope.files[0].clone(); 2],
                ..envelope.clone()
            },
            Error::RepeatedFile("f".into()),
        ),
    ] {
        assert_eq!(Envelope::decode(&duplicated.encode()), Err(cause));
    }
}

#[test]
fn a_compile_fault_is_located_in_its_prepared_source() {
    let (mut envelope, _) =
        Envelope::new_checked(SourceProfile::None, "42", vec![]).unwrap();
    let (_, text, _) = envelope
        .prepared
        .iter_mut()
        .find(|(name, _, _)| name == "std")
        .unwrap();
    text.push_str("\n\npub boom: Integer -> Integer = n => fault \"bad\"\n");
    let line = text.lines().count();
    envelope.main = "use std\nx: Integer = Compile (std.boom 3)\nx\n".into();
    let expected = format!(
        "std:{line}:37: error[CHK009] check.message: the value demanded at compile time Faults: bad"
    );
    assert_eq!(envelope.compile_checked().err().as_ref(), Some(&expected));
    assert_eq!(envelope.standalone().err().as_ref(), Some(&expected));
}

#[test]
fn repeated_names_are_refused_before_checking_assembled_envelopes() {
    let mut envelope = sample_envelope();
    envelope.files.push(("f".into(), "pub n = )".into()));
    assert_eq!(
        envelope.compile_checked().err().as_deref(),
        Some("error[NAT007] native.repeated-file: repeated file module 'f'")
    );
    assert_eq!(
        envelope.standalone().err().as_deref(),
        Some("error[NAT007] native.repeated-file: repeated file module 'f'")
    );
    envelope.files.clear();
    envelope.declarations.push(("a".into(), "pub n = 9".into()));
    assert_eq!(
        envelope.compile_checked().err().as_deref(),
        Some("error[NAT006] native.repeated-host: repeated host source 'a'")
    );
    assert_eq!(
        envelope.standalone().err().as_deref(),
        Some("error[NAT006] native.repeated-host: repeated host source 'a'")
    );
}

#[test]
fn a_file_sharing_a_prepared_key_is_refused_at_its_own_source() {
    let (mut envelope, _) =
        Envelope::new_checked(SourceProfile::None, "42", vec![]).unwrap();
    envelope
        .files
        .push(("std.path".into(), "\n\n\npub n = )".into()));
    assert_eq!(
        envelope.standalone().err().as_deref(),
        Some("std.path:4:9: error[SYN002] syntax.expected: expected an expression")
    );
    envelope.files[0].1 = "pub n = 7".into();
    assert_eq!(
        envelope.standalone().err().as_deref(),
        Some("std.path:1:1: error[RES009] resolve.duplicate: already defined")
    );
    assert_eq!(
        envelope.compile_checked().err().as_deref(),
        Some("main: error[ADM003] admission.invalid-source: cannot prepare the source")
    );
}

fn library_input(name: &str, text: &str) -> Envelope {
    Envelope {
        profile: SourceProfile::None,
        declarations: vec![],
        prepared: vec![(name.into(), text.into(), vec![])],
        roots: vec![name.into()],
        bindings: vec![],
        main: "91".into(),
        files: vec![(name.into(), "pub n = 1".into())],
        fingerprint: 0,
    }
}

fn library_message(envelope: &Envelope, expected: &str) {
    let bytes = envelope.encode();
    let stored = embedded(&bytes, envelope.profile, Recorded::default());
    for message in [
        envelope.compile_checked().err(),
        envelope.standalone().err(),
        rebuild(&bytes).err(),
        rebuild(&stored).err(),
    ] {
        assert_eq!(message.as_deref(), Some(expected));
    }
}

#[test]
fn library_refusals_keep_the_missing_name_and_binding_details() {
    let mut envelope = library_input("math", "");
    envelope.roots = vec!["absent".into()];
    library_message(
        &envelope,
        "the library: error[LIB003] library.missing: missing library source 'absent'",
    );
    envelope.bindings.push((
        "math".into(),
        "point".into(),
        "shapes.point".into(),
    ));
    library_message(
        &envelope,
        "the library: error[LIB012] library.binding.missing-target: \
         missing binding target (owner 'math', local 'point', target 'shapes.point')",
    );
}

#[test]
fn repeated_prepared_sources_have_a_name_before_encoding() {
    let mut envelope = library_input("math", "");
    envelope.prepared.push(envelope.prepared[0].clone());
    let expected = "the library: error[LIB002] library.duplicate: repeated library source 'math'";
    assert_eq!(envelope.compile_checked().err().as_deref(), Some(expected));
    assert_eq!(
        envelope
            .checked(None, Some(&Recorded::default()))
            .err()
            .as_deref(),
        Some(expected)
    );
}

#[test]
fn preparation_uses_the_library_text_even_when_a_file_has_the_same_name() {
    library_message(
        &library_input("math", "\n\npub n = \"missing\npub y = \"\\q\""),
        "the library: math:3:9: error[LEX001] lex.unterminated-quote: unterminated quote\n\
         math:4:9: error[LEX002] lex.bad-escape: invalid escape",
    );
    library_message(
        &library_input("math", "\n\npub x = a\npub y = missing\npub z = 7\nz"),
        "the library: math:3:9: error[RES003] resolve.unknown-name: unknown name\n\
         math:4:9: error[RES003] resolve.unknown-name: unknown name\n\
         math:6:1: error[RES021] resolve.no-main: a used module has no main",
    );
    library_message(
        &library_input("map", "\n\n\npub answer = 1"),
        "the library: generated import for map (use map):1:5: \
         error[RES012] resolve.unknown-module: unknown module",
    );
}

#[test]
fn preparation_uses_the_declaration_text_for_a_host_fault() {
    let mut envelope = library_input(
        "math",
        "use helper\npub n: Integer = Compile (helper.boom 1)",
    );
    envelope.declarations.push((
        "helper".into(),
        "\n\n\npub boom: Integer -> Integer = n => fault \"oops\"".into(),
    ));
    envelope.files.push(("helper".into(), "pub n = 1".into()));
    library_message(
        &envelope,
        "the library: helper:4:37: error[CHK009] check.message: \
         the value demanded at compile time Faults: oops",
    );
}

#[test]
fn a_repeated_row_keeps_its_name_through_decoding_and_both_rebuilds() {
    let name = "row é\tpart\nnext";
    for (origin, cause) in [
        ("host", Error::RepeatedHost(name.into())),
        ("commands", Error::RepeatedHost("commands".into())),
        ("file", Error::RepeatedFile(name.into())),
        ("prepared", Error::RepeatedPrepared(name.into())),
    ] {
        let mut envelope = sample_envelope();
        match origin {
            "host" => {
                envelope.declarations = vec![(name.into(), String::new()); 2];
            }
            "commands" => {
                envelope.declarations =
                    vec![("commands".into(), String::new()); 2];
            }
            "file" => envelope.files = vec![(name.into(), String::new()); 2],
            "prepared" => {
                envelope.prepared =
                    vec![(name.into(), String::new(), vec![]); 2];
            }
            _ => unreachable!(),
        }
        let bytes = envelope.encode();
        assert_eq!(Envelope::decode(&bytes), Err(cause.clone()));
        let expected = cause.diagnostic().to_string();
        assert!(!expected.contains(char::is_control));
        let stored = embedded(&bytes, envelope.profile, Recorded::default());
        for input in [&bytes, &stored] {
            assert_eq!(rebuild(input).err().as_ref(), Some(&expected));
            assert_eq!(carried_bytes(input).err().as_ref(), Some(&expected));
        }
        if origin != "prepared" {
            assert_eq!(
                envelope.compile_checked().err().as_ref(),
                Some(&expected)
            );
            assert_eq!(envelope.standalone().err().as_ref(), Some(&expected));
        }
    }
}

#[test]
fn envelope_fields_and_end_precede_host_file_and_library_name_checks() {
    let mut envelope = sample_envelope();
    envelope.declarations = ["b", "a", "a", "b"]
        .map(|name| (name.into(), String::new()))
        .to_vec();
    envelope.files.push(envelope.files[0].clone());
    envelope.prepared.push(envelope.prepared[0].clone());
    let bytes = envelope.encode();
    let mut version = bytes.clone();
    version[8] = 0;
    let mut profile = bytes.clone();
    profile[16] = 0;
    let mut bad_text = bytes.clone();
    bad_text[40] = 255;
    for input in [version, profile, bad_text, [&bytes[..], &[0]].concat()] {
        assert_eq!(Envelope::decode(&input), Err(Error::Malformed));
        assert_eq!(
            rebuild(&input).err(),
            Some(Error::Malformed.diagnostic().to_string())
        );
        assert_eq!(carried_bytes(&input).err(), rebuild(&input).err());
    }
    assert_eq!(
        Envelope::decode(&bytes[..bytes.len() - 1]),
        Err(Error::Short)
    );
    assert_eq!(
        Envelope::decode(&bytes),
        Err(Error::RepeatedHost("a".into()))
    );
    envelope.declarations.clear();
    assert_eq!(
        Envelope::decode(&envelope.encode()),
        Err(Error::RepeatedFile("f".into()))
    );
    envelope.files.clear();
    assert_eq!(
        Envelope::decode(&envelope.encode()),
        Err(Error::RepeatedPrepared("std".into()))
    );
}

#[test]
fn prepared_rows_keep_the_library_checks_before_and_after_encoding() {
    let mut envelope = library_input("math", "");
    envelope.prepared.push(envelope.prepared[0].clone());
    let expected =
        "error[LIB002] library.duplicate: repeated library source 'math'";
    assert_eq!(
        envelope.standalone().err(),
        Some(format!("the library: {expected}"))
    );
    let data = envelope.encode();
    assert_eq!(carried_bytes(&data).err().as_deref(), Some(expected));
    assert_eq!(rebuild(&data).err().as_deref(), Some(expected));
    envelope.declarations = vec![("api".into(), "1".into())];
    assert!(envelope
        .compile_checked()
        .err()
        .unwrap()
        .contains("error[DCL006]"));
    assert_eq!(rebuild(&envelope.encode()).err().as_deref(), Some(expected));
}
