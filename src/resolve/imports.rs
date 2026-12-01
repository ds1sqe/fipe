//! Lexical import roots shared by dependency discovery and initialization.
use super::{accepted::Accepted, Origin, Resolved, Target};
use crate::{
    ast::{Entry, ExprKind, ImportName, ItemKind, Module, PatternKind},
    token::Span,
};
use alloc::{collections::BTreeMap, string::String, vec::Vec};

/// Original module roots named by imports, in source order, with their sites.
///
/// Earlier imports may introduce aliases used by later paths. This collects
/// dependencies without resolving exports, validating types or performing I/O.
#[must_use]
pub fn imported_modules(module: &Module) -> Vec<(String, Span)> {
    imported_modules_in(module, None)
}

pub fn imported_modules_in(
    module: &Module,
    frame: Option<&Accepted>,
) -> Vec<(String, Span)> {
    imported_modules_bound(module, frame, &[])
}

/// Import roots after the owner's final lexical value bindings, including private
/// aliases and nonmodule shadows. This performs no source I/O or export widening.
#[must_use]
pub fn imported_modules_after(
    module: &Module,
    prior: &Resolved,
) -> Vec<(String, Span)> {
    let mut roots = BTreeMap::new();
    for definition in &prior.definitions {
        if !definition.ty {
            let root = match &definition.target {
                Target::Module(Origin::File(root) | Origin::Host(root)) => {
                    Some(root.clone())
                }
                _ => None,
            };
            roots.insert(definition.name.clone(), root);
        }
    }
    scan(module, roots, &[])
}

pub(super) fn imported_modules_bound(
    module: &Module,
    frame: Option<&Accepted>,
    selected: &[Option<String>],
) -> Vec<(String, Span)> {
    let mut roots = BTreeMap::new();
    if let Some(frame) = frame {
        for (name, target) in &frame.values {
            let root = match target {
                Target::Module(Origin::File(root) | Origin::Host(root)) => {
                    Some(root.clone())
                }
                _ => None,
            };
            roots.insert(name.clone(), root);
        }
    }
    scan(module, roots, selected)
}

fn scan(
    module: &Module,
    mut roots: BTreeMap<String, Option<String>>,
    selected: &[Option<String>],
) -> Vec<(String, Span)> {
    let mut imports = Vec::new();
    let mut selected = selected.iter();
    for entry in &module.entries {
        match entry {
            Entry::Item(item) => {
                let ItemKind::Use { names } = &item.kind else {
                    continue;
                };
                for name in names {
                    let Some(first) = name.segments.first() else {
                        continue;
                    };
                    let (root, _) = import_root(name);
                    let root = if let Some(Some(target)) = selected.next() {
                        Some(target.clone())
                    } else if first == "self" {
                        Some(root)
                    } else {
                        roots.get(first).cloned().unwrap_or(Some(root))
                    };
                    if let Some(root) = &root {
                        imports.push((root.clone(), name.span));
                    }
                    roots.insert(String::from(name.local()), root);
                }
            }
            Entry::Line(id) => {
                if let ExprKind::Bind { pattern, .. } =
                    &module.expressions[id.0].kind
                {
                    shadow(module, *pattern, &mut roots);
                }
            }
        }
    }
    imports
}

/// The lexical module root and number of path segments it consumes.
pub(super) fn import_root(name: &ImportName) -> (String, usize) {
    let count = if name.segments.first().is_some_and(|s| s == "self") {
        2.min(name.segments.len())
    } else {
        1
    };
    (name.segments[..count].join("."), count)
}

/// The file identity selected by an import root, without filesystem I/O.
///
/// `self.child` requires an owning file and selects only `owner.child`.
/// Bare roots retain their explicit Host-provided identity; there is no fallback.
#[must_use]
pub fn module_key(home: Option<&str>, name: &str) -> Option<String> {
    if let Some(child) = name.strip_prefix("self.") {
        return home.map(|home| alloc::format!("{home}.{child}"));
    }
    (name != "self").then(|| String::from(name))
}

pub(super) fn shadow(
    module: &Module,
    id: crate::ast::PatternId,
    roots: &mut BTreeMap<String, Option<String>>,
) {
    super::bindings::walk(module, id, &mut |site| {
        let name = match site {
            super::bindings::Site::Shorthand(name) => Some(name),
            super::bindings::Site::Pattern(id) => match &module.patterns[id.0]
                .kind
            {
                PatternKind::Name(name) if !name.is_uppercase() => Some(name),
                PatternKind::Default { name, .. } => Some(name),
                _ => None,
            },
        };
        if let Some(name) = name {
            roots.insert(super::last(name), None);
        }
    });
}

pub(super) struct Selection {
    pub origin: Option<Origin>,
    pub bound: bool,
}

/// One import-only root decision; `Some(nonmodule)` blocks every fallback.
/// A row changes only the import selecting it; other edges keep the raw scan.
pub(super) fn select(
    root: &str,
    lexical: Option<Target>,
    home: Option<&str>,
    owner: Option<&str>,
    sources: crate::resolve::sources::SourceContext<'_>,
) -> Selection {
    let raw = |origin| Selection {
        origin,
        bound: false,
    };
    if root == "self" || root.starts_with("self.") {
        return raw(module_key(home, root).map(Origin::File));
    }
    match lexical {
        Some(Target::Module(origin)) => raw(Some(origin)),
        Some(_) => raw(None),
        None => sources.binding(owner, root).map_or_else(
            || raw(module_key(home, root).map(Origin::File)),
            |origin| Selection {
                origin: Some(origin),
                bound: true,
            },
        ),
    }
}
