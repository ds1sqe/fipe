//! `.fipec` v1 framing through the public API: contract 14's literal
//! fixture and malformed-tail controls, a saved checkpoint and its
//! refusals with their offsets, and the ceilings at zero, one-less and
//! exact.
#![cfg(feature = "checkpoint")]
use fipe::{
    admission::{
        inspect, CheckedMachine, CheckedSession, CheckpointError,
        CheckpointLimits, Entry, Interface, Invocation, Limits, ProducerLimits,
        Profile, ProfileLimits, RunLimits, TransferBound, TransferLimits,
        Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::Value,
};
use std::rc::Rc;

// The build script includes the same file; it names only `core`.
#[path = "../src/admission/cache/sha256.rs"]
mod sha256;

/// Contract 14's tiny framing fixture: schema `s`, build `b`, ABI `a`,
/// every list empty, one Unit root in section 3.
const LITERAL: &str = "\
    46 49 50 45 43 00 0d 0a 01 00 00 00 00 00 00 00 \
    f8 00 00 00 00 00 00 00 06 00 00 00 00 00 00 00 \
    01 00 01 00 00 00 00 00 2f 00 00 00 00 00 00 00 \
    01 00 00 00 73 01 00 00 00 62 01 00 00 00 61 00 \
    00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
    00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 02 \
    00 01 00 00 00 00 00 0c 00 00 00 00 00 00 00 00 \
    00 00 00 00 00 00 00 00 00 00 00 03 00 01 00 00 \
    00 00 00 09 00 00 00 00 00 00 00 00 00 00 00 01 \
    00 00 00 00 04 00 01 00 00 00 00 00 10 00 00 00 \
    00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
    00 00 00 00 05 00 01 00 00 00 00 00 04 00 00 00 \
    00 00 00 00 00 00 00 00 06 00 01 00 00 00 00 00 \
    20 00 00 00 00 00 00 00 b3 c6 b6 82 c0 45 c8 15 \
    42 81 aa bb da da 6d d6 55 90 4d 8b 35 73 d8 ff \
    6b bd f6 bc 48 df 2c 09";

const PROVIDER: &[u8] = b"rows a b c d";

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|pair| u8::from_str_radix(pair, 16).unwrap())
        .collect()
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut digest = sha256::Sha256::new();
    digest.update(bytes);
    digest.finish()
}

fn limits() -> CheckpointLimits {
    CheckpointLimits {
        transfer: TransferLimits::default(),
        file: 64 << 20,
        provider: 1 << 20,
    }
}

/// One section: tag, flags, payload.
type Section = (u16, u16, Vec<u8>);

/// The sections of a well-formed file, section 6 excluded. This reader is
/// the test's own and trusts its input.
fn sections(bytes: &[u8]) -> Vec<Section> {
    let mut at = 32;
    let mut out = Vec::new();
    while at < bytes.len() {
        let tag = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        let flags = u16::from_le_bytes([bytes[at + 2], bytes[at + 3]]);
        let length = usize::try_from(u64::from_le_bytes(
            bytes[at + 8..at + 16].try_into().unwrap(),
        ))
        .unwrap();
        at += 16;
        if tag != 6 {
            out.push((tag, flags, bytes[at..at + length].to_vec()));
        }
        at += length;
    }
    out
}

/// A file of `before`, section 6 over everything before it, then `after`;
/// total and count are recomputed.
fn assemble(before: &[Section], after: &[Section]) -> Vec<u8> {
    let length = |list: &[Section]| {
        list.iter()
            .map(|(_, _, payload)| 16 + payload.len())
            .sum::<usize>()
    };
    let total = 32 + length(before) + 48 + length(after);
    let count = u32::try_from(before.len() + 1 + after.len()).unwrap();
    let mut out = b"FIPEC\0\r\n".to_vec();
    out.extend([1, 0, 0, 0, 0, 0, 0, 0]);
    out.extend((total as u64).to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend([0; 4]);
    let put = |out: &mut Vec<u8>, (tag, flags, payload): &Section| {
        out.extend(tag.to_le_bytes());
        out.extend(flags.to_le_bytes());
        out.extend([0; 4]);
        out.extend((payload.len() as u64).to_le_bytes());
        out.extend(payload);
    };
    for section in before {
        put(&mut out, section);
    }
    let covered = digest(&out).to_vec();
    put(&mut out, &(6, 1, covered));
    for section in after {
        put(&mut out, section);
    }
    out
}

fn text(value: &str) -> Vec<u8> {
    let mut out = u32::try_from(value.len()).unwrap().to_le_bytes().to_vec();
    out.extend(value.as_bytes());
    out
}

fn malformed(bytes: &[u8]) -> usize {
    match inspect(bytes, limits()) {
        Err(CheckpointError::Malformed { offset }) => offset,
        other => panic!("not malformed: {other:?}"),
    }
}

fn trap_profile() -> Rc<Profile<'static, (), Reply>> {
    let mut declarations = Declarations::new();
    declarations
        .module("io", "pub trap: () -> Integer")
        .unwrap();
    let interface =
        Interface::check(&declarations, &[], Limits::default()).unwrap();
    let entry = Entry::new(
        interface.provider(0).unwrap(),
        Transport::Value,
        |(): &mut (), _: Invocation<'_>| -> Reply {
            panic!("a checkpoint consulted the Host")
        },
    );
    Rc::new(
        Profile::new(interface, vec![entry], ProfileLimits::default()).unwrap(),
    )
}

