//! `.fipei` v1 parsing: the frozen fixtures, a nonempty interface built by
//! a small encoder written here, every refusal class with its offset, the
//! ceilings at exact and one-less, and mutated input that must never panic.
use fipe::artifact::{
    ArtifactError, ArtifactLimits, Export, InterfaceArtifact, Member,
    MemberKind, Source, SourceOrigin,
};
use fipe_base::codec::sha256;

/// The frozen empty fixture: package `p`, revision 1, nothing else.
const EMPTY: &str =
    "46 49 50 45 49 00 0d 0a 01 00 00 00 00 00 00 00 59 00 00 00 \
    00 00 00 00 01 00 00 00 00 00 00 00 01 00 00 00 70 01 00 00 00 00 00 00 \
    00 00 00 00 00 00 00 00 00 00 00 00 00 42 72 51 e6 e3 10 54 22 0f 55 9c \
    0a 2d e9 de f8 3d d5 57 eb 37 05 22 70 80 8f 69 88 ed 09 98 0e";

/// A documentary nonempty fixture assembled independently with Python
/// alongside the frozen grammar: `proof.ops` declaring `pub unit`.
const DOCUMENTARY: &str = "46 49 50 45 49 00 0d 0a 01 00 00 00 00 00 00 00 \
    07 01 00 00 00 00 00 00 01 00 00 00 00 00 00 00 05 00 00 00 70 72 6f 6f \
    66 01 00 00 00 00 00 00 00 01 00 00 00 4d 00 00 00 02 09 00 00 00 70 72 \
    6f 6f 66 2e 6f 70 73 01 00 00 00 00 00 00 00 bf bd ab 50 23 83 6c 3b 6d \
    6d 39 40 e5 41 b0 b5 df 63 11 ff e3 7e 52 3e f6 32 f7 4c 48 ce 4e 37 13 \
    00 00 00 70 75 62 20 75 6e 69 74 3a 20 28 29 20 2d 3e 20 28 29 0a 01 00 \
    00 00 3b 00 00 00 00 00 00 00 00 0e 00 00 00 70 72 6f 6f 66 2e 6f 70 73 \
    2e 75 6e 69 74 00 00 00 00 13 00 00 00 00 00 00 00 13 00 00 00 0a 00 00 \
    00 11 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 00 16 00 00 \
    00 0e 00 00 00 70 72 6f 6f 66 2e 6f 70 73 2e 75 6e 69 74 00 00 00 00 b3 \
    ad 42 a4 0b a3 a9 c8 9c 51 ed 1c f6 27 bb c0 ac f1 bf 21 e9 78 73 2a 75 \
    49 e8 28 72 b7 72 aa";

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

// The encoder: the grammar's records as plain fields, written in order.

struct Src {
    origin: u8,
    name: Vec<u8>,
    revision: u64,
    digest: [u8; 32],
    declarations: Vec<u8>,
}
struct Mem {
    source: u32,
    kind: u8,
    name: Vec<u8>,
    /// original, declaration, signature and docs, each start then end.
    spans: [u32; 8],
    dependencies: Vec<u32>,
}
struct Exp {
    path: Vec<u8>,
    member: u32,
}
struct Art {
    package: Vec<u8>,
    revision: u64,
    sources: Vec<Src>,
    members: Vec<Mem>,
    exports: Vec<Exp>,
}

fn u32s(out: &mut Vec<u8>, value: usize) {
    out.extend(u32::try_from(value).unwrap().to_le_bytes());
}
fn text(out: &mut Vec<u8>, bytes: &[u8]) {
    u32s(out, bytes.len());
    out.extend(bytes);
}
fn framed(out: &mut Vec<u8>, record: &[u8]) {
    text(out, record);
}

