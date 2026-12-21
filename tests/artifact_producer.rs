//! `Prepared::write_interface`: the interface of a package's sources,
//! its revisions, its refusals and its ceilings.
use fipe::{
    artifact::{
        ArtifactLimits, Export, InterfaceArtifact, Member, MemberKind, Source,
        SourceOrigin, WriteError,
    },
    decl::Declarations,
    lex::lex,
    library::{
        self, path::SOURCES as PATH_SOURCES, Limits as LibraryLimits,
        Source as LibrarySource,
    },
    parse::parse,
    resolve::sources::{Data, OwnedSource, Prepared},
};
use fipe_base::codec::sha256;
use std::{mem::size_of_val, rc::Rc};

/// Lowers one ceiling of a reader's limits by one.
type Less = fn(&mut ArtifactLimits);

fn interface_limits() -> fipe::admit::Limits {
    fipe::admit::Limits::default()
}

fn write(
    prepared: &Prepared,
    exports: &[&str],
    previous: Option<&InterfaceArtifact<'_>>,
) -> Result<Vec<u8>, WriteError> {
    prepared.write_interface(
        "pkg",
        exports,
        previous,
        ArtifactLimits::default(),
        interface_limits(),
    )
}

fn parse_bytes(bytes: &[u8]) -> InterfaceArtifact<'_> {
    InterfaceArtifact::parse(bytes, ArtifactLimits::default()).unwrap()
}

fn digest(text: &str) -> [u8; 32] {
    let mut digest = sha256::Sha256::new();
    digest.update(text.as_bytes());
    digest.finish()
}

/// Library sources prepared with the checker, over `declarations`.
fn library(
    declarations: &Declarations,
    files: &[(&str, &str, &[&str])],
) -> Prepared {
    let sources: Vec<_> = files
        .iter()
        .map(|&(name, text, dependencies)| LibrarySource {
            name,
            text,
            dependencies,
        })
        .collect();
    let roots: Vec<_> = files.iter().map(|file| file.0).collect();
    library::prepare_bound(
        &sources,
        &roots,
        declarations,
        LibraryLimits {
            modules: 16,
            source_bytes: 65_536,
        },
        &[],
    )
    .unwrap()
}

/// Host declarations only, with no library source.
fn provider(modules: &[(&str, &str)]) -> Prepared {
    let mut declarations = Declarations::new();
    for (name, text) in modules {
        declarations.module(name, text).unwrap();
    }
    Prepared(Rc::new(Data {
        modules: Vec::new(),
        sources: Vec::new(),
        bindings: Vec::new(),
        declarations,
    }))
}

fn member<'a, 'v>(
    view: &'v InterfaceArtifact<'a>,
    name: &str,
) -> &'v Member<'a> {
    view.members().iter().find(|m| m.name == name).unwrap()
}

fn source<'a, 'v>(
    view: &'v InterfaceArtifact<'a>,
    name: &str,
) -> &'v Source<'a> {
    view.sources().iter().find(|s| s.name == name).unwrap()
}