/// A machine that ran a few globals under a profile whose only Host
/// member panics.
fn machine() -> CheckedMachine<'static, (), Reply> {
    let mut declarations = Declarations::new();
    declarations
        .module("io", "pub trap: () -> Integer")
        .unwrap();
    let mut session = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(report) = session
        .line("one = 1\nbytes: Vec<U8> = [1, 0, 0, 0]\nname = \"checkpoint\"")
    else {
        panic!("no files")
    };
    let code = report.unwrap().into_executable().unwrap();
    let mut machine = CheckedMachine::new(trap_profile(), None);
    let Outcome::Done(Ok(Value::Unit)) =
        machine.run(&code, RunLimits::default()).unwrap()
    else {
        panic!("the globals run without the Host")
    };
    machine
}

fn saved() -> Vec<u8> {
    machine()
        .save_checkpoint(PROVIDER, limits())
        .unwrap()
        .bytes()
        .to_vec()
}

#[test]
fn the_literal_fixture_frames_and_its_tail_controls_refuse() {
    let literal = hex(LITERAL);
    assert_eq!(literal.len(), 248);
    assert_eq!(literal[216..], digest(&literal[..200]));
    assert_eq!(
        sha256::hex(&digest(&literal[..200])),
        *b"b3c6b682c045c8154281aabbdada6dd655904d8b3573d8ff6bbdf6bc48df2c09"
    );
    // Framing and digest hold; only the descriptive identifiers differ.
    assert_eq!(inspect(&literal, limits()), Err(CheckpointError::Version));
    let parts = sections(&literal);
    assert_eq!(assemble(&parts, &[]), literal);

    // Contract 14's six malformed-tail controls.
    assert_eq!(malformed(&literal[..247]), 16, "a truncated digest");
    let mut trailing = literal.clone();
    trailing.push(0);
    assert_eq!(malformed(&trailing), 16, "a trailing byte");
    let mut flags = literal;
    flags[202] = 0;
    assert_eq!(malformed(&flags), 200, "section 6 flags");
    let extension = (0x8000, 0, Vec::new());
    assert_eq!(
        malformed(&assemble(&parts, std::slice::from_ref(&extension))),
        248,
        "an extension after section 6"
    );
    let twice = [&parts[..], &[extension.clone(), extension.clone()]].concat();
    assert_eq!(malformed(&assemble(&twice, &[])), 216, "a duplicate tag");
    let low = [&parts[..], &[(7, 0, Vec::new())]].concat();
    assert_eq!(malformed(&assemble(&low, &[])), 200, "a low optional tag");
    // The same extension before section 6 is skipped.
    let skipped = [&parts[..], &[extension]].concat();
    assert_eq!(
        inspect(&assemble(&skipped, &[]), limits()),
        Err(CheckpointError::Version)
    );
}

#[test]
fn a_saved_checkpoint_inspects_without_the_host() {
    let bytes = saved();
    let view = inspect(&bytes, limits()).unwrap();
    assert_eq!(view.version(), (1, 0));
    assert_eq!(view.build().len(), 64);
    assert_eq!(view.graph_abi(), "transfer/3");
    assert_eq!(view.provider(), PROVIDER);
    assert!(view.unverified_origin());
    let parts = sections(&bytes);
    assert_eq!(
        parts
            .iter()
            .map(|(tag, flags, _)| (*tag, *flags))
            .collect::<Vec<_>>(),
        [(1, 1), (2, 1), (3, 1), (4, 1), (5, 1)]
    );
    assert_eq!(parts[2].2.len(), 4 + view.graph_len());
    // Sections 1, 2 and 4 have contract 14's layout with empty lists.
    let mut identity = text("fipe.checkpoint");
    identity.extend(text(view.build()));
    identity.extend(text("transfer/3"));
    identity.extend(text(""));
    identity.extend([0; 28]);
    assert_eq!(parts[0].2, identity);
    assert_eq!(parts[1].2, [0; 12]);
    assert_eq!(parts[3].2, [0; 16]);
    let mut provider = u32::try_from(PROVIDER.len())
        .unwrap()
        .to_le_bytes()
        .to_vec();
    provider.extend(PROVIDER);
    assert_eq!(parts[4].2, provider);
    assert_eq!(assemble(&parts, &[]), bytes);
    // Sorted high extensions are skipped.
    let extended = [
        &parts[..],
        &[(0x8000, 0, vec![1, 2, 3]), (0xffff, 0, Vec::new())],
    ]
    .concat();
    let extended = assemble(&extended, &[]);
    assert_eq!(inspect(&extended, limits()).unwrap().provider(), PROVIDER);
}