impl Art {
    fn payload(&self) -> Vec<u8> {
        let mut out = Vec::new();
        text(&mut out, &self.package);
        out.extend(self.revision.to_le_bytes());
        u32s(&mut out, self.sources.len());
        for source in &self.sources {
            let mut record = vec![source.origin];
            text(&mut record, &source.name);
            record.extend(source.revision.to_le_bytes());
            record.extend(source.digest);
            text(&mut record, &source.declarations);
            framed(&mut out, &record);
        }
        u32s(&mut out, self.members.len());
        for member in &self.members {
            let mut record = member.source.to_le_bytes().to_vec();
            record.push(member.kind);
            text(&mut record, &member.name);
            for span in member.spans {
                record.extend(span.to_le_bytes());
            }
            u32s(&mut record, member.dependencies.len());
            for dependency in &member.dependencies {
                record.extend(dependency.to_le_bytes());
            }
            framed(&mut out, &record);
        }
        u32s(&mut out, self.exports.len());
        for export in &self.exports {
            let mut record = Vec::new();
            text(&mut record, &export.path);
            record.extend(export.member.to_le_bytes());
            framed(&mut out, &record);
        }
        out
    }
    fn bytes(&self) -> Vec<u8> {
        seal(&self.payload())
    }
    /// The encoder's input that the parsed `view` describes.
    fn of(view: &InterfaceArtifact<'_>) -> Self {
        Self {
            package: view.package().into(),
            revision: view.revision(),
            sources: view
                .sources()
                .iter()
                .map(|source| Src {
                    origin: source.origin as u8,
                    name: source.name.into(),
                    revision: source.revision,
                    digest: source.digest,
                    declarations: source.declarations.into(),
                })
                .collect(),
            members: view
                .members()
                .iter()
                .map(|member| {
                    let [o, d, s, c] = [
                        &member.original,
                        &member.declaration,
                        &member.signature,
                        &member.docs,
                    ];
                    Mem {
                        source: member.source,
                        kind: member.kind as u8,
                        name: member.name.into(),
                        spans: [
                            o.start, o.end, d.start, d.end, s.start, s.end,
                            c.start, c.end,
                        ],
                        dependencies: member.dependencies.clone(),
                    }
                })
                .collect(),
            exports: view
                .exports()
                .iter()
                .map(|export| Exp {
                    path: export.path.into(),
                    member: export.member,
                })
                .collect(),
        }
    }
}

/// Header, `payload`, then the digest of both.
fn seal(payload: &[u8]) -> Vec<u8> {
    let total = 32 + payload.len() + 32;
    let mut out = b"FIPEI\0\r\n".to_vec();
    out.extend([1, 0, 0, 0, 0, 0, 0, 0]);
    out.extend(u64::try_from(total).unwrap().to_le_bytes());
    out.extend([1, 0, 0, 0, 0, 0, 0, 0]);
    out.extend(payload);
    let tail = digest(&out);
    out.extend(tail);
    out
}

/// Recomputes the tail after a payload edit, keeping the header's total.
fn reseal(bytes: &mut [u8]) {
    let end = bytes.len() - 32;
    let tail = digest(&bytes[..end]);
    bytes[end..].copy_from_slice(&tail);
}

const DOCS: &str = "/// Does nothing.\n";
const UNIT: &str = "pub unit: () -> ()";

/// Two sources (one with no members); a documented, aliased `pub unit`
/// whose contract names an undisclosed helper, which names it back.
fn nonempty() -> Art {
    let declarations = format!("{DOCS}{UNIT}\n");
    let start = u32::try_from(DOCS.len()).unwrap();
    let end = start + u32::try_from(UNIT.len()).unwrap();
    Art {
        package: b"pkg".to_vec(),
        revision: 2,
        sources: vec![
            Src {
                origin: 0,
                name: b"prelude".to_vec(),
                revision: 1,
                digest: [1; 32],
                declarations: b"type Unit\n".to_vec(),
            },
            Src {
                origin: 3,
                name: b"m".to_vec(),
                revision: 3,
                digest: [7; 32],
                declarations: declarations.into_bytes(),
            },
        ],
        members: vec![
            Mem {
                source: 1,
                kind: 0,
                name: b"m.unit".to_vec(),
                spans: [0, 40, start, end, start + 4, end, 0, start - 1],
                dependencies: vec![1],
            },
            Mem {
                source: 1,
                kind: 5,
                name: b"m.helper".to_vec(),
                spans: [50, 70, 0, 0, 0, 0, 0, 0],
                dependencies: vec![0],
            },
        ],
        exports: vec![
            Exp {
                path: b"m.nothing".to_vec(),
                member: 0,
            },
            Exp {
                path: b"m.unit".to_vec(),
                member: 0,
            },
        ],
    }
}