/// What the grammar says, written again from the layout comment of the
/// reader: the bytes a view describes, without the producer's code.
fn encode(view: &InterfaceArtifact<'_>) -> Vec<u8> {
    fn text(out: &mut Vec<u8>, text: &[u8]) {
        out.extend(u32::try_from(text.len()).unwrap().to_le_bytes());
        out.extend(text);
    }
    fn frame(out: &mut Vec<u8>, record: &[u8]) {
        text(out, record);
    }
    let mut out = Vec::new();
    text(&mut out, view.package().as_bytes());
    out.extend(view.revision().to_le_bytes());
    out.extend(u32::try_from(view.sources().len()).unwrap().to_le_bytes());
    for source in view.sources() {
        let mut record = vec![source.origin as u8];
        text(&mut record, source.name.as_bytes());
        record.extend(source.revision.to_le_bytes());
        record.extend(source.digest);
        text(&mut record, source.declarations.as_bytes());
        frame(&mut out, &record);
    }
    out.extend(u32::try_from(view.members().len()).unwrap().to_le_bytes());
    for member in view.members() {
        let mut record = member.source.to_le_bytes().to_vec();
        record.push(member.kind as u8);
        text(&mut record, member.name.as_bytes());
        for range in [
            &member.original,
            &member.declaration,
            &member.signature,
            &member.docs,
        ] {
            record.extend(range.start.to_le_bytes());
            record.extend(range.end.to_le_bytes());
        }
        record.extend(
            u32::try_from(member.dependencies.len())
                .unwrap()
                .to_le_bytes(),
        );
        for dependency in &member.dependencies {
            record.extend(dependency.to_le_bytes());
        }
        frame(&mut out, &record);
    }
    out.extend(u32::try_from(view.exports().len()).unwrap().to_le_bytes());
    for export in view.exports() {
        let mut record = Vec::new();
        text(&mut record, export.path.as_bytes());
        record.extend(export.member.to_le_bytes());
        frame(&mut out, &record);
    }
    let total = 32 + out.len() + 32;
    let mut bytes = b"FIPEI\0\r\n".to_vec();
    bytes.extend([1, 0, 0, 0, 0, 0, 0, 0]);
    bytes.extend(u64::try_from(total).unwrap().to_le_bytes());
    bytes.extend([1, 0, 0, 0, 0, 0, 0, 0]);
    bytes.extend(out);
    let mut tail = sha256::Sha256::new();
    tail.update(&bytes);
    bytes.extend(tail.finish());
    bytes
}

/// Sets the package revision of `bytes` (package `pkg`) and seals them.
fn with_package_revision(bytes: &[u8], revision: u64) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    bytes[39..47].copy_from_slice(&revision.to_le_bytes());
    let end = bytes.len() - 32;
    let mut tail = sha256::Sha256::new();
    tail.update(&bytes[..end]);
    bytes[end..].copy_from_slice(&tail.finish());
    bytes
}

const PATH_EXPORTS: [&str; 11] = [
    "std.path.Path",
    "std.path.Error",
    "std.path.parse",
    "std.path.text",
    "std.path.components",
    "std.path.name",
    "std.path.join",
    "std.path.normalize",
    "std.path.parent",
    "std.path.stem",
    "std.path.extension",
];

fn path_library() -> Prepared {
    library::prepare_bound(
        PATH_SOURCES,
        &["std"],
        &Declarations::new(),
        LibraryLimits {
            modules: 2,
            source_bytes: 16_384,
        },
        &[],
    )
    .unwrap()
}

// Roundtrip

#[test]
fn path_library_exports_are_equal_over_two_writes() {
    let prepared = path_library();
    let first = write(&prepared, &PATH_EXPORTS, None).unwrap();
    let second = write(&prepared, &PATH_EXPORTS, None).unwrap();
    assert_eq!(first, second);
    let mut reversed = PATH_EXPORTS;
    reversed.reverse();
    assert_eq!(write(&prepared, &reversed, None).unwrap(), first);
}

#[test]
fn path_library_interface_parses_field_by_field() {
    let prepared = path_library();
    let bytes = write(&prepared, &PATH_EXPORTS, None).unwrap();
    let view = parse_bytes(&bytes);
    assert_eq!((view.package(), view.revision()), ("pkg", 1));
    let paths: Vec<_> = view.exports().iter().map(|e| e.path).collect();
    let mut sorted = PATH_EXPORTS;
    sorted.sort_unstable();
    assert_eq!(paths, sorted);
    let originals: Vec<_> = prepared.sources().collect();
    for (name, text) in originals {
        let recorded = source(&view, name);
        assert_eq!(recorded.origin, SourceOrigin::File);
        assert_eq!(recorded.revision, 1);
        assert_eq!(recorded.digest, digest(text));
    }
    // A source kept only because the package holds it has no members.
    assert_eq!(source(&view, "std").declarations, "");
    let join = member(&view, "std.path.join");
    assert_eq!(join.kind, MemberKind::Value);
    let std_path = source(&view, "std.path");
    let slice = |range: &std::ops::Range<u32>| {
        &std_path.declarations[range.start as usize..range.end as usize]
    };
    assert_eq!(
        slice(&join.docs),
        "## Append a relative right path, refusing absolute input or \
         oversized output."
    );
    assert!(slice(&join.declaration).starts_with("pub join:"));
    assert!(!slice(&join.declaration).contains("starts_with \"/\" q"));
    assert!(slice(&join.signature).starts_with("Path ->"));
    assert!(slice(&join.signature).ends_with("Result<Path, Error>"));
    let original = &prepared
        .sources()
        .find(|(name, _)| *name == "std.path")
        .unwrap()
        .1[join.original.start as usize..join.original.end as usize];
    assert!(original.starts_with("pub join:"));
    assert!(original.contains("starts_with \"/\" q"));
    let path = member(&view, "std.path.Path");
    assert_eq!(path.kind, MemberKind::Type);
    assert!(slice(&path.declaration).starts_with("pub type Path: String"));
    // Path, Result and Error appear among what join's contract names.
    let names: Vec<_> = join
        .dependencies
        .iter()
        .map(|&at| view.members()[at as usize].name)
        .collect();
    for wanted in ["std.path.Path", "std.path.Error", "prelude.Result"] {
        assert!(names.contains(&wanted), "{wanted} in {names:?}");
    }
}

