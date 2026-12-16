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
        Some(Error::Malformed.to_string())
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
    for duplicated in [
        Envelope {
            declarations: vec![envelope.declarations[0].clone(); 2],
            ..envelope.clone()
        },
        Envelope {
            prepared: vec![envelope.prepared[0].clone(); 2],
            ..envelope.clone()
        },
        Envelope {
            files: vec![envelope.files[0].clone(); 2],
            ..envelope.clone()
        },
    ] {
        assert_eq!(
            Envelope::decode(&duplicated.encode()),
            Err(Error::Malformed)
        );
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
        Some("repeated file module f")
    );
    assert_eq!(
        envelope.standalone().err().as_deref(),
        Some("repeated file module f")
    );
    envelope.files.clear();
    envelope.declarations.push(("a".into(), "pub n = 9".into()));
    assert_eq!(
        envelope.compile_checked().err().as_deref(),
        Some("repeated host source a")
    );
    assert_eq!(
        envelope.standalone().err().as_deref(),
        Some("repeated host source a")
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
