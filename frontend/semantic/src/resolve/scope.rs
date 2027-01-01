//! Module frames, lexical imports, public exports and timing forms.
use super::{
    bindings::top_bindings,
    imported_modules_sources, imports, last, last_is, module_key, phase,
    sources,
    targets::{namespace_type, namespace_value},
    Alias, Binding, Definition, Error, Export, Import, ImportMode, Origin,
    Reason, Resolved, Resolver, Space, Target, Targets, Unchecked,
};
use crate::{
    ast::{
        Entry, ExprId, ExprKind, ImportName, ItemKind, Member, Module, Name,
        TypeId, TypeKind,
    },
    decl::Declarations,
    token::Span,
};
use alloc::{
    collections::BTreeMap,
    string::{String, ToString},
    vec,
    vec::Vec,
};

impl Resolver<'_> {
    pub(super) fn run(mut self) -> (Resolved, Vec<Error>) {
        self.collect();
        self.walk();
        self.timing_forms();
        let mut definitions: Vec<Definition> = self
            .frame
            .iter()
            .map(|defined| Definition {
                name: defined.name.clone(),
                ty: defined.space == Space::Type,
                target: defined.target.clone(),
                site: defined.site,
            })
            .collect();
        definitions.extend(self.top.iter().filter_map(|(name, target)| {
            let Target::Local { site } = target else {
                return None;
            };
            Some(Definition {
                name: name.clone(),
                ty: false,
                target: target.clone(),
                site: *site,
            })
        }));
        self.resolved.definitions = definitions;
        self.export_bindings();
        self.resolved
            .documentation_links
            .sort_by_key(|link| link.span.start);
        (self.resolved, self.errors)
    }

    fn timing_forms(&mut self) {
        let mut allowed = Vec::new();
        for expression in &self.module.expressions {
            if let ExprKind::Call {
                callee, arguments, ..
            } = &expression.kind
            {
                if timing(self.resolved.expr(*callee)).is_some()
                    && matches!(arguments.as_slice(), [crate::ast::Argument { kind: crate::ast::ArgumentKind::Positional(_), .. }])
                    && !self.module.expressions.iter().any(|parent| matches!(parent.kind, ExprKind::Pipe { right, .. } if self.module.expressions[right.0].span == expression.span))
                { allowed.push(*callee); }
            }
        }
        for (index, target) in self.resolved.expressions.iter().enumerate() {
            if timing(target.as_ref()).is_some()
                && !allowed.contains(&ExprId(index))
            {
                self.errors.push(Error {
                    span: self.module.expressions[index].span,
                    reason: Reason::TimingForm,
                });
            }
        }
        for (index, target) in self.resolved.patterns.iter().enumerate() {
            if timing(target.as_ref()).is_some() {
                self.errors.push(Error {
                    span: self.module.patterns[index].span,
                    reason: Reason::TimingForm,
                });
            }
        }
    }

    /// A module exports its final bindings: a name whose final
    /// file-level binding is `pub`.
    fn export_bindings(&mut self) {
        let mut finals = alloc::collections::BTreeMap::new();
        for (index, (name, public, site)) in
            top_bindings(self.module).enumerate()
        {
            finals.insert(name, (index, public, site));
        }
        let mut finals: Vec<_> = finals.into_iter().collect();
        finals.sort_unstable_by_key(|(_, (index, _, _))| *index);
        for (name, (_, public, span)) in finals {
            self.resolved.exports.retain(|export| export.name != name);
            if public {
                self.resolved.exports.push(Export {
                    target: Target::Value {
                        origin: Origin::This,
                        name: name.clone(),
                    },
                    name,
                    span,
                });
            }
        }
    }
}

