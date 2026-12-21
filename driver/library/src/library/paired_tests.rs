use crate::{
    decl::Declarations,
    library::{self, path, Error, Limits, Pair, Prepared, Source},
};
use alloc::{format, string::String, vec::Vec};
use fipe_base::{
    artifact::{ArtifactError, ArtifactLimits, PairError},
    error::art,
    meter::declarations::Limits as InterfaceLimits,
};

const LIMITS: Limits = Limits {
    modules: 2,
    source_bytes: 16_384,
};
const EXPORTS: [&str; 2] = ["std.path.parse", "std.path.join"];

fn prepare(sources: &[Source<'_>]) -> Result<Prepared, Error> {
    library::prepare_bound(sources, &["std"], &Declarations::new(), LIMITS, &[])
}

fn written() -> Vec<u8> {
    prepare(path::SOURCES)
        .unwrap()
        .write_interface(
            "paths",
            &EXPORTS,
            None,
            ArtifactLimits::default(),
            InterfaceLimits::default(),
        )
        .unwrap()
}

fn pair<'a>(artifact: &'a [u8], package: &'a str, revision: u64) -> Pair<'a> {
    Pair {
        artifact,
        package,
        revision,
        limits: ArtifactLimits::default(),
        interface: InterfaceLimits::default(),
    }
}

fn paired(sources: &[Source<'_>], pair: Pair<'_>) -> Result<Prepared, Error> {
    library::prepare_paired(
        sources,
        &["std"],
        &Declarations::new(),
        LIMITS,
        &[],
        pair,
    )
}

fn shape(prepared: &Prepared) -> String {
    format!("{:?}", prepared.0)
}

#[test]
fn a_fresh_pair_gives_the_prepared_of_prepare_bound() {
    let bytes = written();
    let paired = paired(path::SOURCES, pair(&bytes, "paths", 1)).unwrap();
    let bound = prepare(path::SOURCES).unwrap();
    assert_eq!(shape(&paired), shape(&bound));
    assert!(paired.sources().eq(bound.sources()));
}

#[test]
fn one_changed_character_gives_a_pair_error_at_the_source() {
    let bytes = written();
    let mut changed = path::SOURCES.to_vec();
    let text = format!("{}\n", path::PATH.text);
    changed[1] = Source {
        text: &text,
        ..path::PATH
    };
    let error = paired(&changed, pair(&bytes, "paths", 1)).unwrap_err();
    assert!(matches!(error, Error::Pair(PairError::Source { .. })));
    assert_eq!(error.entry(), Some(&art::PAIR_SOURCE));
}

#[test]
fn another_package_gives_a_pair_error() {
    let bytes = written();
    let error = paired(path::SOURCES, pair(&bytes, "other", 1)).unwrap_err();
    assert_eq!(error, Error::Pair(PairError::Package));
    assert_eq!(error.entry(), Some(&art::PAIR_PACKAGE));
}

#[test]
fn another_revision_gives_a_pair_error() {
    let bytes = written();
    let error = paired(path::SOURCES, pair(&bytes, "paths", 2)).unwrap_err();
    assert_eq!(error, Error::Pair(PairError::Revision));
    assert_eq!(error.entry(), Some(&art::PAIR_REVISION));
}

#[test]
fn damaged_bytes_give_an_artifact_error() {
    let mut bytes = written();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    let error = paired(path::SOURCES, pair(&bytes, "paths", 1)).unwrap_err();
    assert_eq!(error, Error::Artifact(ArtifactError::Integrity));
    assert_eq!(error.entry(), Some(&art::TAIL_MISMATCH));
    let error = paired(path::SOURCES, pair(b"", "paths", 1)).unwrap_err();
    assert!(matches!(
        error,
        Error::Artifact(ArtifactError::Length { .. })
    ));
    assert_eq!(error.entry(), Some(&art::LENGTH));
}

#[test]
fn each_error_prints_the_catalogue_line_of_its_cause() {
    let bytes = written();
    let error = paired(path::SOURCES, pair(&bytes, "other", 1)).unwrap_err();
    assert_eq!(
        error.diagnostic(&[], &[]),
        "error[ART018] artifact.pair-package: \
         interface belongs to another package"
    );
    let error = paired(path::SOURCES, pair(b"", "paths", 1)).unwrap_err();
    assert_eq!(
        error.diagnostic(&[], &[]),
        "error[ART005] artifact.length: interface artifact length at byte 0"
    );
}

#[test]
fn an_error_of_preparation_comes_back_with_the_artifact_unread() {
    let bytes = written();
    // The bytes would be refused if read; the missing source is reported.
    let none = [Source {
        name: "std",
        text: "pub use self.path",
        dependencies: &["std.path"],
    }];
    let error = paired(&none, pair(&bytes[..4], "paths", 1)).unwrap_err();
    assert_eq!(error, Error::Missing("std.path".into()));
    assert_eq!(error, prepare(&none).unwrap_err());
}
