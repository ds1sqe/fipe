//! `Prepared::pair_interface`: an interface file pairs with the owner it
//! was written from, and with no other.
use super::*;
use fipe::artifact::{MemberKind, PairError};

const TWICE: &str = "## The library.\n\n## Doubles.\n\
                     pub twice: Integer -> Integer = x => x + x\n";
const HELPER: &str = "helper = 7\n## Gives the helper.\n\
                      pub seven: Integer -> Integer = x => x\n";
const FACADE: &str = "pub use lib.twice\n";

fn pair(
    owner: &Prepared,
    bytes: &[u8],
    revision: u64,
) -> Result<(), PairError> {
    owner.pair_interface(
        &parse_bytes(bytes),
        "pkg",
        revision,
        ArtifactLimits::default(),
        interface_limits(),
    )
}

/// An owner of `lib`, `other` and a `facade` that re-exports `lib.twice`.
fn owner(lib: &str, facade: &str) -> Prepared {
    library(
        &Declarations::new(),
        &[
            ("lib", lib, &[]),
            ("other", OTHER, &[]),
            ("facade", facade, &["lib"]),
        ],
    )
}

const ALL: [&str; 3] = ["facade.twice", "lib.twice", "other.other"];

/// Seals `bytes` again after a change by hand: the tail is recomputed, so
/// the reader takes the file.
fn seal(mut bytes: Vec<u8>) -> Vec<u8> {
    let end = bytes.len() - 32;
    let mut tail = sha256::Sha256::new();
    tail.update(&bytes[..end]);
    bytes[end..].copy_from_slice(&tail.finish());
    bytes
}

/// Replaces the first `old` in `bytes` with `new` of the same length.
fn change(bytes: &[u8], old: &str, new: &str) -> Vec<u8> {
    assert_eq!(old.len(), new.len());
    let at = bytes
        .windows(old.len())
        .position(|window| window == old.as_bytes())
        .unwrap();
    let mut bytes = bytes.to_vec();
    bytes[at..at + old.len()].copy_from_slice(new.as_bytes());
    seal(bytes)
}

fn written() -> Vec<u8> {
    write(&owner(TWICE, FACADE), &ALL, None).unwrap()
}

/// The position of the source `name` in the file: where a refusal counts.
fn source_at(bytes: &[u8], name: &str) -> usize {
    let view = parse_bytes(bytes);
    view.sources().iter().position(|s| s.name == name).unwrap()
}

#[test]
fn a_fresh_artifact_pairs() {
    let bytes = written();
    assert_eq!(pair(&owner(TWICE, FACADE), &bytes, 1), Ok(()));
    // The same owner pairs again with the file of its own later revision.
    let later = with_package_revision(&bytes, 5);
    assert_eq!(pair(&owner(TWICE, FACADE), &later, 5), Ok(()));
    let paths = path_library();
    let bytes = write(&paths, &PATH_EXPORTS, None).unwrap();
    assert_eq!(pair(&paths, &bytes, 1), Ok(()));
}

#[test]
fn extra_owner_exports_pair() {
    // The file lists one export; the owner has two more public members,
    // never written again, and a source (`other`) that the file records.
    let bytes = write(&owner(TWICE, FACADE), &["lib.twice"], None).unwrap();
    assert_eq!(parse_bytes(&bytes).exports().len(), 1);
    assert_eq!(pair(&owner(TWICE, FACADE), &bytes, 1), Ok(()));
}

#[test]
fn a_wrong_revision_is_refused_before_anything_is_written() {
    let bytes = written();
    // Expect `Revision`: the file is revision 1. Only a check made first
    // refuses it, for the owner would otherwise write the same file.
    for asked in [0, 2, u64::MAX] {
        assert_eq!(
            pair(&owner(TWICE, FACADE), &bytes, asked),
            Err(PairError::Revision)
        );
    }
}

#[test]
fn another_package_is_refused_before_anything_is_written() {
    let bytes = written();
    // Expect `Package`, not `Write(Lineage)`: the name is compared before
    // the file is used as the earlier interface.
    let error = owner(TWICE, FACADE)
        .pair_interface(
            &parse_bytes(&bytes),
            "pkg2",
            1,
            ArtifactLimits::default(),
            interface_limits(),
        )
        .unwrap_err();
    assert_eq!(error, PairError::Package);
}

#[test]
fn an_edit_of_a_private_helper_body_is_a_source_difference() {
    let bytes = write(
        &library(&Declarations::new(), &[("lib", HELPER, &[])]),
        &["lib.seven"],
        None,
    )
    .unwrap();
    let edited = library(
        &Declarations::new(),
        &[("lib", &HELPER.replace("= 7", "= 8"), &[])],
    );
    // Expect `Source` at the position of `lib`: the declaration text is
    // equal (the helper is private) and only the digest of the source
    // tells the two apart.
    let at = source_at(&bytes, "lib");
    assert_eq!(
        source(&parse_bytes(&bytes), "lib").declarations,
        source(
            &parse_bytes(&write(&edited, &["lib.seven"], None).unwrap()),
            "lib"
        )
        .declarations
    );
    assert_eq!(
        pair(&edited, &bytes, 1),
        Err(PairError::Source { index: at })
    );
}