impl<'a> Resolver<'a> {
    #[must_use]
    pub fn new(
        module: &'a Module,
        declarations: &'a Declarations,
        files: &'a [(String, Module)],
    ) -> Self {
        Self {
            module,
            declarations,
            files,
            sources: sources::SourceContext::raw(files),
            resolved: Resolved {
                context_owner: None,
                documentation_links: Vec::new(),
                references: Vec::new(),
                expressions: Targets(vec![None; module.expressions.len()]),
                patterns: Targets(vec![None; module.patterns.len()]),
                types: Targets(vec![None; module.types.len()]),
                exports: Vec::new(),
                imports: Vec::new(),
                definitions: Vec::new(),
            },
            frame: Vec::new(),
            frame_index: [
                alloc::collections::BTreeMap::new(),
                alloc::collections::BTreeMap::new(),
            ],
            frame_in: None,
            context: None,
            top: Vec::new(),
            own: None,
            lookup_home: None,
            mode: ImportMode::Partial,
            reached: Vec::new(),
            scopes: Vec::new(),
            self_type: None,
            structural_self: false,
            parameters: Vec::new(),
            members: alloc::collections::BTreeMap::new(),
            errors: Vec::new(),
            declaring: None,
            error_sites: alloc::collections::BTreeMap::new(),
            documented: alloc::collections::BTreeSet::new(),
            namespace_roots: false,
        }
    }

    /// Record an error once: a record type and its constructor share a
    /// name, so a duplicate type is found twice at one site.
    pub(super) fn error(&mut self, span: Span, reason: Reason) {
        let error = Error { span, reason };
        let earlier = self.error_sites.entry(span).or_default();
        if !earlier.iter().any(|index| self.errors[*index] == error) {
            earlier.push(self.errors.len());
            self.errors.push(error);
        }
    }

    pub(super) fn unchecked(&mut self, span: Span, form: Unchecked) {
        self.error(span, Reason::NotYetChecked { form });
    }

    // ---- the module frame -------------------------------------------

    pub(super) fn collect(&mut self) {
        for entry in &self.module.entries {
            match entry {
                Entry::Item(item) => match &item.kind {
                    // A `use` is sequential: the walk brings its names.
                    ItemKind::Impl { .. } | ItemKind::Use { .. } => {}
                    ItemKind::Type {
                        name,
                        base,
                        members,
                        limits,
                        ..
                    } => {
                        if matches!(
                            &item.kind,
                            ItemKind::Type { resource: true, .. }
                        ) {
                            self.error(name.span, Reason::DeclarationForm);
                            continue;
                        }
                        self.case(name, true);
                        let limited = base.is_some() || !limits.is_empty();
                        if !limited && members.is_none() {
                            self.error(name.span, Reason::DeclarationForm);
                            continue;
                        }
                        self.define(
                            name,
                            Space::Type,
                            Target::Type {
                                origin: Origin::This,
                                name: last(name),
                            },
                            item.public,
                        );
                        if let Some(members) = members {
                            self.constructors(name, members, item.public);
                        } else if limits.iter().any(|limit| {
                            matches!(limit, crate::ast::Limit::Test(_))
                        }) || base.is_some_and(|id| {
                            test_base(
                                self.module,
                                &self.declarations.prelude.module,
                                id,
                            ) || self.base_gate(id)
                        }) {
                            self.define(
                                name,
                                Space::Value,
                                Target::Type {
                                    origin: Origin::This,
                                    name: last(name),
                                },
                                item.public,
                            );
                        }
                    }
                    ItemKind::Declare { name, .. } => {
                        self.error(name.span, Reason::DeclarationForm);
                    }
                },
                Entry::Line(id) => self.main_line(*id),
            }
        }
        for entry in &self.module.entries {
            if let Entry::Item(item) = entry {
                if let ItemKind::Impl {
                    target,
                    claim,
                    members,
                } = &item.kind
                {
                    self.impl_item(*target, members, claim.is_some());
                }
            }
        }
    }