#[test]
fn independent_encoding_of_the_parsed_view_is_the_output() {
    let prepared = path_library();
    let bytes = write(&prepared, &PATH_EXPORTS, None).unwrap();
    assert_eq!(encode(&parse_bytes(&bytes)), bytes);
    let bytes = write(&prepared, &[], None).unwrap();
    assert_eq!(encode(&parse_bytes(&bytes)), bytes);
}

// Docs and aliases

const OPS_DOCS: &str =
    "## The operations.\n\n## Does nothing.\npub unit: () -> ()\n";

#[test]
fn documented_unit_with_an_alias_has_two_exports_and_one_member() {
    let prepared = provider(&[
        ("proof.ops", OPS_DOCS),
        ("proof.alias", "pub use proof.ops.unit\n"),
    ]);
    let bytes = write(&prepared, &["proof.ops.unit", "proof.alias.unit"], None)
        .unwrap();
    let view = parse_bytes(&bytes);
    assert_eq!(view.sources().len(), 1);
    assert_eq!(view.members().len(), 1);
    assert_eq!(
        view.exports(),
        [
            Export {
                path: "proof.alias.unit",
                member: 0
            },
            Export {
                path: "proof.ops.unit",
                member: 0
            },
        ]
    );
    let unit = &view.members()[0];
    assert_eq!(unit.name, "proof.ops.unit");
    let text = view.sources()[0].declarations;
    assert_eq!(text, "## Does nothing.\npub unit: () -> ()\n");
    let slice =
        |r: &std::ops::Range<u32>| &text[r.start as usize..r.end as usize];
    assert_eq!(slice(&unit.docs), "## Does nothing.");
    assert_eq!(slice(&unit.declaration), "pub unit: () -> ()");
    assert_eq!(slice(&unit.signature), "() -> ()");
}

#[test]
fn a_library_alias_and_the_original_share_one_member() {
    let prepared = library(
        &Declarations::new(),
        &[
            ("lib", "pub twice: Integer -> Integer = x => x + x", &[]),
            ("facade", "pub use lib.twice\npub use lib", &["lib"]),
        ],
    );
    let bytes = write(&prepared, &["lib.twice", "facade.twice"], None).unwrap();
    let view = parse_bytes(&bytes);
    let at: Vec<_> = view.exports().iter().map(|e| e.member).collect();
    assert_eq!(at[0], at[1]);
    assert_eq!(view.members()[at[0] as usize].name, "lib.twice");
}

#[test]
fn type_methods_constructors_and_helpers_are_recorded_by_kind() {
    let lib = "helper = 7\n\
               pub type R { pub n: Integer = helper }\n\
               pub type Color { Red, Green }\n\
               impl R {\n    pub made: R -> Integer = r => r.n\n}";
    let prepared = library(&Declarations::new(), &[("lib", lib, &[])]);
    let exports = ["lib.R", "lib.R.made", "lib.Red", "lib.Color"];
    let view_bytes = write(&prepared, &exports, None).unwrap();
    let view = parse_bytes(&view_bytes);
    assert_eq!(member(&view, "lib.R").kind, MemberKind::Type);
    assert_eq!(member(&view, "lib.R.made").kind, MemberKind::Method);
    assert_eq!(member(&view, "lib.Red").kind, MemberKind::Constructor);
    let helper = member(&view, "lib.helper");
    assert_eq!(helper.kind, MemberKind::ContractDependency);
    assert_eq!(helper.declaration, 0..0);
    assert_eq!(helper.signature, 0..0);
    assert_eq!(helper.docs, 0..0);
    assert_eq!(
        &lib[helper.original.start as usize..helper.original.end as usize],
        "helper = 7"
    );
    let at = |name: &str| {
        u32::try_from(
            view.members().iter().position(|m| m.name == name).unwrap(),
        )
        .unwrap()
    };
    assert!(member(&view, "lib.R")
        .dependencies
        .contains(&at("lib.helper")));
    assert!(view.exports().iter().all(|e| {
        view.members()[e.member as usize].kind != MemberKind::ContractDependency
    }));
    assert_eq!(encode(&view), view_bytes);
}