#[test]
fn a_documentation_only_edit_is_a_source_difference() {
    let bytes = written();
    // Expect `Source` at `lib`: the digest and the declaration text both
    // moved; the walk names the first source, and `facade` and `other`
    // come out equal.
    let edited = owner(&TWICE.replace("Doubles.", "Doubles it."), FACADE);
    let at = source_at(&bytes, "lib");
    assert_eq!(
        pair(&edited, &bytes, 1),
        Err(PairError::Source { index: at })
    );
}

#[test]
fn a_swapped_owner_with_the_same_signature_is_a_source_difference() {
    let bytes = written();
    // Expect `Source` at `lib`: the same public signature, another body.
    let swapped = owner(&TWICE.replace("x => x + x", "x => 2 * x"), FACADE);
    let at = source_at(&bytes, "lib");
    assert_eq!(
        pair(&swapped, &bytes, 1),
        Err(PairError::Source { index: at })
    );
    // Expect `Source` for a source the file lacks, at its end.
    let more = library(
        &Declarations::new(),
        &[
            ("lib", TWICE, &[]),
            ("other", OTHER, &[]),
            ("facade", FACADE, &["lib"]),
            ("zeta", OTHER, &[]),
        ],
    );
    let count = parse_bytes(&bytes).sources().len();
    assert_eq!(
        pair(&more, &bytes, 1),
        Err(PairError::Source { index: count })
    );
}

#[test]
fn a_changed_declaration_text_with_the_tail_recomputed_is_refused() {
    let bytes = written();
    // The digest and the length of the text stay, so only the text of
    // `lib` differs. Expect `Source` at `lib`; a pairing that compared
    // digests alone would pass.
    let changed = change(&bytes, "## Doubles.", "## Doubled.");
    assert!(
        InterfaceArtifact::parse(&changed, ArtifactLimits::default()).is_ok()
    );
    let at = source_at(&bytes, "lib");
    assert_eq!(
        pair(&owner(TWICE, FACADE), &changed, 1),
        Err(PairError::Source { index: at })
    );
}

#[test]
fn a_changed_member_name_is_a_member_difference() {
    let bytes = written();
    // Every source is the owner's; the name of the one member of `lib`
    // differs. Expect `Member` at the first member whose name holds it.
    let changed = change(&bytes, "lib.twice", "lib.twico");
    let at = parse_bytes(&bytes)
        .members()
        .iter()
        .position(|m| m.name == "lib.twice")
        .unwrap();
    assert_eq!(
        pair(&owner(TWICE, FACADE), &changed, 1),
        Err(PairError::Member { index: at })
    );
}

/// Where the name of the member `name` starts in `bytes`, and the
/// position of the member in the file.
fn member_name_at(bytes: &[u8], name: &str) -> (usize, usize) {
    let at = bytes
        .windows(name.len())
        .position(|window| window == name.as_bytes())
        .unwrap();
    let index = parse_bytes(bytes)
        .members()
        .iter()
        .position(|m| m.name == name)
        .unwrap();
    (at, index)
}

#[test]
fn a_changed_member_kind_is_a_member_difference() {
    let bytes = written();
    // The kind byte stands before the length of the name. Expect `Member`
    // at the member: a walk that compares names only would pass.
    let (at, index) = member_name_at(&bytes, "lib.twice");
    let mut changed = bytes;
    assert_eq!(changed[at - 5], MemberKind::Value as u8);
    changed[at - 5] = MemberKind::Method as u8;
    let changed = seal(changed);
    assert_eq!(
        parse_bytes(&changed).members()[index].kind,
        MemberKind::Method
    );
    assert_eq!(
        pair(&owner(TWICE, FACADE), &changed, 1),
        Err(PairError::Member { index })
    );
}

#[test]
fn a_changed_member_span_is_a_member_difference() {
    let bytes = written();
    // The start of the original span moves by one byte (the reader checks
    // only that it stays before the end). Expect `Member` at the member:
    // a walk that leaves the spans out would pass.
    let (at, index) = member_name_at(&bytes, "lib.twice");
    let start = at + "lib.twice".len();
    let mut changed = bytes.clone();
    changed[start] += 1;
    let changed = seal(changed);
    let (old, new) = (parse_bytes(&bytes), parse_bytes(&changed));
    assert_eq!(
        new.members()[index].original.start,
        old.members()[index].original.start + 1
    );
    assert_eq!(
        pair(&owner(TWICE, FACADE), &changed, 1),
        Err(PairError::Member { index })
    );
}