    /// Follow submodules, then import the final module or exported name.
    pub(super) fn import(&mut self, name: &ImportName, public: bool) {
        let binding = Name {
            segments: vec![String::from(name.local())],
            span: name.binding_span(),
        };
        let (module, mut consumed) = imports::import_root(name);
        let origin = self.import_origin(&module);
        let Some(mut origin) = origin else {
            self.error(name.span, Reason::UnknownModule);
            return;
        };
        if let Origin::File(stem) = &origin {
            if self.mode != ImportMode::Scan && self.cycle(stem) {
                self.error(name.span, Reason::ImportCycle);
            }
            if self.mode == ImportMode::Unit {
                self.used_faults(name.span, stem);
            }
        }
        self.reference_import(name, Space::Value);
        self.reference_import(name, Space::Type);
        let root = origin.clone();
        while let Some(member) = name.segments.get(consumed) {
            let Some(Target::Module(child)) =
                self.exported(&origin, member, Space::Value)
            else {
                break;
            };
            origin = child;
            consumed += 1;
        }
        let mut import = Import {
            root,
            module: origin.clone(),
            module_span: Span {
                start: name
                    .parts
                    .first()
                    .map_or(name.span.start, |span| span.start),
                end: name
                    .parts
                    .get(consumed - 1)
                    .map_or(name.span.end, |span| span.end),
            },
            module_spans: name.parts
                [usize::from(module.starts_with("self."))..consumed]
                .to_vec(),
            name_span: None,
            alias_span: name.alias.as_ref().map(|alias| alias.span),
            targets: Vec::new(),
        };
        if consumed == name.segments.len() {
            self.resolved.imports.push(import);
            self.case(&binding, false);
            self.define_import(
                name,
                &binding,
                Space::Value,
                Target::Module(origin),
                public,
            );
            return;
        }
        let member = &name.segments[consumed];
        import.name_span = name.parts.get(consumed).map(|first| Span {
            start: first.start,
            end: name.span.end,
        });
        if consumed + 1 == name.segments.len() {
            for space in [Space::Type, Space::Value] {
                if let Some(target) = self.exported(&origin, member, space) {
                    if import.targets.is_empty() {
                        self.case(
                            &binding,
                            matches!(
                                target,
                                Target::Type { .. }
                                    | Target::Constructor { .. }
                            ),
                        );
                    }
                    import.targets.push(target.clone());
                    self.define_import(name, &binding, space, target, public);
                }
            }
        }
        if import.targets.is_empty() {
            self.error(name.span, Reason::NotExported);
        }
        self.resolved.imports.push(import);
    }

    pub(super) fn import_origin(&self, root: &str) -> Option<Origin> {
        self.select_import(root)
            .origin
            .filter(|origin| match origin {
                Origin::File(key) => self.file(key).is_some(),
                _ => true,
            })
    }

    pub(super) fn select_import(&self, root: &str) -> imports::Selection {
        imports::select(
            root,
            self.lookup_value(root),
            self.own.or(self.lookup_home),
            self.own.or_else(|| self.context.map(|(stem, _)| stem)),
            self.sources,
        )
    }

    /// Whether `use stem` in the used module being checked closes an
    /// import cycle: it names that module, or a module loaded before it
    /// whose `use` lines reach it.
    fn cycle(&self, stem: &str) -> bool {
        let Some(own) = self.own else { return false };
        if stem == own {
            return true;
        }
        let position =
            |name: &str| self.files.iter().position(|(s, _)| s == name);
        if position(stem) >= position(own) {
            return false;
        }
        let mut seen = Vec::new();
        let mut pending = alloc::vec![String::from(stem)];
        while let Some(next) = pending.pop() {
            if next == own {
                return true;
            }
            if seen.contains(&next) {
                continue;
            }
            if let Some(module) = self.file(&next) {
                pending.extend(self.used(module, &next));
            }
            seen.push(next);
        }
        false
    }

    /// Report at `span` a cycle among, or a bare line in, the file
    /// modules `use stem` reaches that no earlier `use` reached.
    fn used_faults(&mut self, span: Span, stem: &str) {
        let mut reached = core::mem::take(&mut self.reached);
        let (cycle, main) = self.reach(stem, &mut Vec::new(), &mut reached);
        self.reached = reached;
        if cycle {
            self.error(span, Reason::ImportCycle);
        }
        if main {
            self.error(span, Reason::NoMain);
        }
    }

    /// Whether the file modules from `stem` on, past those `reached`,
    /// return to one on the `path` of uses that led here, and whether one
    /// has a line that is neither an item nor a binding.
    fn reach(
        &self,
        stem: &str,
        path: &mut Vec<String>,
        reached: &mut Vec<String>,
    ) -> (bool, bool) {
        if path.iter().any(|item| item == stem) {
            return (true, false);
        }
        if reached.iter().any(|r| r == stem) {
            return (false, false);
        }
        let Some(module) = self.file(stem) else {
            return (false, false);
        };
        let mut main = module.entries.iter().any(|entry| {
            matches!(entry, Entry::Line(id)
                if !matches!(module.expressions[id.0].kind, ExprKind::Bind { .. }))
        });
        let mut cycle = false;
        path.push(String::from(stem));
        for next in self.used(module, stem) {
            let (c, m) = self.reach(&next, path, reached);
            cycle |= c;
            main |= m;
        }
        path.pop();
        reached.push(String::from(stem));
        (cycle, main)
    }

