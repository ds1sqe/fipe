//! `Prepared::pair_interface`: an interface file pairs with the owner it
//! was written from, and with no other.
use super::*;
use fipe::artifact::PairError;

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
fn forge(bytes: &[u8], old: &str, new: &str) -> Vec<u8> {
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
fn a_forged_declaration_text_with_the_tail_recomputed_is_refused() {
    let bytes = written();
    // The digest and the length of the text stay, so only the text of
    // `lib` differs. Expect `Source` at `lib`; a pairing that compared
    // digests alone would pass.
    let forged = forge(&bytes, "## Doubles.", "## Doubled.");
    assert!(
        InterfaceArtifact::parse(&forged, ArtifactLimits::default()).is_ok()
    );
    let at = source_at(&bytes, "lib");
    assert_eq!(
        pair(&owner(TWICE, FACADE), &forged, 1),
        Err(PairError::Source { index: at })
    );
}

#[test]
fn a_forged_member_name_is_a_member_difference() {
    let bytes = written();
    // Every source is the owner's; the name of the one member of `lib`
    // differs. Expect `Member` at the first member whose name holds it.
    let forged = forge(&bytes, "lib.twice", "lib.twico");
    let at = parse_bytes(&bytes)
        .members()
        .iter()
        .position(|m| m.name == "lib.twice")
        .unwrap();
    assert_eq!(
        pair(&owner(TWICE, FACADE), &forged, 1),
        Err(PairError::Member { index: at })
    );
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
    let mut forged = bytes.clone();
    forged[end..end + 4].copy_from_slice(&other.unwrap().member.to_le_bytes());
    let forged = seal(forged);
    assert_eq!(
        pair(&owner(TWICE, FACADE), &forged, 1),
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