fn parse(bytes: &[u8]) -> Result<InterfaceArtifact<'_>, ArtifactError> {
    InterfaceArtifact::parse(bytes, ArtifactLimits::default())
}

fn find(bytes: &[u8], needle: &[u8]) -> u64 {
    let at = bytes
        .windows(needle.len())
        .position(|w| w == needle)
        .unwrap();
    u64::try_from(at).unwrap()
}

/// The error for `art` after `edit`, encoded and sealed.
fn refusal(edit: impl FnOnce(&mut Art)) -> (Vec<u8>, ArtifactError) {
    let mut art = nonempty();
    edit(&mut art);
    let bytes = art.bytes();
    let error = parse(&bytes).unwrap_err();
    (bytes, error)
}

#[test]
fn frozen_empty_fixture_parses() {
    let bytes = hex(EMPTY);
    assert_eq!(bytes.len(), 89);
    assert_eq!(
        &sha256::hex(&digest(&bytes[..57])),
        b"427251e6e31054220f559c0a2de9def83dd557eb37052270808f6988ed09980e",
    );
    let view = parse(&bytes).unwrap();
    assert_eq!((view.package(), view.revision()), ("p", 1));
    assert!(view.sources().is_empty());
    assert!(view.members().is_empty());
    assert!(view.exports().is_empty());
    assert!(view.unverified_origin());
    assert_eq!(Art::of(&view).bytes(), bytes);
}

#[test]
fn documentary_fixture_parses() {
    let bytes = hex(DOCUMENTARY);
    assert_eq!(bytes.len(), 263);
    let view = parse(&bytes).unwrap();
    assert_eq!((view.package(), view.revision()), ("proof", 1));
    let [source] = view.sources() else { panic!() };
    assert_eq!(source.origin, SourceOrigin::Host);
    assert_eq!(source.name, "proof.ops");
    assert_eq!(source.declarations, "pub unit: () -> ()\n");
    let [member] = view.members() else { panic!() };
    assert_eq!(
        (member.kind, member.name),
        (MemberKind::Value, "proof.ops.unit")
    );
    assert_eq!(member.declaration, 0..19);
    assert_eq!(
        view.exports(),
        [Export {
            path: "proof.ops.unit",
            member: 0
        }]
    );
    assert_eq!(Art::of(&view).bytes(), bytes);
}

#[test]
fn nonempty_interface_parses_back_to_its_fields() {
    let bytes = nonempty().bytes();
    let view = parse(&bytes).unwrap();
    assert_eq!((view.package(), view.revision()), ("pkg", 2));
    let declarations = format!("{DOCS}{UNIT}\n");
    assert_eq!(
        view.sources(),
        [
            Source {
                origin: SourceOrigin::Prelude,
                name: "prelude",
                revision: 1,
                digest: [1; 32],
                declarations: "type Unit\n",
            },
            Source {
                origin: SourceOrigin::File,
                name: "m",
                revision: 3,
                digest: [7; 32],
                declarations: &declarations,
            },
        ]
    );
    let [unit, helper] = view.members() else {
        panic!()
    };
    assert_eq!(
        *unit,
        Member {
            source: 1,
            kind: MemberKind::Value,
            name: "m.unit",
            original: 0..40,
            declaration: 18..36,
            signature: 22..36,
            docs: 0..17,
            dependencies: vec![1],
        }
    );
    let text = view.sources()[1].declarations;
    assert_eq!(&text[18..36], UNIT);
    assert_eq!(&text[22..36], "unit: () -> ()");
    assert_eq!(&text[0..17], "/// Does nothing.");
    assert_eq!(helper.kind, MemberKind::ContractDependency);
    assert_eq!(helper.declaration, 0..0);
    assert_eq!(helper.dependencies, [0]);
    assert_eq!(
        view.exports(),
        [
            Export {
                path: "m.nothing",
                member: 0
            },
            Export {
                path: "m.unit",
                member: 0
            },
        ]
    );
    assert!(view.unverified_origin());
    assert_eq!(Art::of(&view).bytes(), bytes);
}