    /// A host module or a supplied file module, by name.
    pub(super) fn module_origin(&self, name: &str) -> Option<Origin> {
        self.module_origin_at(name, self.own.or(self.lookup_home))
    }

    fn module_origin_at(
        &self,
        name: &str,
        home: Option<&str>,
    ) -> Option<Origin> {
        if name != "self"
            && !name.starts_with("self.")
            && self.declarations.get_module(name).is_some()
        {
            return Some(Origin::Host(String::from(name)));
        }
        module_key(home, name)
            .filter(|key| self.file(key).is_some())
            .map(Origin::File)
    }

    #[must_use]
    pub fn used(&self, module: &Module, home: &str) -> Vec<String> {
        imported_modules_sources(
            module,
            self.declarations,
            self.sources,
            Some(home),
            None,
        )
        .into_iter()
        .filter_map(|(root, _)| {
            match self.module_origin_at(&root, Some(home)) {
                Some(Origin::File(key)) => Some(key),
                _ => None,
            }
        })
        .collect()
    }

    pub(super) fn file(&self, name: &str) -> Option<&Module> {
        self.files
            .iter()
            .find(|(stem, _)| stem == name)
            .map(|(_, module)| module)
    }

    /// A public name of a host or file module.
    pub(super) fn exported(
        &self,
        origin: &Origin,
        name: &str,
        space: Space,
    ) -> Option<Target> {
        self.exported_binding(origin, name, space)
            .map(|binding| binding.target)
    }

    pub(super) fn exported_binding(
        &self,
        origin: &Origin,
        name: &str,
        space: Space,
    ) -> Option<Binding> {
        self.exported_path(origin, name, space, &mut Vec::new())
    }

    /// Follow public imports without changing the original declaration identity.
    fn exported_path(
        &self,
        origin: &Origin,
        name: &str,
        space: Space,
        seen: &mut Vec<(Origin, String, Space)>,
    ) -> Option<Binding> {
        let key = (origin.clone(), String::from(name), space);
        if seen.contains(&key) {
            return None;
        }
        seen.push(key);
        let found = (|| match origin {
            Origin::Host(module) => {
                if space == Space::Value {
                    let child = alloc::format!("{module}.{name}");
                    if self.declarations.get_module(&child).is_some() {
                        return Some(Binding::direct(Target::Module(
                            Origin::Host(child),
                        )));
                    }
                }
                let namespace = self.declarations.get_module(module)?;
                let direct = match space {
                    Space::Value => {
                        namespace_value(namespace, origin.clone(), name).filter(
                            |_| namespace.value(name).is_none_or(|d| d.public),
                        )
                    }
                    Space::Type => namespace
                        .ty(name)
                        .filter(|declared| declared.public)
                        .and_then(|_| {
                            namespace_type(namespace, origin.clone(), name)
                        }),
                };
                let declared = match space {
                    Space::Value => namespace.value(name).is_some(),
                    Space::Type => namespace.ty(name).is_some(),
                };
                let direct = direct.map(Binding::direct);
                if declared {
                    direct
                } else {
                    direct.or_else(|| {
                        self.reexported(
                            &namespace.module,
                            origin,
                            name,
                            space,
                            seen,
                        )
                    })
                }
            }
            Origin::File(stem) => {
                let module = self.file(stem)?;
                if module.resource_declarations() {
                    return None;
                }
                file_export(
                    module,
                    &self.declarations.prelude.module,
                    origin,
                    name,
                    space,
                )
                .map(Binding::direct)
                .or_else(|| {
                    if space == Space::Value
                        && top_bindings(module)
                            .any(|(bound, _, _)| bound == name)
                    {
                        None
                    } else {
                        self.reexported(module, origin, name, space, seen)
                    }
                })
            }
            _ => None,
        })();
        seen.pop();
        found
    }