// Provider package

/// `sha256sum` of a text file holding exactly `pub unit: () -> ()` and a
/// line feed, computed outside this crate.
const PROOF_OPS_DIGEST: &str =
    "b203d791daf52d6d036ed14dce68eb8e97f481c97d3d4e1aeeeb1dedd7598686";

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02x}").unwrap();
        text
    })
}

#[test]
fn provider_package_without_sources_pins_an_outside_digest() {
    let prepared = provider(&[("proof.ops", "pub unit: () -> ()\n")]);
    let bytes = write(&prepared, &["proof.ops.unit"], None).unwrap();
    let view = parse_bytes(&bytes);
    let [source] = view.sources() else { panic!() };
    assert_eq!(source.origin, SourceOrigin::Host);
    assert_eq!(source.name, "proof.ops");
    assert_eq!(source.revision, 1);
    assert_eq!(hex(&source.digest), PROOF_OPS_DIGEST);
    assert_eq!(source.declarations, "pub unit: () -> ()\n");
    let [unit] = view.members() else { panic!() };
    assert_eq!(
        (unit.kind, unit.name, &unit.original, &unit.declaration),
        (MemberKind::Value, "proof.ops.unit", &(0..18), &(0..18))
    );
    assert_eq!((&unit.signature, &unit.docs), (&(10..18), &(0..0)));
    assert!(unit.dependencies.is_empty());
    assert_eq!(encode(&view), bytes);
}

// Lineage

const LIB: &str = "## The library.\n\n## Doubles.\n\
                   pub twice: Integer -> Integer = x => x + x\n";
const OTHER: &str = "pub other: Integer -> Integer = x => x\n";

fn two_files(lib: &str) -> Prepared {
    library(
        &Declarations::new(),
        &[("lib", lib, &[]), ("other", OTHER, &[])],
    )
}

const BOTH: [&str; 2] = ["lib.twice", "other.other"];

fn revisions(view: &InterfaceArtifact<'_>) -> Vec<(String, u64)> {
    view.sources()
        .iter()
        .map(|source| (source.name.to_string(), source.revision))
        .collect()
}

#[test]
fn with_no_previous_every_revision_is_one() {
    let bytes = write(&two_files(LIB), &BOTH, None).unwrap();
    let view = parse_bytes(&bytes);
    assert_eq!(view.revision(), 1);
    assert!(view.sources().iter().all(|source| source.revision == 1));
}

#[test]
fn an_unchanged_rewrite_gives_the_previous_bytes() {
    let first = write(&two_files(LIB), &BOTH, None).unwrap();
    let again =
        write(&two_files(LIB), &BOTH, Some(&parse_bytes(&first))).unwrap();
    assert_eq!(again, first);
    let advanced = write(
        &two_files(&LIB.replace("x + x", "x * x")),
        &BOTH,
        Some(&parse_bytes(&first)),
    )
    .unwrap();
    let third = write(
        &two_files(&LIB.replace("x + x", "x * x")),
        &BOTH,
        Some(&parse_bytes(&advanced)),
    )
    .unwrap();
    assert_eq!(third, advanced);
}

