//! Lexical import roots shared by dependency discovery and initialization.
use super::{
    accepted::{self, Accepted},
    sources, ImportMode, Origin, Resolved, Resolver, Target,
};
use crate::{
    ast::{
        Entry, ExprKind, ImportName, Item, ItemKind, Module, Name, PatternKind,
        TypeKind,
    },
    decl::Declarations,
    token::Span,
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::String,
    vec::Vec,
};
use core::cell::RefCell;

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

#[doc(hidden)]
#[must_use]
pub fn imported_modules_sources<'a>(
    module: &'a Module,
    declarations: &'a Declarations,
    sources: sources::SourceContext<'a>,
    home: Option<&'a str>,
    frame: Option<&'a accepted::Accepted>,
) -> Vec<(String, Span)> {
    if !sources.owns_row(home) {
        return imported_modules_in(module, frame);
    }
    let mut resolver = Resolver::new(module, declarations, sources.files);
    resolver.sources = sources;
    resolver.own = home;
    resolver.frame_in = frame;
    resolver.mode = ImportMode::Scan;
    resolver.scopes.push(Vec::new());
    let mut found = Vec::new();
    for entry in &module.entries {
        match entry {
            Entry::Item(item) => {
                let ItemKind::Use { names } = &item.kind else {
                    continue;
                };
                for name in names {
                    resolver.scan_import(name, item.public, &mut found);
                }
            }
            Entry::Line(id) => {
                if let ExprKind::Bind { pattern, .. } =
                    module.expressions[id.0].kind
                {
                    let mut roots = BTreeMap::new();
                    shadow(module, pattern, &mut roots);
                    for name in roots.into_keys() {
                        resolver.scopes[0].push((
                            name,
                            Target::Local {
                                site: module.expressions[id.0].span,
                            },
                        ));
                    }
                }
            }
        }
    }
    imported_modules_bound(module, frame, &found)
}

impl Resolver<'_> {
    fn scan_import(
        &mut self,
        name: &ImportName,
        public: bool,
        found: &mut Vec<Option<String>>,
    ) {
        let (root, _) = import_root(name);
        let selected = self.select_import(&root);
        let missing = matches!(
            &selected.origin,
            Some(Origin::File(key)) if self.file(key).is_none()
        );
        // A row may change only an import that selects it.
        // Every other edge uses the original raw scanner below.
        found.push(if selected.bound {
            match &selected.origin {
                Some(Origin::File(target)) => Some(target.clone()),
                _ => None,
            }
        } else {
            None
        });
        self.import(name, public);
        if missing {
            // Discovery retains the root until its raw file reply;
            // no exports or checked targets are inferred here.
            self.scopes[0].push((
                String::from(name.local()),
                Target::Module(selected.origin.expect("missing file root")),
            ));
        }
    }
}

/// Type names of modules that the resolver keeps no targets for: the
/// Prelude, the commands, a host module, and a used file before its own
/// check or on a later line of a session. The `use` lines of a module are
/// read once, for all the names it writes.
#[derive(Default)]
pub struct DeclaredNames(RefCell<BTreeMap<Origin, DeclaredModule>>);

struct DeclaredModule {
    /// The names of its own types.
    own: BTreeSet<String>,
    /// Its types with parameters, in source order.
    parameters: Vec<(Span, Vec<String>)>,
    /// The names that its `use` lines bring.
    locals: BTreeSet<String>,
    /// What each written name that a `use` line brings stands for, once one
    /// is asked for.
    imported: Option<BTreeMap<Vec<String>, Option<Target>>>,
}

impl DeclaredModule {
    fn new(module: &Module) -> Self {
        let mut declared = Self {
            own: BTreeSet::new(),
            parameters: Vec::new(),
            locals: BTreeSet::new(),
            imported: None,
        };
        for entry in &module.entries {
            let Entry::Item(item) = entry else { continue };
            match &item.kind {
                ItemKind::Type {
                    name, parameters, ..
                } => {
                    declared.own.insert(super::last(name));
                    if !parameters.is_empty() {
                        let names =
                            parameters.iter().map(|p| super::last(&p.name));
                        declared.parameters.push((item.span, names.collect()));
                    }
                }
                ItemKind::Use { names } => {
                    declared
                        .locals
                        .extend(names.iter().map(|n| String::from(n.local())));
                }
                _ => (),
            }
        }
        declared
    }