#[test]
fn header_refusals() {
    let good = nonempty().bytes();
    let edited = |at: usize, value: u8| {
        let mut bytes = good.clone();
        bytes[at] = value;
        parse(&bytes).unwrap_err()
    };
    assert_eq!(edited(0, b'G'), ArtifactError::WrongKind);
    assert_eq!(edited(7, 0), ArtifactError::WrongKind);
    assert_eq!(edited(8, 2), ArtifactError::Version);
    assert_eq!(edited(10, 1), ArtifactError::Version);
    assert_eq!(edited(12, 1), ArtifactError::Flags);
    assert_eq!(edited(15, 0x80), ArtifactError::Flags);
    assert_eq!(edited(16, good[16] + 1), ArtifactError::Length { at: 16 });
    assert_eq!(edited(23, 1), ArtifactError::Length { at: 16 });
    assert_eq!(edited(24, 2), ArtifactError::Encoding);
    assert_eq!(edited(28, 1), ArtifactError::Flags);
    // A byte after the tail, with the header's total unchanged.
    let mut longer = good.clone();
    longer.push(0);
    assert_eq!(
        parse(&longer).unwrap_err(),
        ArtifactError::Length { at: 16 }
    );
    // A header that claims no room for the tail.
    let mut short = hex(EMPTY)[..32].to_vec();
    short[16] = 32;
    assert_eq!(parse(&short).unwrap_err(), ArtifactError::Length { at: 16 });
}

#[test]
fn header_diagnostics_keep_the_detail_and_only_report_known_offsets() {
    let mut bytes = hex(EMPTY);
    for at in [12, 28] {
        bytes[at] = 1;
        let error = parse(&bytes).unwrap_err();
        assert_eq!(error.to_string(), "nonzero interface artifact flags");
        assert_eq!(
            error.diagnostic().to_string(),
            "error[ART004] artifact.flags: nonzero interface artifact flags"
        );
        bytes[at] = 0;
    }
    let error = parse(&bytes[..30]).unwrap_err();
    assert_eq!(error.to_string(), "interface artifact length at byte 28");
    assert_eq!(
        error.diagnostic().to_string(),
        "error[ART005] artifact.length: interface artifact length at byte 28"
    );
}

#[test]
fn every_truncation_is_a_length_refusal() {
    for bytes in [hex(EMPTY), hex(DOCUMENTARY), nonempty().bytes()] {
        for end in 0..bytes.len() {
            let error = parse(&bytes[..end]).unwrap_err();
            // The field that ran out; any whole header has the wrong total.
            let field = if end >= 32 {
                16
            } else {
                [0, 8, 10, 12, 16, 24, 28]
                    .into_iter()
                    .rfind(|&field| field <= end)
                    .unwrap()
            };
            let at = u64::try_from(field).unwrap();
            assert_eq!(error, ArtifactError::Length { at }, "{end}");
        }
    }
}

#[test]
fn damage_is_an_integrity_refusal() {
    for bytes in [hex(EMPTY), nonempty().bytes()] {
        for at in [32, 40, bytes.len() - 33, bytes.len() - 1] {
            let mut damaged = bytes.clone();
            damaged[at] ^= 1;
            assert_eq!(parse(&damaged).unwrap_err(), ArtifactError::Integrity);
        }
    }
}

#[test]
fn text_refusals() {
    let (bytes, error) = refusal(|art| art.sources[1].declarations[18] = 0xff);
    assert_eq!(
        error,
        ArtifactError::Utf8 {
            at: find(&bytes, b"/// Does") + 18
        }
    );
    let (_, error) = refusal(|art| art.package = vec![b'p', 0xc3]);
    assert_eq!(error, ArtifactError::Utf8 { at: 32 + 4 + 1 });
    let (bytes, error) = refusal(|art| art.members[0].name = b"m.u\0".to_vec());
    assert_eq!(
        error,
        ArtifactError::Utf8 {
            at: find(&bytes, b"m.u\0") + 3
        }
    );
    let (bytes, error) = refusal(|art| art.exports[1].path = b"\0".to_vec());
    let path = bytes.len() - 32 - 4 - 1;
    assert_eq!(
        error,
        ArtifactError::Utf8 {
            at: u64::try_from(path).unwrap()
        }
    );
    // A NUL inside declaration text is text, not a name.
    let mut art = nonempty();
    art.sources[0].declarations = b"type\0Unit".to_vec();
    assert!(parse(&art.bytes()).is_ok());
}