#[test]
fn a_one_character_edit_of_equal_length_advances_that_source_only() {
    let first = write(&two_files(LIB), &BOTH, None).unwrap();
    let edited = LIB.replace("x + x", "x * x");
    assert_eq!(edited.len(), LIB.len());
    let next =
        write(&two_files(&edited), &BOTH, Some(&parse_bytes(&first))).unwrap();
    let view = parse_bytes(&next);
    assert_eq!(view.revision(), 2);
    let all = revisions(&view);
    assert!(all.contains(&("lib".to_string(), 2)), "{all:?}");
    assert!(all.contains(&("other".to_string(), 1)), "{all:?}");
    assert_ne!(
        source(&view, "lib").digest,
        source(&parse_bytes(&first), "lib").digest
    );
    // The declaration text is the same: only the digest told them apart.
    assert_eq!(
        source(&view, "lib").declarations,
        source(&parse_bytes(&first), "lib").declarations
    );
}

#[test]
fn a_documentation_only_edit_advances() {
    let first = write(&two_files(LIB), &BOTH, None).unwrap();
    let edited = LIB.replace("## Doubles.", "## Doubles it.");
    let next =
        write(&two_files(&edited), &BOTH, Some(&parse_bytes(&first))).unwrap();
    let view = parse_bytes(&next);
    assert_eq!(view.revision(), 2);
    assert!(revisions(&view).contains(&("lib".to_string(), 2)));
    assert!(source(&view, "lib").declarations.contains("## Doubles it."));
}

#[test]
fn a_new_source_takes_the_new_package_revision() {
    let first = write(&two_files(LIB), &BOTH, None).unwrap();
    let grown = library(
        &Declarations::new(),
        &[
            ("lib", LIB, &[]),
            ("other", OTHER, &[]),
            ("third", "pub third: Integer -> Integer = x => x\n", &[]),
        ],
    );
    let next = write(
        &grown,
        &["lib.twice", "other.other", "third.third"],
        Some(&parse_bytes(&first)),
    )
    .unwrap();
    let view = parse_bytes(&next);
    assert_eq!(view.revision(), 2);
    let all = revisions(&view);
    assert!(all.contains(&("third".to_string(), 2)), "{all:?}");
    assert!(all.contains(&("lib".to_string(), 1)), "{all:?}");
    assert!(all.contains(&("other".to_string(), 1)), "{all:?}");
}

#[test]
fn a_previous_of_another_package_gives_lineage() {
    let first = write(&two_files(LIB), &BOTH, None).unwrap();
    let error = two_files(LIB)
        .write_interface(
            "pkg2",
            &BOTH,
            Some(&parse_bytes(&first)),
            ArtifactLimits::default(),
            interface_limits(),
        )
        .unwrap_err();
    assert_eq!(error, WriteError::Lineage);
}

#[test]
fn a_previous_at_the_largest_revision_exhausts_only_on_a_change() {
    let first = write(&two_files(LIB), &BOTH, None).unwrap();
    let last = with_package_revision(&first, u64::MAX);
    let view = parse_bytes(&last);
    assert_eq!(view.revision(), u64::MAX);
    assert_eq!(write(&two_files(LIB), &BOTH, Some(&view)).unwrap(), last);
    let error = write(
        &two_files(&LIB.replace("x + x", "x * x")),
        &BOTH,
        Some(&view),
    )
    .unwrap_err();
    assert_eq!(error, WriteError::Exhausted);
}

// Refusals

#[test]
fn unknown_duplicate_private_and_helper_paths_refuse_by_index() {
    let lib = "helper = 7\npub type R { pub n: Integer = helper }\nprivate_value = 2\n";
    let prepared = library(&Declarations::new(), &[("lib", lib, &[])]);
    let refuse =
        |exports: &[&str]| write(&prepared, exports, None).unwrap_err();
    assert_eq!(
        refuse(&["lib.R", "lib.missing"]),
        WriteError::Export { index: 1 }
    );
    assert_eq!(refuse(&["lib.R", "lib.R"]), WriteError::Export { index: 1 });
    assert_eq!(
        refuse(&["lib.private_value"]),
        WriteError::Export { index: 0 }
    );
    assert_eq!(
        refuse(&["lib.R", "lib.helper"]),
        WriteError::Export { index: 1 }
    );
    assert_eq!(refuse(&["nothing.R"]), WriteError::Export { index: 0 });
    for malformed in [
        "",
        "lib",
        "lib.",
        ".R",
        "lib..R",
        "lib. R",
        "lib.R.a.b",
        "lib.R.made\n",
    ] {
        assert_eq!(
            refuse(&[malformed]),
            WriteError::Export { index: 0 },
            "{malformed:?}"
        );
    }
    assert_eq!(refuse(&["lib.R.nothing"]), WriteError::Export { index: 0 });
    assert!(write(&prepared, &["lib.R"], None).is_ok());
}

