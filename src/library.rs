//! Bounded, in-memory source module preparation without initialization or I/O.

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
#[allow(
    clippy::too_many_lines,
    reason = "one ordered preparation pipeline whose steps share refusal state"
)]
pub fn prepare(
    sources: &[Source<'_>],
    roots: &[&str],
    declarations: &Declarations,
    limits: Limits,
) -> Result<Vec<(String, Module)>, Error> {
    let mut names = BTreeMap::new();
    for (index, source) in sources.iter().enumerate() {
        if !valid_name(source.name) {
            return Err(Error::InvalidName(source.name.into()));
        }
        if names.insert(source.name, index).is_some() {
            return Err(Error::Duplicate(source.name.into()));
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
            count = count
                .checked_add(1)
                .filter(|n| *n <= limits.modules)
                .ok_or(Error::ModuleLimit)?;
            bytes = bytes
                .checked_add(source.text.len())
                .filter(|n| *n <= limits.source_bytes)
                .ok_or(Error::SourceByteLimit)?;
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

    let mut modules: Vec<(String, Module)> = Vec::with_capacity(selected.len());
    for &index in &selected {
        let source = &sources[index];
        let module =
            parse(lex(source.text)).map_err(|errors| Error::Syntax {
                name: source.name.into(),
                errors,
            })?;
        let mut actual = BTreeSet::new();
        for (root, _) in resolve::imported_modules(&module) {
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
        modules.push((source.name.into(), module));
    }

    for (name, _) in &modules {
        let (home, import) = match name.rsplit_once('.') {
            Some((parent, leaf)) => (Some(parent), format!("use self.{leaf}")),
            None => (None, format!("use {name}")),
        };
        let wrapper = parse(lex(&import)).map_err(|errors| Error::Syntax {
            name: name.clone(),
            errors,
        })?;
        check::check_at(
            &wrapper,
            declarations,
            &modules,
            check::Options::default(),
            home,
        )
        .map_err(|errors| Error::Check {
            name: name.clone(),
            errors,
        })?;
    }
    Ok(modules)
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
