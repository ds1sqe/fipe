//! An import can bind both a type and a constructor. Follow the resolved
//! uses back through public imports before deciding which spellings to edit.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

use fipe_ast::ast;
use fipe_base::{error::cli, token::Span};
use fipe_semantic::resolve::{Alias, Origin, Reference, Resolved, Target};

use super::{
    rename::{self, Symbol},
    Analysis, Changes, FileEdits, OpenScripts,
};
use crate::analysis::with_origin;

/// A record has one site. Separate declarations have different sites,
/// even when two modules export them under the same alias.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Site {
    file: Rc<Path>,
    span: Span,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    Type,
    Constructor,
}

/// A host name has no file to edit, but its users still need the import.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Name {
    Source(Site),
    External(Rc<Target>),
}

/// The source spelling available in one module in one namespace.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Binding {
    module: Rc<Path>,
    name: Name,
    role: Role,
}

struct Import {
    segment: Site,
    from: Binding,
}

struct Module<'a> {
    file: Rc<Path>,
    declaration_file: bool,
    text: &'a str,
    syntax: &'a ast::Module,
    resolved: Cow<'a, Resolved>,
    type_aliases: BTreeMap<String, Alias>,
}

impl Module<'_> {
    fn site(&self, span: Span) -> Site {
        Site {
            file: self.file.clone(),
            span,
        }
    }
}

/// Module keys are local to one analysis. Resolve them to file paths
/// before combining uses from different roots.
struct Graph<'a> {
    modules: BTreeMap<Origin, Module<'a>>,
}

impl<'a> Graph<'a> {
    fn new(root: &'a Analysis, path: &Path, open: &OpenScripts<'_>) -> Self {
        let mut modules = BTreeMap::new();
        modules.insert(
            Origin::This,
            Module {
                file: path.into(),
                declaration_file: false,
                text: &root.text,
                syntax: &root.module,
                resolved: Cow::Borrowed(&root.resolved),
                type_aliases: BTreeMap::new(),
            },
        );
        for (index, file) in root.files.iter().enumerate() {
            let origin = Origin::File(file.stem.clone());
            let resolved = root.file_resolved(&open.server.host, index);
            let type_aliases = rename::type_aliases(&origin, &resolved);
            modules.insert(
                origin,
                Module {
                    file: file.path.as_path().into(),
                    declaration_file: open.declaration_file(&file.path),
                    text: &file.text,
                    syntax: &file.module,
                    resolved: Cow::Owned(resolved),
                    type_aliases,
                },
            );
        }
        Self { modules }
    }

    fn owner<'m>(
        &'m self,
        module: &'m Module<'a>,
        origin: &Origin,
    ) -> Option<&'m Module<'a>> {
        if *origin == Origin::This {
            Some(module)
        } else {
            self.modules.get(origin)
        }
    }

    fn name(
        &self,
        module: &Module<'a>,
        target: &Target,
        alias: Option<&Alias>,
    ) -> Option<Site> {
        if let Some(alias) = alias {
            return Some(self.owner(module, &alias.origin)?.site(alias.site));
        }
        let owner = self.owner(module, crate::origin(target)?)?;
        let span = owner.resolved.site(&with_origin(target, Origin::This))?;
        Some(owner.site(span))
    }
}

/// An import of both a script name and a host name needs the ordinary
/// candidate to find its clients. The clients determine the actual role.
pub(super) fn script_role<'a>(
    root: &'a Analysis,
    reference: &Reference,
) -> Option<&'a Reference> {
    let span = reference.span;
    if !root.resolved.imports.iter().any(|import| {
        import.name_span == Some(span) && import.targets.len() > 1
    }) {
        return None;
    }
    let mut roles = root.resolved.references.iter().filter(|r| r.span == span);
    if !roles.clone().any(external) {
        return None;
    }
    roles.find(|r| !external(r))
}

const fn external(reference: &Reference) -> bool {
    reference.alias.is_none()
        && matches!(
            crate::origin(&reference.target),
            Some(Origin::Host(_) | Origin::Commands | Origin::Prelude)
        )
}

pub(super) struct Names {
    selected: Site,
    cursor: Option<Site>,
    sites: BTreeMap<Site, BTreeSet<Site>>,
    texts: BTreeMap<Rc<Path>, String>,
    imports: BTreeMap<Binding, Import>,
    uses: BTreeSet<Binding>,
}