#[test]
fn order_refusals() {
    // Sources are checked before any member names them.
    let (bytes, error) = refusal(|art| art.sources.swap(0, 1));
    assert_eq!(
        error,
        ArtifactError::Order {
            at: find(&bytes, b"prelude") - 9
        }
    );
    let (bytes, error) = refusal(|art| art.sources[1].origin = 0);
    assert_eq!(
        error,
        ArtifactError::Order {
            at: find(&bytes, b"type Unit\n") + 10
        }
    );
    let (bytes, error) = refusal(|art| art.members.swap(0, 1));
    assert_eq!(
        error,
        ArtifactError::Order {
            at: find(&bytes, b"m.unit") - 9 - 4
        }
    );
    let (bytes, error) =
        refusal(|art| art.members[1].spans[..2].copy_from_slice(&[0, 39]));
    assert_eq!(
        error,
        ArtifactError::Order {
            at: find(&bytes, b"m.helper") - 9 - 4
        }
    );
    // No duplicate original target: two identical members in one source.
    let (bytes, error) = refusal(|art| {
        let unit = &art.members[0];
        art.members[1] = Mem {
            source: unit.source,
            kind: unit.kind,
            name: unit.name.clone(),
            spans: unit.spans,
            dependencies: unit.dependencies.clone(),
        };
    });
    let first = find(&bytes, b"m.unit");
    let index = usize::try_from(first).unwrap() + 1;
    let second = first + 1 + find(&bytes[index..], b"m.unit");
    assert_eq!(error, ArtifactError::Order { at: second - 9 - 4 });
    let (bytes, error) = refusal(|art| art.exports.swap(0, 1));
    assert_eq!(
        error,
        ArtifactError::Order {
            at: find(&bytes, b"m.nothing") - 8
        }
    );
    let (bytes, error) =
        refusal(|art| art.exports[1].path = b"m.nothing".to_vec());
    let second = find(&bytes, b"m.nothing") + 9 + 4;
    assert_eq!(error, ArtifactError::Order { at: second });
    let (bytes, error) =
        refusal(|art| art.members[0].dependencies = vec![1, 1]);
    let list = find(&bytes, b"m.unit") + 6 + 32 + 4;
    assert_eq!(error, ArtifactError::Order { at: list + 4 });
}

#[test]
fn reference_refusals() {
    let (bytes, error) = refusal(|art| art.sources[1].origin = 4);
    assert_eq!(
        error,
        ArtifactError::Reference {
            at: find(&bytes, b"type Unit\n") + 10 + 4
        }
    );
    let (bytes, error) = refusal(|art| art.members[1].kind = 6);
    assert_eq!(
        error,
        ArtifactError::Reference {
            at: find(&bytes, b"m.helper") - 5
        }
    );
    let (bytes, error) = refusal(|art| art.members[0].source = 2);
    assert_eq!(
        error,
        ArtifactError::Reference {
            at: find(&bytes, b"m.unit") - 9
        }
    );
    let (bytes, error) = refusal(|art| art.members[1].dependencies = vec![2]);
    let list = find(&bytes, b"m.helper") + 8 + 32 + 4;
    assert_eq!(error, ArtifactError::Reference { at: list });
    let (bytes, error) = refusal(|art| art.exports[0].member = 2);
    assert_eq!(
        error,
        ArtifactError::Reference {
            at: find(&bytes, b"m.nothing") + 9
        }
    );
    let (bytes, error) = refusal(|art| art.exports[1].member = 1);
    let member = bytes.len() - 32 - 4;
    assert_eq!(
        error,
        ArtifactError::Reference {
            at: u64::try_from(member).unwrap()
        }
    );
    let (_, error) = refusal(|art| art.revision = 0);
    assert_eq!(error, ArtifactError::Reference { at: 32 + 4 + 3 });
    let (bytes, error) = refusal(|art| art.sources[0].revision = 0);
    assert_eq!(
        error,
        ArtifactError::Reference {
            at: find(&bytes, b"prelude") + 7
        }
    );
}