#[test]
fn a_changed_member_dependency_is_a_member_difference() {
    let bytes = written();
    // A member that refers to one other member now refers to a third.
    // Expect `Member` at it: the name, kind and spans are the owner's.
    let view = parse_bytes(&bytes);
    let (index, member) = view
        .members()
        .iter()
        .enumerate()
        .find(|(_, m)| m.dependencies.len() == 1)
        .unwrap();
    let old = member.dependencies[0] as usize;
    let new = (0..view.members().len())
        .find(|&at| at != index && at != old)
        .and_then(|at| u32::try_from(at).ok())
        .unwrap();
    let (at, _) = member_name_at(&bytes, member.name);
    // Four spans of two numbers, then the count, then the first index.
    let place = at + member.name.len() + 32 + 4;
    let mut changed = bytes.clone();
    changed[place..place + 4].copy_from_slice(&new.to_le_bytes());
    let changed = seal(changed);
    assert_eq!(parse_bytes(&changed).members()[index].dependencies, [new]);
    assert_eq!(
        pair(&owner(TWICE, FACADE), &changed, 1),
        Err(PairError::Member { index })
    );
}

/// Sets the revision of the source `name` of `bytes` and seals them.
fn with_source_revision(bytes: &[u8], name: &str, revision: u64) -> Vec<u8> {
    let mut key = u32::try_from(name.len()).unwrap().to_le_bytes().to_vec();
    key.extend(name.as_bytes());
    let at =
        bytes.windows(key.len()).position(|w| w == key).unwrap() + key.len();
    let mut bytes = bytes.to_vec();
    bytes[at..at + 8].copy_from_slice(&revision.to_le_bytes());
    seal(bytes)
}

#[test]
fn a_source_revision_above_the_package_revision_is_refused() {
    let bytes = written();
    // The writer never gives a source a later revision than its package.
    // Expect `Source` at `lib`, though every record is the owner's.
    let changed = with_source_revision(&bytes, "lib", 2);
    assert_eq!(source(&parse_bytes(&changed), "lib").revision, 2);
    let at = source_at(&bytes, "lib");
    assert_eq!(
        pair(&owner(TWICE, FACADE), &changed, 1),
        Err(PairError::Source { index: at })
    );
}

#[test]
fn source_revisions_up_to_the_package_revision_pair() {
    // Pairing proves the content and that the revisions are possible, not
    // the history: with package revision 3 a source at 1, 2 or 3 pairs.
    let bytes = with_package_revision(&written(), 3);
    for revision in [1, 2, 3] {
        let changed = with_source_revision(&bytes, "lib", revision);
        assert_eq!(pair(&owner(TWICE, FACADE), &changed, 3), Ok(()));
    }
    // The reader takes no source revision of 0, so none reaches pairing.
    let zero = with_source_revision(&bytes, "lib", 0);
    let limits = ArtifactLimits::default();
    assert!(InterfaceArtifact::parse(&zero, limits).is_err());
}

#[test]
fn a_changed_re_export_alias_is_an_export_difference() {
    let bytes = written();
    // The owner dropped the alias: `facade.twice` names no member.
    // Expect `Export` at its place in the file (sorted, so first).
    let dropped = owner(TWICE, "pub use lib\n");
    assert_eq!(
        pair(&dropped, &bytes, 1),
        Err(PairError::Export { index: 0 })
    );
    // The file says the alias stands for another member and every source
    // and member is the owner's. Expect `Export` at that record.
    let view = parse_bytes(&bytes);
    let other = view.exports().iter().find(|e| e.path == "other.other");
    let path = b"facade.twice";
    let end =
        bytes.windows(path.len()).position(|w| w == path).unwrap() + path.len();
    let mut changed = bytes.clone();
    changed[end..end + 4].copy_from_slice(&other.unwrap().member.to_le_bytes());
    let changed = seal(changed);
    assert_eq!(
        pair(&owner(TWICE, FACADE), &changed, 1),
        Err(PairError::Export { index: 0 })
    );
}

#[test]
fn a_refusal_of_writing_again_is_a_write_error() {
    let bytes = written();
    let tight = ArtifactLimits {
        sources: 0,
        ..ArtifactLimits::default()
    };
    let error = owner(TWICE, FACADE)
        .pair_interface(
            &parse_bytes(&bytes),
            "pkg",
            1,
            tight,
            interface_limits(),
        )
        .unwrap_err();
    assert_eq!(error, PairError::Write(WriteError::Limit));
    // A revision that cannot advance gives `Write(Exhausted)`.
    let last = with_package_revision(&bytes, u64::MAX);
    assert_eq!(pair(&owner(TWICE, FACADE), &last, u64::MAX), Ok(()));
    let edited = owner(&TWICE.replace("x + x", "x * x"), FACADE);
    assert_eq!(
        pair(&edited, &last, u64::MAX),
        Err(PairError::Write(WriteError::Exhausted))
    );
}
