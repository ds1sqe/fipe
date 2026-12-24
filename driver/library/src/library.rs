//! The shipped standard sources, the default `std` profile, and bounded, in-memory
//! source module preparation without initialization or I/O.

mod catalogue;
mod context;
use crate::resolve::sources;
pub use crate::resolve::sources::{Binding, Prepared};
pub use context::BindingError;

pub mod codec;
pub mod csv;
pub mod ds;
pub mod env;
pub mod io;
pub mod json;
pub mod path;
pub mod text;
pub mod time;
pub mod yaml;

use fipe_base::{
    artifact::{ArtifactError, ArtifactLimits, InterfaceArtifact, PairError},
    meter::declarations::Limits as InterfaceLimits,
};

use crate::{
    ast::{syntax, Module},
    check,
    decl::Declarations,
    lex::lex,
    parse::parse,
    resolve,
    token::{Kind, Span},
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::String,
    vec,
    vec::Vec,
};

/// One immutable source and its exact direct source-module dependencies.
/// Host imports are supplied separately through [`Declarations`].
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    pub name: &'a str,
    pub text: &'a str,
    pub dependencies: &'a [&'a str],
}

/// The nine-module path-and-JSON profile includes `std`, `std.path`,
/// `std.codec`, `std.codec.json` and its five implementation sources.
///
/// Prepare the `std` root with [`prepare`]. The independent [`path::SOURCES`]
/// and [`json::SOURCES`] profiles remain available; do not concatenate them,
/// because each supplies its own `std` facade. Preparation performs no I/O or
/// initialization. [`prepare`] and [`prepare_bound`] take no `.fipei` file;
/// [`prepare_paired`] loads one with the sources and returns a [`Prepared`]
/// only when the file belongs to them.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.path\npub use self.codec",
        dependencies: &["std.path", "std.codec"],
    },
    path::PATH,
    json::CODEC,
    json::JSON,
    json::TYPES,
    json::SCAN,
    json::PARSER,
    json::ENCODER,
    json::NUMBERS,
];

/// Inclusive bounds on the unique selected closure, charged before parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub modules: usize,
    pub source_bytes: usize,
}

/// A preparation refusal. Located parser/checker errors retain their source name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidName(String),
    Duplicate(String),
    Missing(String),
    Cycle(String),
    Binding {
        owner: String,
        local: String,
        target: String,
        reason: BindingError,
    },
    Collision(String),
    ModuleLimit,
    SourceByteLimit,
    /// Sorted declared and actual direct source imports differ. Repeated
    /// descriptor dependencies are rejected rather than silently deduplicated.
    Dependencies {
        name: String,
        declared: Vec<String>,
        actual: Vec<String>,
    },
    Syntax {
        name: String,
        errors: Vec<syntax::Error>,
    },
    Check {
        name: String,
        errors: Vec<check::Error>,
    },
    /// The bytes of a `.fipei` file given to [`prepare_paired`] are not an
    /// interface artifact within its limits.
    Artifact(ArtifactError),
    /// The `.fipei` file given to [`prepare_paired`] does not belong to the
    /// prepared sources.
    Pair(PairError),
}