impl Names {
    pub(super) fn new(
        root: &Analysis,
        symbol: &Symbol,
        reference: Option<&Reference>,
        open: &OpenScripts<'_>,
    ) -> Option<Self> {
        let (target, alias) = match symbol {
            Symbol::Target(target) => (target, None),
            Symbol::Alias(alias) => (&reference?.target, Some(alias)),
        };
        if !matches!(target, Target::Type { .. } | Target::Constructor { .. }) {
            return None;
        }
        let graph = Graph::new(root, root.path.as_deref()?, open);
        let here = graph.modules.get(&Origin::This)?;
        let selected = graph.name(here, target, alias)?;
        let cursor = reference
            .filter(|r| {
                root.resolved
                    .imports
                    .iter()
                    .any(|import| import.name_span == Some(r.span))
            })
            .map(|r| here.site(r.span));
        let mut sites = BTreeMap::new();
        sites.insert(selected.clone(), BTreeSet::from([selected.clone()]));
        // Either role can be selected on a single import segment.
        if let Some(cursor) = &cursor {
            for other in &root.resolved.references {
                if other.span != cursor.span {
                    continue;
                }
                if let Some(name) =
                    graph.name(here, &other.target, other.alias.as_ref())
                {
                    sites.insert(name.clone(), BTreeSet::from([name]));
                }
            }
        }
        let mut names = Self {
            selected,
            cursor,
            sites,
            texts: BTreeMap::new(),
            imports: BTreeMap::new(),
            uses: BTreeSet::new(),
        };
        names.collect(&graph);
        Some(names)
    }

    pub(super) fn importer(&mut self, root: &Analysis, open: &OpenScripts<'_>) {
        let Some(path) = root.path.as_deref() else {
            return;
        };
        if root
            .files
            .iter()
            .any(|file| self.sites.keys().any(|name| *name.file == file.path))
        {
            self.collect(&Graph::new(root, path, open));
        }
    }

    fn collect(&mut self, graph: &Graph<'_>) {
        for module in graph.modules.values() {
            let mut affected =
                self.sites.keys().any(|name| name.file == module.file);
            let mut imports = BTreeMap::new();
            let mut aliases = BTreeSet::new();
            for import in &module.resolved.imports {
                if let Some(span) = import.name_span {
                    imports.insert(span, import);
                }
                aliases.extend(import.alias_span);
            }
            let qualifiers = rename::qualifiers(module.text, &module.resolved);
            let members: BTreeMap<_, _> =
                rename::member_types(module.syntax, &module.resolved)
                    .map(|(span, spelling, ty)| {
                        let alias = qualifiers
                            .get(&span.start)
                            .and_then(|origin| graph.modules.get(*origin))
                            .and_then(|owner| owner.type_aliases.get(spelling))
                            .cloned();
                        (
                            span,
                            Reference {
                                span,
                                target: ty.clone(),
                                alias,
                            },
                        )
                    })
                    .collect();
            let recorded = module
                .resolved
                .references
                .iter()
                .filter(|reference| !members.contains_key(&reference.span));
            for reference in recorded.chain(members.values()) {
                let span = reference.span;
                if aliases.contains(&span) {
                    continue;
                }
                let Some(mut binding) = binding(graph, module, reference)
                else {
                    continue;
                };
                if let Name::Source(name) = &binding.name {
                    if let Some(places) = self.sites.get_mut(name) {
                        places.insert(module.site(span));
                        affected = true;
                    }
                }
                if let Some(import) = imports.get(&span) {
                    if import.targets.contains(&reference.target) {
                        self.import(module, graph, import, span, binding);
                    }
                    continue;
                }
                // A qualified use needs the exporting module's
                // binding, independently of any local import.
                if let Some(origin) = qualifiers.get(&span.start) {
                    let Some(owner) = graph.owner(module, origin) else {
                        continue;
                    };
                    binding.module = owner.file.clone();
                }
                self.uses.insert(binding);
            }
            if affected && !module.declaration_file {
                self.texts
                    .entry(module.file.clone())
                    .or_insert_with(|| module.text.to_owned());
            }
        }
    }

    fn import(
        &mut self,
        module: &Module<'_>,
        graph: &Graph<'_>,
        import: &fipe_semantic::resolve::Import,
        span: Span,
        mut local: Binding,
    ) {
        let Some(owner) = graph.owner(module, &import.module) else {
            return;
        };
        let from = Binding {
            module: owner.file.clone(),
            ..local.clone()
        };
        if let Some(alias) = import.alias_span {
            local.name = Name::Source(module.site(alias));
        }
        self.imports.insert(
            local,
            Import {
                segment: module.site(span),
                from,
            },
        );
    }