#[test]
fn a_namespace_changed_after_parsing_is_unretained() {
    let mut prepared = provider(&[("proof.ops", "pub unit: () -> ()\n")]);
    let data = Rc::get_mut(&mut prepared.0).unwrap();
    let host = data
        .declarations
        .modules
        .iter_mut()
        .find(|module| module.name == "proof.ops")
        .unwrap();
    host.module = parse(lex("pub other: () -> ()\n")).unwrap();
    assert_eq!(
        write(&prepared, &["proof.ops.unit"], None).unwrap_err(),
        WriteError::Unretained { export: 0 }
    );
    assert_eq!(
        write(&prepared, &["proof.ops.other"], None).unwrap_err(),
        WriteError::Unretained { export: 0 }
    );
}

#[test]
fn a_namespace_with_entries_and_no_text_is_unretained() {
    let mut prepared = provider(&[("proof.ops", "pub unit: () -> ()\n")]);
    let data = Rc::get_mut(&mut prepared.0).unwrap();
    let parsed = data
        .declarations
        .modules
        .iter()
        .find(|module| module.name == "proof.ops")
        .unwrap();
    let mut bare = fipe::decl::Namespace::default();
    bare.name = "proof.ops".into();
    bare.module = parsed.module.clone();
    bare.types.clone_from(&parsed.types);
    bare.values.clone_from(&parsed.values);
    data.declarations
        .modules
        .retain(|module| module.name != "proof.ops");
    data.declarations.modules.push(bare);
    assert_eq!(
        write(&prepared, &["proof.ops.unit"], None).unwrap_err(),
        WriteError::Unretained { export: 0 }
    );
}

#[test]
fn a_library_module_changed_after_parsing_is_unretained() {
    let mut prepared = two_files(LIB);
    let data = Rc::get_mut(&mut prepared.0).unwrap();
    let entry = data
        .modules
        .iter_mut()
        .find(|(name, _)| name == "other")
        .unwrap();
    entry.1 = parse(lex("pub changed: Integer -> Integer = x => x\n")).unwrap();
    assert_eq!(
        write(&prepared, &["lib.twice", "other.other"], None).unwrap_err(),
        WriteError::Unretained { export: 1 }
    );
    // No export reaches the source: the count of exports stands for it.
    assert_eq!(
        write(&prepared, &["lib.twice"], None).unwrap_err(),
        WriteError::Unretained { export: 1 }
    );
}

#[test]
fn a_work_limit_of_zero_modules_gives_an_interface_error() {
    let prepared = provider(&[("proof.ops", "pub unit: () -> ()\n")]);
    let tight = fipe::admit::Limits {
        modules: 0,
        ..interface_limits()
    };
    let error = prepared
        .write_interface(
            "pkg",
            &["proof.ops.unit"],
            None,
            ArtifactLimits::default(),
            tight,
        )
        .unwrap_err();
    let WriteError::Interface(inner) = &error else {
        panic!("{error:?}")
    };
    assert_eq!(error.entry(), inner.entry());
    assert_eq!(
        *inner,
        fipe::admit::Error::LimitExceeded {
            bound: fipe::admit::Bound::Modules
        }
    );
}

#[test]
fn parsing_the_retained_text_again_is_charged_to_the_interface_limits() {
    let prepared = provider(&[("proof.ops", "pub unit: () -> ()\n")]);
    let tight = fipe::admit::Limits {
        work: 10,
        ..interface_limits()
    };
    let error = prepared
        .write_interface(
            "pkg",
            &["proof.ops.unit"],
            None,
            ArtifactLimits::default(),
            tight,
        )
        .unwrap_err();
    assert_eq!(
        error,
        WriteError::Interface(fipe::admit::Error::LimitExceeded {
            bound: fipe::admit::Bound::Work
        })
    );
}

