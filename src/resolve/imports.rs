//! Lexical import roots shared by dependency discovery and initialization.
use super::{Origin, Target};
use crate::{
    ast::{Entry, ExprKind, ImportName, ItemKind, Module, PatternKind},
    frame::Frame,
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
    frame: Option<&Frame>,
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
    let mut imports = Vec::new();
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
                    let root = if first == "self" {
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
                    if let PatternKind::Name(name) =
                        &module.patterns[pattern.0].kind
                    {
                        if let Some(name) = name.segments.first() {
                            roots.insert(name.clone(), None);
                        }
                    }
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