    /// Replay import bindings in their own module's source order.
    fn reexported(
        &self,
        module: &Module,
        owner: &Origin,
        name: &str,
        space: Space,
        seen: &mut Vec<(Origin, String, Space)>,
    ) -> Option<Binding> {
        let home = match owner {
            Origin::File(key) => Some(key.as_str()),
            _ => None,
        };
        let bound_owner = self.sources.owns_row(home);
        let mut roots = BTreeMap::new();
        for entry in &module.entries {
            let item = match entry {
                Entry::Item(item) => item,
                Entry::Line(id) if bound_owner => {
                    let ExprKind::Bind { pattern, .. } =
                        module.expressions[id.0].kind
                    else {
                        continue;
                    };
                    let mut shadows = BTreeMap::new();
                    imports::shadow(module, pattern, &mut shadows);
                    for local in shadows.into_keys() {
                        roots.insert(local, None);
                    }
                    continue;
                }
                Entry::Line(_) => continue,
            };
            let ItemKind::Use { names } = &item.kind else {
                continue;
            };
            for path in names {
                let exported = item.public && path.local() == name;
                let (first, consumed) = imports::import_root(path);
                let Some(binding) =
                    self.reexport_root(&first, home, bound_owner, &roots)
                else {
                    continue;
                };
                let final_space = if exported { space } else { Space::Value };
                let Some(mut target) = self.reexport_path(
                    binding,
                    &path.segments[consumed..],
                    final_space,
                    seen,
                ) else {
                    continue;
                };
                if let Some(alias) = &path.alias {
                    target.alias = Some(Alias {
                        origin: owner.clone(),
                        site: alias.span,
                    });
                }
                if bound_owner || matches!(&target.target, Target::Module(_)) {
                    roots.insert(
                        String::from(path.local()),
                        matches!(&target.target, Target::Module(_))
                            .then(|| target.clone()),
                    );
                }
                if exported
                    && (space == Space::Value
                        || !matches!(target.target, Target::Module(_)))
                {
                    return Some(target);
                }
            }
        }
        None
    }

    fn reexport_root(
        &self,
        first: &str,
        home: Option<&str>,
        bound_owner: bool,
        roots: &BTreeMap<String, Option<Binding>>,
    ) -> Option<Binding> {
        let binding = if !bound_owner {
            roots.get(first).cloned().flatten().or_else(|| {
                self.module_origin_at(first, home)
                    .map(|origin| Binding::direct(Target::Module(origin)))
            })
        } else if first == "self" || first.starts_with("self.") {
            imports::select(first, None, home, home, self.sources)
                .origin
                .map(|origin| Binding::direct(Target::Module(origin)))
        } else if let Some(binding) = roots.get(first) {
            binding.clone()
        } else {
            imports::select(
                first,
                self.global_value(first),
                home,
                home,
                self.sources,
            )
            .origin
            .map(|origin| Binding::direct(Target::Module(origin)))
        };
        let binding = binding?;
        if bound_owner
            && matches!(&binding.target, Target::Module(Origin::File(key)) if self.file(key).is_none())
        {
            return None;
        }
        Some(binding)
    }

    fn reexport_path(
        &self,
        mut binding: Binding,
        segments: &[String],
        final_space: Space,
        seen: &mut Vec<(Origin, String, Space)>,
    ) -> Option<Binding> {
        for (index, segment) in segments.iter().enumerate() {
            let Target::Module(module) = binding.target else {
                return None;
            };
            let space = if index + 1 == segments.len() {
                final_space
            } else {
                Space::Value
            };
            binding = self.exported_path(&module, segment, space, seen)?;
        }
        Some(binding)
    }
}