#[test]
fn span_refusals() {
    let unit = |edit: fn(&mut [u32; 8])| {
        let (bytes, error) = refusal(|art| edit(&mut art.members[0].spans));
        let spans = find(&bytes, b"m.unit") + 6;
        let ArtifactError::Span { at } = error else {
            panic!("{error:?}")
        };
        at - spans
    };
    // At the original, declaration, signature and docs fields: a reversed
    // original; a declaration past the text or reversed; a signature
    // starting before or ending after its declaration, or empty; docs
    // past the text, or empty but not `0..0`.
    assert_eq!(unit(|s| s[..2].copy_from_slice(&[41, 40])), 0);
    assert_eq!(unit(|s| s[3] = 38), 8);
    assert_eq!(unit(|s| s[2..4].copy_from_slice(&[36, 18])), 8);
    assert_eq!(unit(|s| s[4] = 17), 16);
    assert_eq!(unit(|s| s[5..7].copy_from_slice(&[37, 0])), 16);
    assert_eq!(unit(|s| s[4] = 36), 16);
    assert_eq!(unit(|s| s[7] = 38), 24);
    assert_eq!(unit(|s| s[6..8].copy_from_slice(&[5, 5])), 24);
    // A span that splits a character.
    let (bytes, error) = refusal(|art| {
        art.sources[1].declarations.splice(0..1, "\u{d55c}".bytes());
        art.members[0].spans[2..6].copy_from_slice(&[1, 38, 22, 38]);
        art.members[0].spans[7] = 2;
    });
    let spans = find(&bytes, b"m.unit") + 6;
    assert_eq!(error, ArtifactError::Span { at: spans + 8 });
    // An undisclosed helper keeps empty spans; a disclosed member may not.
    let (bytes, error) = refusal(|art| art.members[1].kind = 4);
    let spans = find(&bytes, b"m.helper") + 8;
    assert_eq!(error, ArtifactError::Span { at: spans + 16 });
}

