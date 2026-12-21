use crate::{
    decl::Declarations,
    library::{self, path, Binding, Error, Limits, Pair, Prepared, Source},
};
use alloc::{format, string::String, vec::Vec};
use fipe_base::{
    artifact::{ArtifactError, ArtifactLimits, PairError, WriteError},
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

// Each argument of `prepare_paired` must reach the call it is for, so each
// test below gives an input that differs from the default of its argument.

const LIB: &str = "## Doubles.\npub twice: Integer -> Integer = x => x + x\n";
const OTHER: &str = "pub seven: Integer -> Integer = x => x\n";
const FACADE: &str = "pub use lib.twice\n";
const ALL: [&str; 3] = ["facade", "lib", "other"];
const SMALL: Limits = Limits {
    modules: 8,
    source_bytes: 4096,
};

fn small(lib: &str) -> [Source<'_>; 3] {
    let source = |name, text, dependencies| Source {
        name,
        text,
        dependencies,
    };
    [
        source("facade", FACADE, &["lib"]),
        source("lib", lib, &[]),
        source("other", OTHER, &[]),
    ]
}

fn small_bytes(roots: &[&str]) -> Vec<u8> {
    library::prepare_bound(&small(LIB), roots, &Declarations::new(), SMALL, &[])
        .unwrap()
        .write_interface(
            "pkg",
            &["facade.twice"],
            None,
            ArtifactLimits::default(),
            InterfaceLimits::default(),
        )
        .unwrap()
}

fn small_paired(
    sources: &[Source<'_>],
    roots: &[&str],
    pair: Pair<'_>,
) -> Result<Prepared, Error> {
    library::prepare_paired(
        sources,
        roots,
        &Declarations::new(),
        SMALL,
        &[],
        pair,
    )
}

#[test]
fn the_limits_of_the_pair_bound_reading_the_bytes() {
    let bytes = written();
    let mut tight = pair(&bytes, "paths", 1);
    tight.limits.bytes = bytes.len();
    assert!(paired(path::SOURCES, tight).is_ok());
    tight.limits.bytes = bytes.len() - 1;
    let error = paired(path::SOURCES, tight).unwrap_err();
    assert!(matches!(
        error,
        Error::Artifact(ArtifactError::Limit { .. })
    ));
    assert_eq!(error.entry(), Some(&art::LIMIT));
}

#[test]
fn the_limits_of_the_pair_bound_writing_the_interface_again() {
    // The owner's declaration is longer than the file's, so writing it
    // again needs more bytes than the file has: a limit, not a difference.
    let bytes = small_bytes(&ALL);
    let longer =
        "pub twice: Integer -> Integer -> Integer = x => (y => x + y)\n";
    let sources = small(longer);
    let mut tight = pair(&bytes, "pkg", 1);
    let error = small_paired(&sources, &ALL, tight).unwrap_err();
    assert!(matches!(
        error,
        Error::Pair(ref e) if !matches!(e, PairError::Write(_))
    ));
    tight.limits.bytes = bytes.len();
    let error = small_paired(&sources, &ALL, tight).unwrap_err();
    assert_eq!(error, Error::Pair(PairError::Write(WriteError::Limit)));
    assert_eq!(error.entry(), Some(&art::OUTPUT_LIMIT));
}

#[test]
fn the_interface_limits_of_the_pair_bound_the_work_of_writing() {
    let bytes = small_bytes(&ALL);
    let mut tight = pair(&bytes, "pkg", 1);
    assert!(small_paired(&small(LIB), &ALL, tight).is_ok());
    tight.interface.members = 1;
    let error = small_paired(&small(LIB), &ALL, tight).unwrap_err();
    assert!(matches!(
        error,
        Error::Pair(PairError::Write(WriteError::Interface(_)))
    ));
    assert_eq!(error.entry().unwrap().id, "ADM032");
}

#[test]
fn the_roots_select_exactly_the_closure_of_the_file() {
    let part = ["facade", "lib"];
    let bytes = small_bytes(&part);
    let sources = small(LIB);
    let fresh = small_paired(&sources, &part, pair(&bytes, "pkg", 1));
    assert!(fresh.is_ok());
    // One more module selected: the file lacks its source.
    let error =
        small_paired(&sources, &ALL, pair(&bytes, "pkg", 1)).unwrap_err();
    assert!(matches!(error, Error::Pair(PairError::Source { .. })));
    // A source given and not selected is ignored.
    let rest = small_paired(&sources[..2], &part, pair(&bytes, "pkg", 1));
    assert!(rest.is_ok());
    // Another root set is refused for its own modules.
    let error =
        small_paired(&sources, &["lib"], pair(&bytes, "pkg", 1)).unwrap_err();
    assert!(matches!(error, Error::Pair(_)));
}

#[test]
fn bindings_reach_preparation_and_pairing() {
    let sources = [
        Source {
            name: "owner",
            text: "use leaf\npub get = leaf.value\n",
            dependencies: &["original"],
        },
        Source {
            name: "original",
            text: "pub value = 7\n",
            dependencies: &[],
        },
    ];
    let bindings = [Binding {
        owner: "owner",
        local: "leaf",
        target: "original",
    }];
    let bytes = library::prepare_bound(
        &sources,
        &["owner"],
        &Declarations::new(),
        SMALL,
        &bindings,
    )
    .unwrap()
    .write_interface(
        "pkg",
        &["owner.get"],
        None,
        ArtifactLimits::default(),
        InterfaceLimits::default(),
    )
    .unwrap();
    let go = |bindings: &[Binding<'_>]| {
        library::prepare_paired(
            &sources,
            &["owner"],
            &Declarations::new(),
            SMALL,
            bindings,
            pair(&bytes, "pkg", 1),
        )
    };
    assert!(go(&bindings).is_ok());
    assert_eq!(go(&[]).unwrap_err(), Error::Missing("leaf".into()));
}

#[test]
fn declarations_reach_preparation_and_pairing() {
    let sources = [Source {
        name: "lib",
        text: "use host\npub get: Integer = host.value\n",
        dependencies: &[],
    }];
    let mut declarations = Declarations::new();
    declarations.module("host", "pub value: Integer").unwrap();
    let bytes =
        library::prepare_bound(&sources, &["lib"], &declarations, SMALL, &[])
            .unwrap()
            .write_interface(
                "pkg",
                &["lib.get"],
                None,
                ArtifactLimits::default(),
                InterfaceLimits::default(),
            )
            .unwrap();
    let go = |declarations: &Declarations| {
        library::prepare_paired(
            &sources,
            &["lib"],
            declarations,
            SMALL,
            &[],
            pair(&bytes, "pkg", 1),
        )
    };
    assert!(go(&declarations).is_ok());
    assert!(go(&Declarations::new()).is_err());
}

#[test]
fn the_preparation_limits_bound_a_paired_load() {
    let bytes = small_bytes(&ALL);
    let sources = small(LIB);
    let go = |limits| {
        library::prepare_paired(
            &sources,
            &ALL,
            &Declarations::new(),
            limits,
            &[],
            pair(&bytes, "pkg", 1),
        )
    };
    assert!(go(SMALL).is_ok());
    let few = Limits {
        modules: 2,
        ..SMALL
    };
    assert_eq!(go(few).unwrap_err(), Error::ModuleLimit);
    let short = Limits {
        source_bytes: 1,
        ..SMALL
    };
    assert_eq!(go(short).unwrap_err(), Error::SourceByteLimit);
}