/// A `pub` name of a file module, read syntactically.
fn file_export(
    module: &Module,
    prelude: &Module,
    origin: &Origin,
    name: &str,
    space: Space,
) -> Option<Target> {
    // Marked types belong only to trusted Host registration. This invalid source
    // module cannot export indirect signatures, constructors or containing types.
    if module.resource_declarations() {
        return None;
    }
    let origin = origin.clone();
    for entry in &module.entries {
        match entry {
            Entry::Item(item) if item.public => match (&item.kind, space) {
                (ItemKind::Type { name: ty, .. }, Space::Type)
                    if last(ty) == name =>
                {
                    return Some(Target::Type {
                        origin,
                        name: name.to_string(),
                    });
                }
                (
                    ItemKind::Type {
                        name: ty, members, ..
                    },
                    Space::Value,
                ) => {
                    if members.is_none() {
                        if last(ty) == name && test_chain(module, prelude, name)
                        {
                            return Some(Target::Type {
                                origin,
                                name: name.to_string(),
                            });
                        }
                        continue;
                    }
                    let sum = members
                        .iter()
                        .flatten()
                        .any(|m| matches!(m, Member::Constructor { .. }));
                    let constructor = if sum {
                        members.iter().flatten().any(
                            |m| matches!(m, Member::Constructor { name: c, .. } if last(c) == name),
                        )
                    } else {
                        last(ty) == name
                    };
                    if constructor {
                        return Some(Target::Constructor {
                            origin,
                            ty: last(ty),
                            name: name.to_string(),
                        });
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    // Its final binding of the name decides.
    let exported = space == Space::Value
        && top_bindings(module)
            .filter(|(bound, _, _)| bound == name)
            .last()
            .is_some_and(|(_, public, _)| public);
    exported.then(|| Target::Value {
        origin,
        name: name.to_string(),
    })
}

pub(super) fn test_chain(
    module: &Module,
    prelude: &Module,
    name: &str,
) -> bool {
    tests_any(module, prelude, alloc::vec![name.to_string()])
}

fn test_base(module: &Module, prelude: &Module, id: TypeId) -> bool {
    let mut names = Vec::new();
    base_heads(module, id, &mut names);
    tests_any(module, prelude, names)
}

/// Whether one of the names, or a base below it, has a test. Names are read
/// level by level and each once: a base that names a type twice would
/// otherwise be read 2^depth times.
fn tests_any(module: &Module, prelude: &Module, names: Vec<String>) -> bool {
    let mut seen = alloc::collections::BTreeSet::new();
    let mut level: Vec<_> = names.into_iter().map(|n| (module, n)).collect();
    for _ in 0..=crate::parse::MAX_NESTING {
        let mut next = Vec::new();
        for (module, name) in level {
            if !seen.insert((core::ptr::eq(module, prelude), name.clone())) {
                continue;
            }
            let declaration = module.entries.iter().find_map(|entry| {
                let Entry::Item(item) = entry else {
                    return None;
                };
                match &item.kind {
                    ItemKind::Type {
                        name: n,
                        base,
                        limits,
                        ..
                    } if last_is(n, &name) => Some((base, limits)),
                    _ => None,
                }
            });
            if let Some((base, limits)) = declaration {
                if limits
                    .iter()
                    .any(|l| matches!(l, crate::ast::Limit::Test(_)))
                {
                    return true;
                }
                if let Some(id) = base {
                    let mut heads = Vec::new();
                    base_heads(module, *id, &mut heads);
                    next.extend(heads.into_iter().map(|n| (module, n)));
                }
            } else if !core::ptr::eq(module, prelude) {
                next.push((prelude, name));
            }
        }
        level = next;
    }
    false
}

fn base_heads(module: &Module, id: TypeId, names: &mut Vec<String>) {
    match &module.types[id.0].kind {
        TypeKind::Named { name, .. } => names.push(last(name)),
        TypeKind::Both(parts) | TypeKind::Either(parts) => {
            for part in parts {
                base_heads(module, *part, names);
            }
        }
        TypeKind::Not(inner) => base_heads(module, *inner, names),
        _ => {}
    }
}

/// Timing forms are identified by origin, so user declarations may shadow them.
#[doc(hidden)]
#[must_use]
pub fn timing(target: Option<&Target>) -> Option<phase::Phase> {
    match target {
        Some(Target::Type {
            origin: Origin::Prelude,
            name,
        }) if name == "Compile" => Some(phase::Phase::Compile),
        Some(Target::Type {
            origin: Origin::Prelude,
            name,
        }) if name == "Init" => Some(phase::Phase::Init),
        _ => None,
    }
}