#[test]
fn framing_refusals() {
    // A byte left inside the second export's frame.
    let mut payload = nonempty().payload();
    let at = payload.len() - 4 - 6 - 4 - 4;
    payload[at] += 1;
    payload.push(0);
    let bytes = seal(&payload);
    assert_eq!(
        parse(&bytes).unwrap_err(),
        ArtifactError::Length {
            at: u64::try_from(bytes.len() - 32 - 1).unwrap()
        }
    );
    // A byte after the last export.
    let mut payload = nonempty().payload();
    payload.push(0);
    let bytes = seal(&payload);
    assert_eq!(
        parse(&bytes).unwrap_err(),
        ArtifactError::Length {
            at: u64::try_from(bytes.len() - 33).unwrap()
        }
    );
    // A count that cannot fit in what is left, even under no ceilings.
    let mut payload = hex(EMPTY)[32..57].to_vec();
    payload[21..25].copy_from_slice(&u32::MAX.to_le_bytes());
    let bytes = seal(&payload);
    let open = ArtifactLimits {
        bytes: usize::MAX,
        sources: usize::MAX,
        members: usize::MAX,
        exports: usize::MAX,
        name: usize::MAX,
        declaration: usize::MAX,
        declarations: usize::MAX,
        dependencies: usize::MAX,
        allocations: usize::MAX,
    };
    assert_eq!(
        InterfaceArtifact::parse(&bytes, open).unwrap_err(),
        ArtifactError::Length { at: 32 + 21 }
    );
    assert_eq!(
        parse(&bytes).unwrap_err(),
        ArtifactError::Limit { at: 32 + 21 }
    );
    // A name length past the input, under no ceilings.
    let mut payload = hex(EMPTY)[32..57].to_vec();
    payload[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    let bytes = seal(&payload);
    assert_eq!(
        InterfaceArtifact::parse(&bytes, open).unwrap_err(),
        ArtifactError::Length { at: 36 }
    );
    assert_eq!(parse(&bytes).unwrap_err(), ArtifactError::Limit { at: 32 });
}

#[test]
fn empty_input_under_a_zero_budget() {
    let zero = ArtifactLimits {
        bytes: 0,
        sources: 0,
        members: 0,
        exports: 0,
        name: 0,
        declaration: 0,
        declarations: 0,
        dependencies: 0,
        allocations: 0,
    };
    assert_eq!(
        InterfaceArtifact::parse(&[], zero).unwrap_err(),
        ArtifactError::Length { at: 0 }
    );
    assert_eq!(
        InterfaceArtifact::parse(&hex(EMPTY), zero).unwrap_err(),
        ArtifactError::Limit { at: 0 }
    );
}

/// Selects one ceiling of a limits value.
type Field = fn(&mut ArtifactLimits) -> &mut usize;

#[test]
fn each_ceiling_holds_at_exact_and_refuses_one_less() {
    let bytes = nonempty().bytes();
    let art = nonempty();
    let longest =
        |lengths: &mut dyn Iterator<Item = usize>| lengths.max().unwrap();
    let names = [
        art.package.len(),
        art.sources[0].name.len(),
        art.sources[1].name.len(),
    ]
    .into_iter()
    .chain(art.members.iter().map(|member| member.name.len()))
    .chain(art.exports.iter().map(|export| export.path.len()));
    let declaration =
        longest(&mut art.sources.iter().map(|s| s.declarations.len()));
    let declarations = art.sources.iter().map(|s| s.declarations.len()).sum();
    let allocations = 2 * size_of::<Source<'_>>()
        + 2 * size_of::<Member<'_>>()
        + 2 * size_of::<Export<'_>>()
        + 2 * 4;
    // Each limit, its exact value and the byte reported one below it.
    // The export table is reserved just after its count.
    let ceilings: [(Field, usize, u64); 9] = [
        (|limits| &mut limits.bytes, bytes.len(), 410),
        (|limits| &mut limits.sources, 2, 47),
        (|limits| &mut limits.members, 2, 212),
        (|limits| &mut limits.exports, 2, 336),
        (|limits| &mut limits.name, longest(&mut names.clone()), 344),
        (|limits| &mut limits.declaration, declaration, 171),
        (|limits| &mut limits.declarations, declarations, 171),
        (|limits| &mut limits.dependencies, 2, 328),
        (|limits| &mut limits.allocations, allocations, 340),
    ];
    assert_eq!(longest(&mut names.clone()), 9);
    assert!(declarations > declaration);
    for (index, (field, exact, offset)) in ceilings.into_iter().enumerate() {
        let at = |value| {
            let mut limits = ArtifactLimits::default();
            *field(&mut limits) = value;
            InterfaceArtifact::parse(&bytes, limits)
        };
        assert!(at(exact).is_ok(), "ceiling {index}");
        assert_eq!(
            at(exact - 1).unwrap_err(),
            ArtifactError::Limit { at: offset },
            "ceiling {index}"
        );
    }
}

#[test]
fn default_ceilings() {
    let limits = ArtifactLimits::default();
    assert_eq!(limits.bytes, 64 << 20);
    assert_eq!(
        (limits.sources, limits.members, limits.exports),
        (1024, 65_536, 65_536)
    );
    assert_eq!(
        (limits.name, limits.declaration, limits.declarations),
        (4096, 1 << 20, 32 << 20)
    );
    assert_eq!(
        (limits.dependencies, limits.allocations),
        (4 << 20, 128 << 20)
    );
}

/// Mutated input never panics, and whatever parses re-encodes to exactly
/// the input: the parser accepts only canonical artifacts.
#[test]
fn mutations_never_panic_and_accept_only_canonical_bytes() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % (1 << 32)).unwrap()
    };
    let fixtures = [hex(EMPTY), hex(DOCUMENTARY), nonempty().bytes()];
    let (mut accepted, mut refused) = (0, 0);
    for round in 0..900 {
        let mut bytes = fixtures[round % 3].clone();
        for _ in 0..=next() % 3 {
            let at = next() % bytes.len();
            match next() % 4 {
                0 => bytes[at] ^= 1 << (next() % 8),
                1 => bytes[at] = 0,
                2 => bytes[at] = 0xff,
                _ => bytes[at] = bytes[at].wrapping_add(1),
            }
        }
        // Two in three keep a valid tail so the payload rules are reached.
        if round % 3 != 0 && bytes.len() > 64 {
            reseal(&mut bytes);
        }
        match parse(&bytes) {
            Ok(view) => {
                assert_eq!(Art::of(&view).bytes(), bytes, "round {round}");
                accepted += 1;
            }
            Err(_) => refused += 1,
        }
    }
    assert!(accepted > 0 && refused > 0, "{accepted} {refused}");
}