/// Select, parse and check roots and their complete source dependency closure.
///
/// Module identities follow the declaration namespace's lowercase dotted-name
/// rules. `prelude`, `commands` and the owning-file marker `self` are reserved. Each source dependency must have
/// an explicit import; aliases and `self.child` use the existing resolver rules.
/// Unselected bodies are neither parsed nor checked. Descriptor identities are
/// validated globally to prevent ambiguous selection. Returned modules retain
/// canonical file identities and can be passed to [`check::check_at`].
///
/// Check source against the supplied declarations without initializing
/// modules, invoking providers, granting authority or admitting a run
/// against different offers.
/// This function takes no `.fipei` file; [`prepare_paired`] takes one.
///
/// # Errors
/// Returns a typed refusal for invalid/duplicate identities, missing or cyclic
/// dependencies, limits, source/Host collisions, dependency mismatches, syntax
/// errors or ordinary checking diagnostics. Inputs remain unchanged on failure.
/// # Panics
/// Only if an internal checker invariant is broken.
pub fn prepare(
    sources: &[Source<'_>],
    roots: &[&str],
    declarations: &Declarations,
    limits: Limits,
) -> Result<Vec<(String, Module)>, Error> {
    let prepared = prepare_bound(sources, roots, declarations, limits, &[])?;
    Ok(alloc::rc::Rc::try_unwrap(prepared.0)
        .expect("preparation retains no cache")
        .modules)
}

/// Prepare original source bodies with explicit owner-local import fallbacks.
///
/// Selected row text bytes count toward `limits.source_bytes`, before retention.
/// Rows alone select no source and cause no initialization. Validation follows
/// descriptor order, row order, closure traversal, dependency checks, then checking.
///
/// # Errors
/// The same refusals as [`prepare`], plus malformed, duplicate, missing or
/// colliding explicit bindings. Invalid routing never falls back to another file.
///
/// # Panics
/// Only if an internal checker invariant is broken.
pub fn prepare_bound(
    sources: &[Source<'_>],
    roots: &[&str],
    declarations: &Declarations,
    limits: Limits,
    bindings: &[Binding<'_>],
) -> Result<Prepared, Error> {
    let prepared =
        parse_library(sources, roots, declarations, limits, bindings)?;
    check_facades(&prepared)?;
    Ok(prepared)
}

/// Prepare a library that is compiled into this program as
/// [`prepare_bound`] does, but do not check the types of its sources.
///
/// The check of a script covers every source the script reaches, also
/// through another source, so a wrong one there is a diagnostic of the
/// script and gives no code. In a session a line that reaches a wrong
/// source gives no code either, but no diagnostic. A wrong source that
/// nothing reaches goes unseen. The caller therefore has a test that gives
/// the same sources and declarations to [`prepare_bound`]; a library that
/// is not known when the program is built needs [`prepare_bound`] itself.
///
/// # Errors
/// As [`prepare_bound`], without [`Error::Check`].
///
/// ```
/// use fipe_library::library::{self, Limits, SOURCES};
/// use fipe_semantic::decl::Declarations;
/// let limits = Limits { modules: SOURCES.len(), source_bytes: usize::MAX };
/// let prepared = library::prepare_compiled(
///     SOURCES, &["std"], &Declarations::new(), limits, &[],
/// )
/// .unwrap();
/// assert_eq!(prepared.sources().count(), SOURCES.len());
/// ```
#[doc(hidden)]
pub fn prepare_compiled(
    sources: &'static [Source<'static>],
    roots: &[&str],
    declarations: &Declarations,
    limits: Limits,
    bindings: &'static [Binding<'static>],
) -> Result<Prepared, Error> {
    parse_library(sources, roots, declarations, limits, bindings)
}

fn parse_library(
    sources: &[Source<'_>],
    roots: &[&str],
    declarations: &Declarations,
    limits: Limits,
    bindings: &[Binding<'_>],
) -> Result<Prepared, Error> {
    let names = source_names(sources)?;
    validate_bindings(bindings, &names)?;
    let selected =
        select_sources(sources, roots, declarations, limits, bindings, &names)?;
    parse_sources(sources, &selected, bindings, declarations, &names)
}

/// A `.fipei` file and what it must be the interface of.
///
/// Give it to [`prepare_paired`]. `package` and `revision` are the package
/// name and revision the caller expects the file to carry; `limits` bounds
/// reading the bytes and writing the interface again, and `interface`
/// bounds the work of checking the declarations when it is written again.
/// The example of [`prepare_paired`] shows a whole load.
///
/// ```
/// use fipe_base::{artifact::ArtifactLimits, meter::declarations::Limits};
/// use fipe_library::library::{self, path, Error, Limits as Bounds, Pair};
/// use fipe_semantic::decl::Declarations;
///
/// let declarations = Declarations::new();
/// let bounds = Bounds { modules: 2, source_bytes: 16_384 };
/// let (limits, interface) = (ArtifactLimits::default(), Limits::default());
/// let bytes = library::prepare_bound(
///     path::SOURCES, &["std"], &declarations, bounds, &[],
/// )
/// .unwrap()
/// .write_interface("paths", &["std.path.parse"], None, limits, interface)
/// .unwrap();
/// // A ceiling of one byte less than the file reads none of it.
/// let tight = ArtifactLimits { bytes: bytes.len() - 1, ..limits };
/// let pair = Pair {
///     artifact: &bytes,
///     package: "paths",
///     revision: 1,
///     limits: tight,
///     interface,
/// };
/// let error = library::prepare_paired(
///     path::SOURCES, &["std"], &declarations, bounds, &[], pair,
/// )
/// .unwrap_err();
/// assert!(matches!(error, Error::Artifact(_)));
/// assert_eq!(error.entry().unwrap().id, "ART011");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Pair<'a> {
    pub artifact: &'a [u8],
    pub package: &'a str,
    pub revision: u64,
    pub limits: ArtifactLimits,
    pub interface: InterfaceLimits,
}

/// Prepare as [`prepare_bound`] does, then check that `pair.artifact` is the
/// `.fipei` file of the result, and return the [`Prepared`] only when it is.
///
/// The bytes are read after preparation succeeds, within `pair.limits`; the
/// pairing follows [`Prepared::pair_interface`], within `pair.interface`.
/// No caller holds a `Prepared` of a library whose file was refused.
///
/// `roots` must select exactly the closure the file was written for. A
/// selection with a module more than the file records is refused as
/// `PairError::Source` (the file has no source for it); a selection with a
/// module fewer is refused as `PairError::Source` or, when an export of the
/// missing module comes first, as `PairError::Export`. A source that is
/// given and not selected is ignored.
///
/// A limit met while the interface is written again (`pair.limits` or
/// `pair.interface`) comes back as `Error::Pair(PairError::Write(cause))`
/// with the entry of that cause (`ART017` for the size of the output,
/// `ADM032` for the work of checking declarations), not as a difference.
///
/// The file records no host declarations, so a pair does not prove which
/// declarations it was written under. It proves the package name and
/// revision, the exact text of every selected source, and that the
/// recorded members and exports are what these sources and the given
/// `declarations` and `bindings` write.
///
/// # Errors
/// The refusals of [`prepare_bound`] first, with the file unread. Then
/// [`Error::Artifact`] for bytes that are not an interface artifact and
/// [`Error::Pair`] for a file of another package or revision, or one that
/// differs from the sources. Each passes on the catalogue entry of its cause.
///
/// # Panics
/// Only if an internal checker invariant is broken.
///
/// ```
/// use fipe_base::{
///     artifact::{ArtifactLimits, PairError},
///     meter::declarations::Limits as InterfaceLimits,
/// };
/// use fipe_check::check;
/// use fipe_lex::lex::lex;
/// use fipe_library::library::{self, path, Limits, Pair};
/// use fipe_parse::parse::parse;
/// use fipe_semantic::decl::Declarations;
///
/// let declarations = Declarations::new();
/// let limits = Limits { modules: 2, source_bytes: 16_384 };
/// let prepared = library::prepare_bound(
///     path::SOURCES, &["std"], &declarations, limits, &[],
/// )
/// .unwrap();
/// let (artifact_limits, interface) =
///     (ArtifactLimits::default(), InterfaceLimits::default());
/// let bytes = prepared
///     .write_interface(
///         "paths",
///         &["std.path.parse"],
///         None,
///         artifact_limits,
///         interface,
///     )
///     .unwrap();
/// let pair = Pair {
///     artifact: &bytes,
///     package: "paths",
///     revision: 1,
///     limits: artifact_limits,
///     interface,
/// };
/// let paired = library::prepare_paired(
///     path::SOURCES, &["std"], &declarations, limits, &[], pair,
/// )
/// .unwrap();
/// // The returned `Prepared` checks a script.
/// let module = parse(lex("use std\nstd.path.parse")).unwrap();
/// check::check_prepared_at(&module, &paired, check::Options::default(), None)
///     .unwrap();
///
/// // Another revision is refused and no `Prepared` comes back.
/// let other = Pair { revision: 2, ..pair };
/// let error = library::prepare_paired(
///     path::SOURCES, &["std"], &declarations, limits, &[], other,
/// )
/// .unwrap_err();
/// assert_eq!(error, library::Error::Pair(PairError::Revision));
/// assert_eq!(error.entry().unwrap().id, "ART019");
/// ```
pub fn prepare_paired(
    sources: &[Source<'_>],
    roots: &[&str],
    declarations: &Declarations,
    limits: Limits,
    bindings: &[Binding<'_>],
    pair: Pair<'_>,
) -> Result<Prepared, Error> {
    let prepared =
        prepare_bound(sources, roots, declarations, limits, bindings)?;
    let artifact = InterfaceArtifact::parse(pair.artifact, pair.limits)
        .map_err(Error::Artifact)?;
    prepared
        .pair_interface(
            &artifact,
            pair.package,
            pair.revision,
            pair.limits,
            pair.interface,
        )
        .map_err(Error::Pair)?;
    Ok(prepared)
}

fn source_names<'a>(
    sources: &[Source<'a>],
) -> Result<BTreeMap<&'a str, usize>, Error> {
    let mut names = BTreeMap::new();
    for (index, source) in sources.iter().enumerate() {
        if !valid_name(source.name) {
            return Err(Error::InvalidName(source.name.into()));
        }
        if names.insert(source.name, index).is_some() {
            return Err(Error::Duplicate(source.name.into()));
        }
    }
    Ok(names)
}

fn validate_bindings(
    bindings: &[Binding<'_>],
    names: &BTreeMap<&str, usize>,
) -> Result<(), Error> {
    let mut rows = BTreeSet::new();
    for &row in bindings {
        if !valid_name(row.owner)
            || !valid_name(row.target)
            || !valid_name(row.local)
            || row.local.contains('.')
        {
            return Err(context::error(row, BindingError::InvalidName));
        }
        if !rows.insert((row.owner, row.local)) {
            return Err(context::error(row, BindingError::Duplicate));
        }
        if !names.contains_key(row.owner) {
            return Err(context::error(row, BindingError::MissingOwner));
        }
        if !names.contains_key(row.target) {
            return Err(context::error(row, BindingError::MissingTarget));
        }
    }
    Ok(())
}

fn select_sources(
    sources: &[Source<'_>],
    roots: &[&str],
    declarations: &Declarations,
    limits: Limits,
    bindings: &[Binding<'_>],
    names: &BTreeMap<&str, usize>,
) -> Result<Vec<usize>, Error> {
    let mut states = vec![0_u8; sources.len()];
    let mut selected = Vec::new();
    let mut count = 0_usize;
    let mut bytes = 0_usize;
    for root in roots {
        let index = *names
            .get(root)
            .ok_or_else(|| Error::Missing((*root).into()))?;
        let mut pending = vec![(index, false)];
        while let Some((index, leaving)) = pending.pop() {
            let source = &sources[index];
            if leaving {
                states[index] = 2;
                selected.push(index);
                continue;
            }
            match states[index] {
                1 => return Err(Error::Cycle(source.name.into())),
                2 => continue,
                _ => {}
            }
            if declarations.get_module(source.name).is_some() {
                return Err(Error::Collision(source.name.into()));
            }
            let row_bytes = owner_rows(source, bindings, declarations, names)?;
            count = count
                .checked_add(1)
                .filter(|n| *n <= limits.modules)
                .ok_or(Error::ModuleLimit)?;
            bytes = source_bytes(bytes, source.text.len(), row_bytes)?;
            if bytes > limits.source_bytes {
                return Err(Error::SourceByteLimit);
            }
            states[index] = 1;
            pending.push((index, true));
            for dependency in source.dependencies.iter().rev() {
                let next = *names
                    .get(dependency)
                    .ok_or_else(|| Error::Missing((*dependency).into()))?;
                pending.push((next, false));
            }
        }
    }
    Ok(selected)
}

/// Refuse a selected owner's colliding rows and return the rows' byte count.
fn owner_rows(
    source: &Source<'_>,
    bindings: &[Binding<'_>],
    declarations: &Declarations,
    names: &BTreeMap<&str, usize>,
) -> Result<usize, Error> {
    let mut row_bytes = 0_usize;
    for &row in bindings.iter().filter(|row| row.owner == source.name) {
        if declarations.get_module(row.local).is_some()
            || declarations.prelude.value(row.local).is_some()
            || declarations
                .commands
                .as_ref()
                .is_some_and(|ns| ns.value(row.local).is_some())
            || (names.contains_key(row.local) && row.local != row.target)
        {
            return Err(context::error(row, BindingError::Collision));
        }
        row_bytes = row_bytes
            .checked_add(context::bytes(row).ok_or(Error::SourceByteLimit)?)
            .ok_or(Error::SourceByteLimit)?;
    }
    Ok(row_bytes)
}

fn parse_sources(
    sources: &[Source<'_>],
    selected: &[usize],
    bindings: &[Binding<'_>],
    declarations: &Declarations,
    names: &BTreeMap<&str, usize>,
) -> Result<Prepared, Error> {
    let retained = bindings
        .iter()
        .filter(|row| {
            selected
                .iter()
                .any(|&index| sources[index].name == row.owner)
        })
        .map(|row| sources::OwnedBinding {
            owner: row.owner.into(),
            local: row.local.into(),
            target: row.target.into(),
        })
        .collect();
    let mut prepared = Prepared(alloc::rc::Rc::new(sources::Data {
        modules: Vec::with_capacity(selected.len()),
        sources: Vec::with_capacity(selected.len()),
        bindings: retained,
        declarations: declarations.clone(),
    }));
    for &index in selected {
        let source = &sources[index];
        let module =
            parse(lex(source.text)).map_err(|errors| Error::Syntax {
                name: source.name.into(),
                errors,
            })?;
        let data =
            alloc::rc::Rc::get_mut(&mut prepared.0).expect("not yet shared");
        data.modules.push((source.name.into(), module));
        data.sources.push(sources::OwnedSource {
            name: source.name.into(),
            text: source.text.into(),
            dependencies: source
                .dependencies
                .iter()
                .map(|name| String::from(*name))
                .collect(),
        });
        check_dependencies(source, &prepared, declarations, names)?;
    }
    Ok(prepared)
}

fn check_dependencies(
    source: &Source<'_>,
    prepared: &Prepared,
    declarations: &Declarations,
    names: &BTreeMap<&str, usize>,
) -> Result<(), Error> {
    let module = &prepared.modules().last().expect("selected source").1;
    let mut actual = BTreeSet::new();
    for (root, _) in resolve::imported_modules_sources(
        module,
        declarations,
        prepared.context(),
        Some(source.name),
        None,
    ) {
        if let Some(key) = resolve::module_key(Some(source.name), &root) {
            if !root.starts_with("self.")
                && declarations.get_module(&key).is_some()
            {
                continue;
            }
            if !names.contains_key(key.as_str()) {
                return Err(Error::Missing(key));
            }
            actual.insert(key);
        }
    }
    let mut declared: Vec<String> = source
        .dependencies
        .iter()
        .map(|name| String::from(*name))
        .collect();
    declared.sort();
    let actual: Vec<_> = actual.into_iter().collect();
    if declared != actual {
        return Err(Error::Dependencies {
            name: source.name.into(),
            declared,
            actual,
        });
    }
    Ok(())
}

fn facade_import(name: &str) -> (Option<&str>, String) {
    match name.rsplit_once('.') {
        Some((parent, leaf)) => (Some(parent), format!("use self.{leaf}")),
        None => (None, format!("use {name}")),
    }
}

fn check_facades(prepared: &Prepared) -> Result<(), Error> {
    for (name, _) in prepared.modules() {
        let (home, import) = facade_import(name);
        // Like the checker's Origin::This, these spans are in the import.
        let wrapper = parse(lex(&import)).map_err(|errors| Error::Check {
            name: name.clone(),
            errors: errors.into_iter().map(check::Error::Syntax).collect(),
        })?;
        // A raw facade can lead to a bound owner; keep its immutable input.
        let checked = check::check_prepared_at(
            &wrapper,
            prepared,
            check::Options::default(),
            home,
        );
        checked.map_err(|errors| Error::Check {
            name: name.clone(),
            errors,
        })?;
    }
    Ok(())
}

fn valid_name(name: &str) -> bool {
    let named = lex(name);
    named.errors.is_empty()
        && matches!(named.tokens.as_slice(), [token, end]
            if matches!(end.kind, Kind::Eof)
                && token.span == (Span { start: 0, end: name.len() })
                && matches!(&token.kind, Kind::Name(parts)
                    if parts.iter().all(|part| part.starts_with(char::is_lowercase))))
        && !matches!(
            name.split('.').next(),
            Some("prelude" | "commands" | "self")
        )
}

fn source_bytes(
    total: usize,
    text: usize,
    rows: usize,
) -> Result<usize, Error> {
    total
        .checked_add(text)
        .and_then(|n| n.checked_add(rows))
        .ok_or(Error::SourceByteLimit)
}

#[cfg(test)]
mod bound_bytes_tests;
#[cfg(test)]
mod capture_resources_tests;
#[cfg(test)]
mod check_standalone_tests;
#[cfg(test)]
mod infer_files_prepared_cache_tests;
#[cfg(test)]
mod paired_tests;
#[cfg(test)]
mod resolve_nonowner_gates_tests;
#[cfg(test)]
mod resolve_sources_tests;