#[test]
fn package_names_and_hand_built_sources_are_refused() {
    let prepared = provider(&[("proof.ops", "pub unit: () -> ()\n")]);
    for package in ["", "a\0b"] {
        let error = prepared
            .write_interface(
                package,
                &[],
                None,
                ArtifactLimits::default(),
                interface_limits(),
            )
            .unwrap_err();
        assert_eq!(error, WriteError::Package);
    }
    // A library source whose text has no module is not retained.
    let mut hand = provider(&[]);
    Rc::get_mut(&mut hand.0).unwrap().sources.push(OwnedSource {
        name: "lone".into(),
        text: "pub x = 1\n".into(),
        dependencies: Vec::new(),
    });
    assert_eq!(
        write(&hand, &[], None).unwrap_err(),
        WriteError::Unretained { export: 0 }
    );
}

#[test]
fn a_declaration_naming_a_missing_type_gives_an_invalid_contract() {
    let prepared = provider(&[("bad.ops", "pub f: Missing -> ()\n")]);
    let error = write(&prepared, &["bad.ops.f"], None).unwrap_err();
    assert!(
        matches!(
            error,
            WriteError::Interface(fipe::admit::Error::InvalidContract { .. })
        ),
        "{error:?}"
    );
}

#[test]
fn a_namespace_whose_tables_differ_from_its_module_is_unretained() {
    let mut prepared = provider(&[("proof.ops", "pub unit: () -> ()\n")]);
    let data = Rc::get_mut(&mut prepared.0).unwrap();
    let host = data
        .declarations
        .modules
        .iter_mut()
        .find(|module| module.name == "proof.ops")
        .unwrap();
    // The text and the module still agree; only the table of values lost
    // the name the module declares.
    host.values.clear();
    assert_eq!(
        write(&prepared, &["proof.ops.unit"], None).unwrap_err(),
        WriteError::Unretained { export: 0 }
    );
}

#[test]
fn a_source_name_with_a_nul_is_unretained_before_any_output() {
    let mut hand = two_files(LIB);
    let data = Rc::get_mut(&mut hand.0).unwrap();
    data.sources[1].name = "a\0b".into();
    data.modules[1].0 = "a\0b".into();
    let error = write(&hand, &["lib.twice"], None).unwrap_err();
    assert_eq!(error, WriteError::Unretained { export: 1 });
    assert!(write(&two_files(LIB), &["lib.twice"], None).is_ok());
}

#[test]
fn a_type_wins_over_a_value_of_one_name() {
    let prepared = provider(&[(
        "proof.ops",
        "pub type Rd<Api>\npub Rd: U64 -> Rd<api>\n",
    )]);
    let bytes = write(&prepared, &["proof.ops.Rd"], None).unwrap();
    let view = parse_bytes(&bytes);
    let at = view.exports()[0].member as usize;
    assert_eq!(view.members()[at].kind, MemberKind::Type);
    assert_eq!(view.members()[at].name, "proof.ops.Rd");
}

// Values with no written type

const INFERRED_A: &str = "pub fn_a: Integer -> Integer = x => x\n";
const INFERRED_B: &str = "use a\npub inferred = a.fn_a 3\n";

fn inferred(b: &str) -> Prepared {
    library(
        &Declarations::new(),
        &[("a", INFERRED_A, &[]), ("b", b, &["a"])],
    )
}

#[test]
fn a_value_with_no_written_type_keeps_its_body_and_what_it_calls() {
    let bytes = write(&inferred(INFERRED_B), &["b.inferred"], None).unwrap();
    let view = parse_bytes(&bytes);
    let value = member(&view, "b.inferred");
    let text = source(&view, "b").declarations;
    let slice =
        |r: &std::ops::Range<u32>| &text[r.start as usize..r.end as usize];
    assert_eq!(slice(&value.declaration), "pub inferred = a.fn_a 3");
    assert_eq!(slice(&value.signature), "inferred");
    let names: Vec<_> = value
        .dependencies
        .iter()
        .map(|&at| view.members()[at as usize].name)
        .collect();
    assert!(names.contains(&"a.fn_a"), "{names:?}");
}

