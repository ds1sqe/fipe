//! Bounded, in-memory source module preparation without initialization or I/O.

mod context;
pub(crate) use context::SourceContext;
pub use context::{Binding, BindingError, Prepared};

pub mod codec;
pub mod csv;
pub mod ds;
pub mod json;
pub mod path;
pub mod text;
pub mod yaml;

use crate::{
    ast::Module,
    check,
    decl::Declarations,
    lex::lex,
    parse::{self, parse},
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

/// The shipped path-and-JSON profile: `std`, `std.path`, `std.codec` and
/// `std.codec.json`. This is not a bundle of every portable module.
///
/// Prepare the `std` root with [`prepare`]. The independent [`path::SOURCES`]
/// and [`json::SOURCES`] profiles remain available; do not concatenate them,
/// because each supplies its own `std` facade. Preparation performs no I/O or
/// initialization, and correspondence derives from the same parsed sources,
/// without a separately supplied `.fipei` interface.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.path\npub use self.codec",
        dependencies: &["std.path", "std.codec"],
    },
    path::PATH,
    json::CODEC,
    json::JSON,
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
        errors: Vec<parse::Error>,
    },
    Check {
        name: String,
        errors: Vec<check::Error>,
    },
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
/// This checks source against the supplied declarations; it does not initialize
/// modules, invoke providers, grant authority or admit a different Host profile.
/// No separately supplied interface is accepted, so interface correspondence
/// derives from the same parsed bytes. `.fipei` transport is a separate contract.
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
#[allow(
    clippy::too_many_lines,
    reason = "one ordered preparation pipeline whose steps share refusal state"
)]
pub fn prepare_bound(
    sources: &[Source<'_>],
    roots: &[&str],
    declarations: &Declarations,
    limits: Limits,
    bindings: &[Binding<'_>],
) -> Result<Prepared, Error> {
    let mut names = BTreeMap::new();
    for (index, source) in sources.iter().enumerate() {
        if !valid_name(source.name) {
            return Err(Error::InvalidName(source.name.into()));
        }
        if names.insert(source.name, index).is_some() {
            return Err(Error::Duplicate(source.name.into()));
        }
    }

    let mut rows = BTreeSet::new();
    for &row in bindings {
        if !valid_name(row.owner)
            || !valid_name(row.target)
            || !valid_name(row.local)
            || row.local.contains('.')
        {
            return Err(row.error(BindingError::InvalidName));
        }
        if !rows.insert((row.owner, row.local)) {
            return Err(row.error(BindingError::Duplicate));
        }
        if !names.contains_key(row.owner) {
            return Err(row.error(BindingError::MissingOwner));
        }
        if !names.contains_key(row.target) {
            return Err(row.error(BindingError::MissingTarget));
        }
    }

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
            let mut row_bytes = 0_usize;
            for &row in bindings.iter().filter(|row| row.owner == source.name) {
                if declarations.get_module(row.local).is_some()
                    || declarations.prelude.value(row.local).is_some()
                    || declarations
                        .commands
                        .as_ref()
                        .is_some_and(|ns| ns.value(row.local).is_some())
                    || (names.contains_key(row.local)
                        && row.local != row.target)
                {
                    return Err(row.error(BindingError::Collision));
                }
                row_bytes = row_bytes
                    .checked_add(row.bytes().ok_or(Error::SourceByteLimit)?)
                    .ok_or(Error::SourceByteLimit)?;
            }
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

    let retained = bindings
        .iter()
        .filter(|row| {
            selected
                .iter()
                .any(|&index| sources[index].name == row.owner)
        })
        .map(|row| context::OwnedBinding {
            owner: row.owner.into(),
            local: row.local.into(),
            target: row.target.into(),
        })
        .collect();
    let mut prepared = Prepared(alloc::rc::Rc::new(context::Data {
        modules: Vec::with_capacity(selected.len()),
        sources: Vec::with_capacity(selected.len()),
        bindings: retained,
        declarations: declarations.clone(),
    }));
    for &index in &selected {
        let source = &sources[index];
        let module =
            parse(lex(source.text)).map_err(|errors| Error::Syntax {
                name: source.name.into(),
                errors,
            })?;
        let data =
            alloc::rc::Rc::get_mut(&mut prepared.0).expect("not yet shared");
        data.modules.push((source.name.into(), module));
        data.sources.push(context::OwnedSource {
            name: source.name.into(),
            text: source.text.into(),
            dependencies: source
                .dependencies
                .iter()
                .map(|name| String::from(*name))
                .collect(),
        });
        let module = &prepared.modules().last().expect("selected source").1;
        let mut actual = BTreeSet::new();
        if bindings.is_empty() {
            for (root, _) in resolve::imported_modules(module) {
                if let Some(key) = resolve::module_key(Some(source.name), &root)
                {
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
        } else {
            for (origin, _) in resolve::source_imports(
                module,
                declarations,
                prepared.context(),
                Some(source.name),
                None,
            ) {
                if let resolve::Origin::File(key) = origin {
                    if !names.contains_key(key.as_str()) {
                        return Err(Error::Missing(key));
                    }
                    actual.insert(key);
                }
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
    }

    for (name, _) in prepared.modules() {
        let (home, import) = match name.rsplit_once('.') {
            Some((parent, leaf)) => (Some(parent), format!("use self.{leaf}")),
            None => (None, format!("use {name}")),
        };
        let wrapper = parse(lex(&import)).map_err(|errors| Error::Syntax {
            name: name.clone(),
            errors,
        })?;
        let checked = if bindings.is_empty() {
            check::check_at(
                &wrapper,
                declarations,
                prepared.modules(),
                check::Options::default(),
                home,
            )
        } else {
            check::check_prepared_at(
                &wrapper,
                &prepared,
                check::Options::default(),
                home,
            )
        };
        checked.map_err(|errors| Error::Check {
            name: name.clone(),
            errors,
        })?;
    }
    Ok(prepared)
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
mod bound_bytes_tests {
    use super::{source_bytes, Error};
    #[test]
    fn text_and_row_growth_refuse_overflow_before_allocation() {
        assert_eq!(source_bytes(usize::MAX, 1, 0), Err(Error::SourceByteLimit));
        assert_eq!(source_bytes(0, usize::MAX, 1), Err(Error::SourceByteLimit));
        assert_eq!(source_bytes(usize::MAX - 2, 1, 1), Ok(usize::MAX));
    }
}