    /// Whether `name` is a parameter of the type it is written in.
    fn is_parameter(&self, name: &Name) -> bool {
        let after = self
            .parameters
            .partition_point(|(span, _)| span.start <= name.span.start);
        name.segments.len() == 1
            && after.checked_sub(1).is_some_and(|index| {
                let (span, parameters) = &self.parameters[index];
                name.span.end <= span.end
                    && parameters.contains(&name.segments[0])
            })
    }

    fn is_imported(&self, name: &Name) -> bool {
        name.segments.len() > 1 || self.locals.contains(&name.segments[0])
    }
}

impl DeclaredNames {
    /// What `name`, a type written in `module`, known as `home`, stands
    /// for. A parameter of its type, or a name that nothing declares, is a
    /// variable; `None` is a name that its module or import does not have.
    pub fn target(
        &self,
        module: &Module,
        home: &Origin,
        name: &Name,
        declarations: &Declarations,
        sources: sources::SourceContext<'_>,
    ) -> Option<Target> {
        let mut modules = self.0.borrow_mut();
        if !modules.contains_key(home) {
            modules.insert(home.clone(), DeclaredModule::new(module));
        }
        let declared = modules.get_mut(home)?;
        let first = name.segments[0].as_str();
        let of = |origin| {
            Some(Target::Type {
                origin,
                name: String::from(first),
            })
        };
        if declared.is_parameter(name) {
            return Some(Target::Variable(String::from(first)));
        }
        if name.segments.len() == 1 && declared.own.contains(first) {
            return of(home.clone());
        }
        if declared.is_imported(name) {
            if declared.imported.is_none() {
                declared.imported = Some(imported_types(
                    module,
                    home,
                    declared,
                    declarations,
                    sources,
                ));
            }
            return declared
                .imported
                .as_ref()
                .and_then(|found| found.get(name.segments.as_slice()))
                .cloned()
                .flatten();
        }
        if declarations.get_module(first).is_some() {
            return Some(Target::Module(Origin::Host(String::from(first))));
        }
        if declarations.prelude.ty(first).is_some() {
            return of(Origin::Prelude);
        }
        if declarations
            .commands
            .as_ref()
            .is_some_and(|commands| commands.ty(first).is_some())
        {
            return of(Origin::Commands);
        }
        Some(Target::Variable(String::from(first)))
    }
}

/// Each type name of `module` that a `use` line brings, with its target.
fn imported_types(
    module: &Module,
    home: &Origin,
    declared: &DeclaredModule,
    declarations: &Declarations,
    sources: sources::SourceContext<'_>,
) -> BTreeMap<Vec<String>, Option<Target>> {
    let mut resolver = Resolver::new(module, declarations, sources.files);
    resolver.sources = sources;
    resolver.namespace_roots =
        matches!(home, Origin::Prelude | Origin::Commands | Origin::Host(_));
    if let Origin::File(key) = home {
        resolver.own = Some(key);
    }
    resolver.collect();
    for entry in &module.entries {
        if let Entry::Item(Item {
            kind: ItemKind::Use { names },
            public,
            ..
        }) = entry
        {
            for name in names {
                resolver.import(name, *public);
            }
        }
    }
    let mut found = BTreeMap::new();
    for ty in &module.types {
        let TypeKind::Named { name, .. } = &ty.kind else {
            continue;
        };
        if !declared.is_imported(name)
            || found.contains_key(name.segments.as_slice())
        {
            continue;
        }
        // A whole host module is an API marker before any import of it.
        let full = declared_path(module, name).join(".");
        let target = if declarations.get_module(&full).is_some() {
            Some(Target::Module(Origin::Host(full)))
        } else {
            resolver.type_name_target(name)
        };
        found.insert(name.segments.clone(), target);
    }
    found
}

/// A name with the imports of its module written out.
pub fn declared_path(module: &Module, name: &Name) -> Vec<String> {
    let mut path = name.segments.clone();
    let imports: Vec<_> = module
        .entries
        .iter()
        .filter_map(|entry| {
            if let Entry::Item(Item {
                kind: ItemKind::Use { names },
                ..
            }) = entry
            {
                Some(names)
            } else {
                None
            }
        })
        .flatten()
        .collect();
    let mut limit = imports.len();
    while let Some((index, imported)) = imports
        .iter()
        .enumerate()
        .take(limit)
        .rev()
        .find(|(_, imported)| imported.local() == path[0])
    {
        let mut expanded = imported.segments.clone();
        expanded.extend_from_slice(&path[1..]);
        path = expanded;
        limit = index;
    }
    path
}