#[test]
fn an_edit_of_a_body_with_no_written_type_changes_its_source_and_record() {
    let before = write(&inferred(INFERRED_B), &["b.inferred"], None).unwrap();
    let edited = "use a\npub inferred = a.fn_a 4\n";
    let after = write(&inferred(edited), &["b.inferred"], None).unwrap();
    let (old, new) = (parse_bytes(&before), parse_bytes(&after));
    assert_ne!(source(&old, "b").digest, source(&new, "b").digest);
    assert_ne!(
        source(&old, "b").declarations,
        source(&new, "b").declarations
    );
    let next = write(&inferred(edited), &["b.inferred"], Some(&old)).unwrap();
    assert_eq!(source(&parse_bytes(&next), "b").revision, 2);
    assert_eq!(source(&parse_bytes(&next), "a").revision, 1);
}

#[test]
fn a_plain_value_with_no_written_type_is_recorded_with_its_body() {
    let prepared = library(
        &Declarations::new(),
        &[("lib", "## The module.\n\n## Five.\npub plain = 5\n", &[])],
    );
    let bytes = write(&prepared, &["lib.plain"], None).unwrap();
    let view = parse_bytes(&bytes);
    let value = member(&view, "lib.plain");
    let text = source(&view, "lib").declarations;
    let slice =
        |r: &std::ops::Range<u32>| &text[r.start as usize..r.end as usize];
    assert_eq!(slice(&value.declaration), "pub plain = 5");
    assert_eq!(slice(&value.signature), "plain");
    assert_eq!(slice(&value.docs), "## Five.");
}

// Ceilings

#[test]
fn each_reader_ceiling_is_met_exactly_and_refused_one_less() {
    let prepared = path_library();
    let bytes = write(&prepared, &PATH_EXPORTS, None).unwrap();
    let view = parse_bytes(&bytes);
    let name = view
        .members()
        .iter()
        .map(|m| m.name.len())
        .chain(view.sources().iter().map(|s| s.name.len()))
        .chain(view.exports().iter().map(|e| e.path.len()))
        .chain([view.package().len()])
        .max()
        .unwrap();
    let dependencies: usize =
        view.members().iter().map(|m| m.dependencies.len()).sum();
    let exact = ArtifactLimits {
        bytes: bytes.len(),
        sources: view.sources().len(),
        members: view.members().len(),
        exports: view.exports().len(),
        name,
        declaration: view
            .sources()
            .iter()
            .map(|s| s.declarations.len())
            .max()
            .unwrap(),
        declarations: view.sources().iter().map(|s| s.declarations.len()).sum(),
        dependencies,
        allocations: size_of_val(view.sources())
            + size_of_val(view.members())
            + size_of_val(view.exports())
            + dependencies * 4,
    };
    let run = |limits: ArtifactLimits| {
        prepared.write_interface(
            "pkg",
            &PATH_EXPORTS,
            None,
            limits,
            interface_limits(),
        )
    };
    assert_eq!(run(exact).unwrap(), bytes);
    assert!(InterfaceArtifact::parse(&bytes, exact).is_ok());
    let ceilings: [(&str, Less); 9] = [
        ("bytes", |l| l.bytes -= 1),
        ("sources", |l| l.sources -= 1),
        ("members", |l| l.members -= 1),
        ("exports", |l| l.exports -= 1),
        ("name", |l| l.name -= 1),
        ("declaration", |l| l.declaration -= 1),
        ("declarations", |l| l.declarations -= 1),
        ("dependencies", |l| l.dependencies -= 1),
        ("allocations", |l| l.allocations -= 1),
    ];
    for (field, less) in ceilings {
        let mut limits = exact;
        less(&mut limits);
        assert_eq!(run(limits).unwrap_err(), WriteError::Limit, "{field}");
        assert!(
            InterfaceArtifact::parse(&bytes, limits).is_err(),
            "the reader refuses one less of {field}"
        );
    }
}

#[test]
fn a_limit_of_zero_everywhere_gives_a_limit_error() {
    let none = ArtifactLimits {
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
    for prepared in [
        path_library(),
        provider(&[("proof.ops", "pub unit: () -> ()\n")]),
    ] {
        let error = prepared
            .write_interface("pkg", &[], None, none, interface_limits())
            .unwrap_err();
        assert_eq!(error, WriteError::Limit);
    }
    let limits = ArtifactLimits {
        bytes: 63,
        ..ArtifactLimits::default()
    };
    let prepared = provider(&[]);
    let error = prepared
        .write_interface("pkg", &[], None, limits, interface_limits())
        .unwrap_err();
    assert_eq!(error, WriteError::Limit);
}
