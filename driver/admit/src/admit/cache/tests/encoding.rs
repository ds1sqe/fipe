//! Round trips, corrupt encodings, format bounds and digest vectors.

use super::*;

fn small() -> (Declarations, &'static str, Vec<(String, String)>) {
    let mut declarations = Declarations::new();
    declarations
        .module("io", "pub echo: Integer -> Integer")
        .unwrap();
    let files = vec![(
        String::from("geo"),
        String::from("pub double: Integer -> Integer = n => n * 2"),
    )];
    let source = "use io\nuse geo\nf: Integer -> String = n => (geo.double n).show\nf (io.echo 21)";
    (declarations, source, files)
}

#[test]
fn entries_round_trip_over_their_bases() {
    let (declarations, source, files) = small();
    let first = entries(&declarations, source, "main", files.clone());
    assert_round_trip(&first);
    // A second cold build in this process writes identical bytes.
    let second = entries(&declarations, source, "main", files);
    assert_eq!(first.producer, second.producer);
    assert_eq!(first.context, second.context);
    assert_eq!(first.script, second.script);
}

// A tiny xorshift keeps the flip positions reproducible.
fn flips(bytes: &[u8], count: usize, decode: impl FnMut(&[u8])) {
    flips_shard(bytes, count, (0, 1), decode);
}

#[test]
fn corrupt_truncated_and_foreign_entries_refuse() {
    let (declarations, source, files) = small();
    let entries = entries(&declarations, source, "main", files);
    let (_, _, base) = decode::<Rc<Producer>>(&entries.producer, None).unwrap();
    let (_, _, base) =
        decode::<Rc<CheckedDeclarations>>(&entries.context, Some(&base))
            .unwrap();
    for end in 0..entries.script.len() {
        assert!(
            decode::<Rc<Code>>(&entries.script[..end], Some(&base)).is_err(),
            "prefix {end}"
        );
    }
    // The release measurement flips 10,000 bytes of each hello entry.
    let mut accepted = 0;
    flips(&entries.script, 2_000, |bytes| {
        if let Ok((code, ..)) = decode::<Rc<Code>>(bytes, Some(&base)) {
            accepted += 1;
            drop(code);
        }
    });
    assert!(accepted < 2_000);
    let mut foreign = entries.script.clone();
    foreign[0] ^= 2;
    assert_eq!(
        decode::<Rc<Code>>(&foreign, Some(&base)).err(),
        Some(DecodeError::Format)
    );
    assert_eq!(
        decode::<Rc<Code>>(&entries.script, None).err(),
        Some(DecodeError::Base)
    );
    let mut trailing = entries.script.clone();
    trailing.push(0);
    assert_eq!(
        decode::<Rc<Code>>(&trailing, Some(&base)).err(),
        Some(DecodeError::Trailing)
    );
    // The script's root is a Code node; read as a producer, the transfer
    // reconstruction refuses the kind.
    assert!(matches!(
        decode::<Rc<Producer>>(&entries.script, Some(&base)).err(),
        Some(DecodeError::Thaw(_))
    ));
}

#[test]
fn numbers_texts_and_nesting_are_canonical_and_bounded() {
    fn bytes(value: &impl Codec) -> Vec<u8> {
        let mut out = Writer::new();
        value.put(&mut out);
        out.finish().unwrap()
    }
    fn read<T: Codec>(bytes: &[u8]) -> codec::Result<T> {
        let mut input = Reader::new(bytes);
        let value = T::get(&mut input)?;
        if input.is_empty() {
            Ok(value)
        } else {
            Err(DecodeError::Trailing)
        }
    }
    for value in [0, 1, 127, 128, 300, u64::MAX] {
        assert_eq!(read::<u64>(&bytes(&value)), Ok(value));
    }
    for value in [0, -1, 1, i64::MIN, i64::MAX] {
        assert_eq!(read::<i64>(&bytes(&value)), Ok(value));
    }
    // A padded zero group, an eleventh group and a two in a bool.
    assert_eq!(read::<u64>(&[0x80, 0x00]), Err(DecodeError::Malformed));
    assert_eq!(read::<u64>(&[0xff; 10]), Err(DecodeError::Malformed));
    assert_eq!(read::<u64>(&[0x80]), Err(DecodeError::Truncated));
    assert_eq!(read::<bool>(&[2]), Err(DecodeError::Malformed));
    assert_eq!(
        read::<u32>(&bytes(&(1_u64 << 32))),
        Err(DecodeError::Malformed)
    );
    // A repeated text is one index byte after its first spelling.
    let texts = vec![String::from("Integer"), String::from("Integer")];
    let encoded = bytes(&texts);
    assert_eq!(encoded.len(), 1 + 2 + 7 + 1);
    assert_eq!(read::<Vec<String>>(&encoded), Ok(texts));
    assert_eq!(read::<String>(&[2]), Err(DecodeError::Malformed));
    assert_eq!(read::<String>(&[0, 1, 0xff]), Err(DecodeError::Malformed));
    // A length longer than the input is refused before any allocation.
    assert_eq!(
        read::<Vec<u8>>(&bytes(&u64::MAX)),
        Err(DecodeError::Truncated)
    );
    let magnitude =
        crate::token::Magnitude::parse("18446744073709551616", 10).unwrap();
    assert_eq!(read(&bytes(&magnitude)), Ok(magnitude));
    assert_eq!(
        read::<crate::token::Magnitude>(&bytes(&vec![1_u64, 0])),
        Err(DecodeError::Malformed)
    );
    // Nesting past the bound neither encodes nor decodes, on any stack.
    let mut deep = crate::types::Type::Unit;
    for _ in 0..1000 {
        deep = crate::types::Type::Not(Box::new(deep));
    }
    let mut out = Writer::new();
    deep.put(&mut out);
    assert!(out.finish().is_none());
    drop(crate::types::SourceTypes(vec![deep]));
    let not =
        bytes(&crate::types::Type::Not(Box::new(crate::types::Type::Unit)))[0];
    assert_eq!(
        read::<crate::types::Type>(&vec![not; 100_000]),
        Err(DecodeError::Depth)
    );
    let side = Side {
        totals: crate::admit::Charges {
            nodes: 1,
            edges: 2,
            members: 3,
            work: 4,
        },
        warnings: vec![crate::typed::Warning {
            span: crate::token::Span { start: 5, end: 6 },
            style: crate::ast::CallStyle::Parenthesized,
        }],
        written: Some(vec![7]),
        ingress: Some(crate::hir::Assessment {
            ingress: crate::hir::Ingress::Data,
            namespace: 9,
            span: crate::token::Span { start: 10, end: 11 },
        }),
        next_generation: 8,
    };
    assert_eq!(read::<Side>(&bytes(&side)), Ok(side));
    assert_eq!(
        "x".to_string(),
        read::<String>(&bytes(&"x".to_string())).unwrap()
    );
}

#[test]
fn sha256_matches_the_standard_vectors() {
    let hex = |bytes: &[u8]| {
        let mut digest = sha256::Sha256::new();
        // Uneven pieces cross the block boundary.
        for piece in bytes.chunks(37) {
            digest.update(piece);
        }
        String::from_utf8(sha256::hex(&digest.finish()).to_vec()).unwrap()
    };
    assert_eq!(
        hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    assert_eq!(
        hex(&vec![b'a'; 1_000_000]),
        "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
    );
}