#[test]
fn every_header_field_refuses_truncation() {
    let bytes = saved();
    for length in 0..32 {
        let field = [0, 8, 10, 12, 16, 24, 28]
            .into_iter()
            .rfind(|start| *start <= length)
            .unwrap();
        assert_eq!(malformed(&bytes[..length]), field, "{length}");
    }
    // Past the header, the total no longer matches.
    assert_eq!(malformed(&bytes[..32]), 16);
    assert_eq!(malformed(&bytes[..bytes.len() - 1]), 16);
}

#[test]
fn header_and_section_fields_are_canonical() {
    let bytes = saved();
    let parts = sections(&bytes);
    let at = |offset: usize, value: u8| {
        let mut bytes = bytes.clone();
        bytes[offset] = value;
        bytes
    };
    assert_eq!(inspect(&at(8, 2), limits()), Err(CheckpointError::Version));
    assert_eq!(inspect(&at(10, 1), limits()), Err(CheckpointError::Version));
    assert_eq!(malformed(&at(12, 1)), 12, "header flags");
    assert_eq!(malformed(&at(16, bytes[16] ^ 1)), 16, "total");
    assert_eq!(malformed(&at(28, 1)), 28, "reserved");
    // A wrong count fails canonical framing even with section 6 recomputed.
    let mut count = at(24, 7);
    let end = count.len() - 32;
    let covered = digest(&count[..end - 16]);
    count[end..].copy_from_slice(&covered);
    assert_eq!(malformed(&count), 24);
    // Section 1's flags, reserved field and tag.
    assert_eq!(malformed(&at(34, 0)), 32);
    assert_eq!(malformed(&at(36, 1)), 36);
    assert_eq!(malformed(&at(32, 2)), 32);
    // Sections out of order, a required section with optional flags, and
    // extensions out of order or with required flags.
    let swapped = [
        parts[1].clone(),
        parts[0].clone(),
        parts[2].clone(),
        parts[3].clone(),
        parts[4].clone(),
    ];
    assert_eq!(malformed(&assemble(&swapped, &[])), 32);
    let mut optional = parts.clone();
    optional[4].1 = 0;
    let section5 =
        32 + parts[..4].iter().map(|p| 16 + p.2.len()).sum::<usize>();
    assert_eq!(malformed(&assemble(&optional, &[])), section5);
    let end = section5 + 16 + parts[4].2.len();
    let descending = [
        &parts[..],
        &[(0x9000, 0, Vec::new()), (0x8000, 0, Vec::new())],
    ]
    .concat();
    assert_eq!(malformed(&assemble(&descending, &[])), end + 16);
    let required = [&parts[..], &[(0x8000, 1, Vec::new())]].concat();
    assert_eq!(malformed(&assemble(&required, &[])), end);
    let mut short = assemble(&parts, &[]);
    short.truncate(short.len() - 1);
    let last = short.len() - 31;
    short[last - 8] = 31;
    // Section 6's payload must be exactly 32 bytes.
    let total = short.len() as u64;
    short[16..24].copy_from_slice(&total.to_le_bytes());
    assert_eq!(malformed(&short), last - 16);
}

#[test]
fn digests_and_kinds_refuse() {
    let bytes = saved();
    let mut flipped = bytes.clone();
    *flipped.last_mut().unwrap() ^= 1;
    assert_eq!(inspect(&flipped, limits()), Err(CheckpointError::Integrity));
    let mut covered = bytes.clone();
    covered[200] ^= 1;
    assert_eq!(inspect(&covered, limits()), Err(CheckpointError::Integrity));
    for magic in [b"FIPES\0\r\n", b"FIPEI\0\r\n", b"FIPEC\0\n\r"] {
        let mut other = bytes.clone();
        other[..8].copy_from_slice(magic);
        assert_eq!(inspect(&other, limits()), Err(CheckpointError::WrongKind));
    }
    assert_eq!(inspect(b"PK", limits()), Err(CheckpointError::WrongKind));
    assert_eq!(malformed(b"FIPE"), 0);
}