    /// Only actual uses start this walk. An import records both targets
    /// even when its only consumer needs just one of them.
    fn required(&self) -> BTreeMap<Site, BTreeSet<Name>> {
        let mut required = BTreeMap::<_, BTreeSet<_>>::new();
        let mut pending: Vec<_> = self.uses.iter().collect();
        let mut seen = BTreeSet::new();
        while let Some(binding) = pending.pop() {
            if !seen.insert(binding) {
                continue;
            }
            if let Some(import) = self.imports.get(binding) {
                required
                    .entry(import.segment.clone())
                    .or_default()
                    .insert(import.from.name.clone());
                pending.push(&import.from);
            }
        }
        required
    }

    pub(super) fn edits(
        mut self,
        open: &OpenScripts<'_>,
    ) -> Result<Changes, (i64, String)> {
        let required = self.required();
        let role = self
            .cursor
            .as_ref()
            .and_then(|cursor| required.get(cursor))
            .filter(|names| names.len() == 1)
            .and_then(BTreeSet::first);
        let selected = match role {
            Some(Name::External(_)) => {
                return Err((
                    -32803,
                    super::labelled(
                        &cli::LSP_RENAME_EXTERNAL,
                        rename::HOST_NAME,
                    ),
                ));
            }
            Some(Name::Source(site)) if self.sites.contains_key(site) => site,
            _ => &self.selected,
        };
        let mut places = self.sites.remove(selected).unwrap_or_default();
        let selected = Name::Source(selected.clone());
        let mut changes = Changes::default();
        let mut unchanged = Vec::new();
        for (segment, names) in &required {
            if !places.contains(segment) {
                continue;
            }
            if names.contains(&selected) {
                changes.shared_import |= names.len() > 1;
            } else {
                unchanged.push(segment.clone());
            }
        }
        // An unused import in a selected file need not change if the
        // module it imports still exports the other role at this name.
        for import in self.imports.values() {
            if places.contains(&import.segment)
                && !required.contains_key(&import.segment)
                && import.from.name != selected
                && open.declaration_file(&import.segment.file)
                && self
                    .imports
                    .get(&import.from)
                    .is_none_or(|parent| !places.contains(&parent.segment))
            {
                unchanged.push(import.segment.clone());
            }
        }
        self.keep_spelling(&selected, unchanged, &mut places);
        let mut files = BTreeMap::<_, BTreeSet<_>>::new();
        for site in places {
            if open.declaration_file(&site.file) {
                changes.needs_declaration_file = true;
                continue;
            }
            files
                .entry(site.file)
                .or_default()
                .insert((site.span.start, site.span.end));
        }
        for (file, text) in self.texts {
            if let Some(spans) = files.remove(&file) {
                let address = open.address(Some(&file));
                changes.files.insert(
                    Some(file.to_path_buf()),
                    FileEdits {
                        address,
                        text,
                        spans,
                    },
                );
            }
        }
        Ok(changes)
    }

    fn keep_spelling(
        &self,
        selected: &Name,
        mut unchanged: Vec<Site>,
        places: &mut BTreeSet<Site>,
    ) {
        let mut clients = BTreeMap::<_, Vec<_>>::new();
        for import in self.imports.values() {
            if import.from.name != *selected {
                continue;
            }
            if let Some(parent) = self.imports.get(&import.from) {
                clients
                    .entry(&parent.segment)
                    .or_default()
                    .push(&import.segment);
            }
        }
        while let Some(site) = unchanged.pop() {
            if places.remove(&site) {
                if let Some(more) = clients.get(&site) {
                    unchanged.extend(more.iter().copied().cloned());
                }
            }
        }
    }
}

fn binding(
    graph: &Graph<'_>,
    module: &Module<'_>,
    reference: &Reference,
) -> Option<Binding> {
    let role = match reference.target {
        Target::Type { .. } => Role::Type,
        Target::Constructor { .. } => Role::Constructor,
        Target::Local { .. }
        | Target::Value { .. }
        | Target::Module(_)
        | Target::Variable(_)
        | Target::SelfType
        | Target::Members { .. }
        | Target::TypeMember { .. }
        | Target::Word => return None,
    };
    let name = if external(reference) {
        Name::External(Rc::new(reference.target.clone()))
    } else {
        Name::Source(graph.name(
            module,
            &reference.target,
            reference.alias.as_ref(),
        )?)
    };
    Some(Binding {
        module: module.file.clone(),
        name,
        role,
    })
}