#[test]
fn identifiers_and_lists_are_checked_after_the_digest() {
    let bytes = saved();
    let parts = sections(&bytes);
    let build = inspect(&bytes, limits()).unwrap().build().to_owned();
    let identity = |schema: &str, build: &str, abi: &str, label: &[u8]| {
        let mut payload = text(schema);
        payload.extend(text(build));
        payload.extend(text(abi));
        payload.extend(u32::try_from(label.len()).unwrap().to_le_bytes());
        payload.extend(label);
        payload.extend([0; 28]);
        let mut parts = parts.clone();
        parts[0].2 = payload;
        assemble(&parts, &[])
    };
    let refused = |bytes: Vec<u8>| inspect(&bytes, limits()).err().unwrap();
    assert!(inspect(
        &identity("fipe.checkpoint", &build, "transfer/3", b""),
        limits()
    )
    .is_ok());
    assert!(inspect(
        &identity("fipe.checkpoint", &build, "transfer/3", b"label"),
        limits()
    )
    .is_ok());
    let other = "0".repeat(64);
    for bytes in [
        identity("fipe.checkpoints", &build, "transfer/3", b""),
        identity("fipe.checkpoint", &other, "transfer/3", b""),
        identity("fipe.checkpoint", &build, "transfer/2", b""),
    ] {
        assert_eq!(refused(bytes), CheckpointError::Version);
    }
    // The label's text, then the first list, start this far into
    // section 1's payload, which starts at byte 48.
    let lists = 4 + 15 + 4 + 64 + 4 + 10 + 4;
    assert_eq!(
        refused(identity("fipe.checkpoint", &build, "transfer/3", b"a\xff")),
        CheckpointError::Malformed {
            offset: 48 + lists + 1
        }
    );
    // A descriptor list this version never writes.
    let mut listed = parts.clone();
    listed[0].2[lists..lists + 4].copy_from_slice(&1_u32.to_le_bytes());
    assert_eq!(
        refused(assemble(&listed, &[])),
        CheckpointError::Malformed { offset: 48 + lists }
    );
    let mut listed = parts.clone();
    listed[1].2[4] = 1;
    let section2 = 32 + 16 + parts[0].2.len() + 16;
    assert_eq!(
        refused(assemble(&listed, &[])),
        CheckpointError::Malformed {
            offset: section2 + 4
        }
    );
    // Graph and provider blobs must fill their sections exactly.
    let mut graph = parts.clone();
    graph[2].2.push(0);
    let section3 = section2 + 12 + 16;
    assert_eq!(
        refused(assemble(&graph, &[])),
        CheckpointError::Malformed {
            offset: section3 + graph[2].2.len() - 1
        }
    );
    let mut provider = parts;
    provider[4].2[0] += 1;
    let section5 = section3 + graph[2].2.len() - 1 + 16 + 16 + 16;
    assert_eq!(
        refused(assemble(&provider, &[])),
        CheckpointError::Malformed {
            offset: section5 + 4
        }
    );
}

#[test]
fn file_and_provider_ceilings_hold_at_exact_and_refuse_one_less() {
    let machine = machine();
    let bytes = machine.save_checkpoint(PROVIDER, limits()).unwrap();
    let bytes = bytes.bytes();
    let exact = bytes.len();
    let bounded = |file, provider| CheckpointLimits {
        file,
        provider,
        ..limits()
    };
    let too_large = |bound| Some(CheckpointError::LimitExceeded { bound });
    let saved = machine
        .save_checkpoint(PROVIDER, bounded(exact, PROVIDER.len()))
        .unwrap();
    assert_eq!(saved.bytes(), bytes);
    assert!(inspect(bytes, bounded(exact, PROVIDER.len())).is_ok());
    for file in [exact - 1, 0] {
        assert_eq!(
            machine
                .save_checkpoint(PROVIDER, bounded(file, PROVIDER.len()))
                .err(),
            too_large(TransferBound::Bytes)
        );
        assert_eq!(
            inspect(bytes, bounded(file, PROVIDER.len())).err(),
            too_large(TransferBound::Bytes)
        );
    }
    for provider in [PROVIDER.len() - 1, 0] {
        assert_eq!(
            machine
                .save_checkpoint(PROVIDER, bounded(exact, provider))
                .err(),
            too_large(TransferBound::Payload)
        );
        assert_eq!(
            inspect(bytes, bounded(exact, provider)).err(),
            too_large(TransferBound::Payload)
        );
    }
    // No provider bytes fit a zero ceiling.
    assert!(machine.save_checkpoint(&[], bounded(exact, 0)).is_ok());
}
