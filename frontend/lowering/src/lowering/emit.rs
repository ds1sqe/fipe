//! Preparing a line's sources and emitting them as one unit: reserving,
//! defining and filling their nodes (a cast through its adapter), then
//! assembling the unit and keeping what later lines read.
mod aliases;
mod captures;
mod contributions;
mod definitions;
mod readiness;
mod sources;

use self::sources::sources;
use super::{
    free_parameters, hir, hir::Unit, Body, Contribution, Index, Origin,
    Prepared, Rc, Readiness, Scope, Source, String, Type, TypeName, Vec,
};
pub use sources::file_order;

impl Index {
    pub fn emit(
        &mut self,
        module: &crate::ast::Module,
        resolved: crate::resolve::Resolved,
        typed: crate::typed::Typed,
        declarations: &crate::decl::Declarations,
        files: &[(String, crate::ast::Module)],
        cache: &crate::typed::files::FileCache,
    ) -> hir::Unit {
        let prepared = self
            .prepare(
                (module, self.home.clone().unwrap_or(Origin::This)),
                resolved,
                typed,
                declarations,
                files,
                cache,
            )
            .expect("checked source runtime dependencies");
        self.emit_prepared(prepared)
    }

    pub fn prepare<'a>(
        &self,
        (module, home): (&'a crate::ast::Module, Origin),
        resolved: crate::resolve::Resolved,
        typed: crate::typed::Typed,
        declarations: &'a crate::decl::Declarations,
        files: &'a [(String, crate::ast::Module)],
        cache: &crate::typed::files::FileCache,
    ) -> Option<Prepared<'a>> {
        let mut sources = sources(
            module,
            resolved,
            typed,
            declarations,
            files,
            cache,
            self.store.source_modules(),
        )?;
        if let Some(start) = self.fragment_start {
            sources[0].roots.retain(|id| {
                let expression = &module.expressions[id.0];
                expression.span.start >= start
                    || matches!(
                        expression.kind,
                        crate::ast::ExprKind::Bind { .. }
                    )
            });
        }
        sources[0].parameters_home = home.clone();
        sources[0].type_home = home.clone();
        sources[0].home = home;
        sources.retain(|source| {
            !self
                .emitted
                .contains(&(source.home.clone(), source.roots.clone()))
        });
        let definitions: Vec<_> = sources
            .iter()
            .map(|source| self.definition_inputs(source))
            .collect();
        let contributions = self.source_contributions(&sources, &definitions);
        let planned = sources
            .iter()
            .zip(&definitions)
            .flat_map(|(source, inputs)| {
                inputs
                    .iter()
                    .map(move |input| (source.home.clone(), input.site))
            })
            .collect();
        let available: alloc::collections::BTreeSet<_> = sources
            .iter()
            .zip(&contributions)
            .flat_map(|(source, contribution)| {
                contribution
                    .owned
                    .iter()
                    .map(move |site| (source.home.clone(), *site))
            })
            .collect();
        if !sources
            .iter()
            .zip(&contributions)
            .all(|(source, contribution)| {
                self.aliases_ready(source, contribution, &available, &[])
            })
        {
            return None;
        }
        let ready = Readiness {
            sources: &sources,
            contributions: &contributions,
            owned: &available,
            definitions: &planned,
        };
        if !sources.iter().zip(&definitions).zip(&contributions).all(
            |((source, own), contribution)| {
                self.source_ready(source, own, &[], contribution, &ready)
            },
        ) {
            return None;
        }
        Some(Prepared {
            sources,
            definitions,
            contributions,
        })
    }

    fn reserve_sources(
        &mut self,
        sources: &[Source<'_>],
        contributions: &[Contribution],
    ) -> Vec<Scope> {
        let mut scopes = Vec::new();
        let mut owned_slots = alloc::collections::BTreeMap::new();
        for (source, contribution) in sources.iter().zip(contributions) {
            let scope = self.reserve(source, contribution, &owned_slots);
            for site in &contribution.owned {
                if let Some(slot) = scope.slots.get(site) {
                    owned_slots.insert((source.home.clone(), *site), *slot);
                }
            }
            scopes.push(scope);
        }
        for ((source, scope), contribution) in
            sources.iter().zip(&scopes).zip(contributions)
        {
            for ((start, end), _) in &source.typed.frozen {
                let site = crate::token::Span {
                    start: *start,
                    end: *end,
                };
                if !contribution.owned.contains(&site) {
                    continue;
                }
                if let Some(slot) = scope.slots.get(&site) {
                    self.store.insert_slot((source.home.clone(), site), *slot);
                }
            }
        }
        for ((source, scope), contribution) in
            sources.iter().zip(&mut scopes).zip(contributions)
        {
            self.resolve_aliases(source, scope, contribution, &owned_slots);
        }
        scopes
    }

    pub fn emit_prepared(&mut self, prepared: Prepared<'_>) -> Unit {
        let Prepared {
            sources,
            definitions,
            contributions,
        } = prepared;
        self.store
            .resources(sources[0].declarations.has_resources());
        self.source_module(&sources[0].module);
        let entry_start = self.store.tables().entries.len();
        let scopes = self.reserve_sources(&sources, &contributions);
        let bodies: Vec<_> = sources
            .iter()
            .zip(&scopes)
            .zip(definitions)
            .map(|((source, scope), inputs)| {
                self.emit_definitions(source, scope, inputs)
            })
            .collect();
        for source in &sources {
            for dispatch in &source.typed.dispatch {
                let key = (dispatch.name.clone(), dispatch.receiverless);
                if !self.dispatch.contains_key(&key) {
                    let index = self.store.push_dispatch(hir::Dispatch {
                        label: dispatch.name.clone(),
                        rows: Vec::new(),
                    });
                    self.dispatch.insert(key, index);
                }
            }
        }
        for (source, scope) in sources.iter().zip(&scopes) {
            self.tests(source, scope, &sources, &scopes);
        }
        for source in &sources {
            self.dispatch_rows(source);
        }
        for ((source, scope), bodies) in
            sources.iter().zip(&scopes).zip(&bodies)
        {
            self.fill(source, scope, bodies);
            self.local_functions(scope);
            self.captures(scope);
        }
        self.modules(&sources, &scopes);
        let main_kind =
            self.sequence(&sources[0], &scopes[0], &sources[0].roots);
        let main = match main_kind {
            hir::Kind::Block(lines) => lines,
            kind => {
                let ty = sources[0].typed.main.as_ref().expect("main type");
                alloc::vec![self.source_node(
                    &sources[0],
                    sources[0].module.span,
                    ty,
                    kind
                )]
            }
        };
        let mut plan = Vec::new();
        for (source, scope) in sources.iter().zip(&scopes) {
            self.entries(source, scope, &mut plan);
        }
        let input = match &sources[0].typed.main {
            Some(Type::Function { parameter, result })
                if !matches!(**result, Type::Function { .. }) =>
            {
                let namespace = self.namespace(&sources[0].home);
                self.limit_entry(
                    &sources[0],
                    parameter,
                    (sources[0].module.span, namespace),
                    true,
                )
            }
            _ => None,
        };
        let mut parameters = Vec::new();
        if let Some(ty) = &sources[0].typed.main {
            free_parameters(&self.source_ty(&sources[0], ty), &mut parameters);
        }
        for source in &sources {
            self.emitted
                .push((source.home.clone(), source.roots.clone()));
        }
        self.remember(&sources[0], &scopes[0], &contributions[0]);
        debug_assert!(
            self.undeclared(sources[0].declarations).is_empty(),
            "undeclared meanings {:?}",
            self.undeclared(sources[0].declarations)
        );
        hir::Unit {
            assessment: None,
            tables: self.store.unit(),
            written_members: None,
            modules: self.store.tables().modules.len(),
            parameters,
            main,
            plan: self.store.tables().entries[entry_start..].to_vec(),
            input,
        }
    }

    /// The meanings named by a type with no declaration behind them:
    /// `Index::meaning`'s placeholders that no checked layout completed,
    /// no Prelude, command or Host namespace declares and that are no
    /// module's marker. Admission refuses a reference to one.
    fn undeclared(
        &self,
        declarations: &crate::decl::Declarations,
    ) -> Vec<&TypeName> {
        self.meanings
            .keys()
            .filter(|name| {
                if let Origin::Host(module) | Origin::File(module) =
                    &name.origin
                {
                    if *module == name.name {
                        return false;
                    }
                }
                let declared = match &name.origin {
                    Origin::Prelude => declarations.prelude.ty(&name.name),
                    Origin::Commands => declarations
                        .commands
                        .as_ref()
                        .and_then(|commands| commands.ty(&name.name)),
                    Origin::Host(module) => declarations
                        .get_module(module)
                        .and_then(|module| module.ty(&name.name)),
                    _ => None,
                };
                declared.is_none() && !self.store.shapes().contains_key(*name)
            })
            .collect()
    }

    /// Keep the module the unit's home emits from, for later lines'
    /// supplied expressions.
    fn source_module(&mut self, module: &crate::ast::Module) {
        let home = self.home.clone().unwrap_or(Origin::This);
        self.store
            .insert_source_module(home, Rc::new(module.clone()));
    }

    fn remember(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        contribution: &Contribution,
    ) {
        if self.home.is_some() {
            for ((start, end), _) in &source.typed.frozen {
                let site = crate::token::Span {
                    start: *start,
                    end: *end,
                };
                if !contribution.owned.contains(&site) {
                    continue;
                }
                if let Some(slot) = scope.slots.get(&site) {
                    self.store.insert_visible(site, *slot);
                }
            }
        }
    }

    fn modules(&mut self, sources: &[Source<'_>], scopes: &[Scope]) {
        for (source, scope) in sources.iter().zip(scopes) {
            if source.initializes_file {
                let Origin::File(label) = &source.home else {
                    unreachable!("file initializer has a File origin")
                };
                let kind = self.sequence(source, scope, &source.roots);
                let hir::Kind::Block(lines) = kind else {
                    unreachable!("module sequence")
                };
                let namespace = self.namespace(&source.home);
                self.store.push_module(hir::Module {
                    namespace,
                    label: label.clone(),
                    lines,
                });
            }
        }
    }

    pub(super) fn cast_adapter(
        &mut self,
        source: &Source<'_>,
        index: usize,
        cast: &crate::typed::Cast,
        value: usize,
    ) -> (hir::Type, hir::Kind) {
        let from = self.source_ty(source, &cast.from);
        let to = self.source_ty(source, &cast.to);
        let kind = if cast.row == crate::typed::CastRow::Pack {
            hir::Kind::Pack { tag: from, value }
        } else {
            let row = match cast.row {
                crate::typed::CastRow::Number => hir::CastRow::Number,
                crate::typed::CastRow::Read => hir::CastRow::Read,
                crate::typed::CastRow::Show => hir::CastRow::Show,
                crate::typed::CastRow::Codec => hir::CastRow::Codec,
                crate::typed::CastRow::Bytes => hir::CastRow::Bytes,
                crate::typed::CastRow::Pack => unreachable!(),
            };
            let operation = cast.operation.as_ref().map(|operation| {
                self.selected(
                    source,
                    source.module.expressions[index].span,
                    &operation.selected,
                    &operation.meanings,
                    &operation.ty,
                    Some(value),
                )
            });
            hir::Kind::Cast {
                operation,
                row,
                from,
                to: to.clone(),
                value,
            }
        };
        (to, kind)
    }

    pub(super) fn fill(
        &mut self,
        source: &Source<'_>,
        scope: &Scope,
        bodies: &[Body],
    ) {
        for (index, node) in scope.nodes.iter().enumerate() {
            let Some(node) = node else { continue };
            let kind =
                self.expression(source, scope, crate::ast::ExprId(index));
            self.store.node_mut(*node).kind = kind;
            if let Some(cast) = source.typed.casts[index]
                .as_ref()
                .filter(|_| !scope.payload_casts.contains_key(&index))
            {
                let mut original = self.store.tables().nodes[*node].clone();
                original.ty = self.source_ty(source, &cast.from);
                let value = self.store.push_node(original);
                // The adapter takes the node: a host use recorded on it
                // follows the call, as an entry's move does, except the
                // cast's own use, which the adapter runs.
                self.store.retarget_host_uses(*node, value, true);
                let (to, kind) = self.cast_adapter(source, index, cast, value);
                let mut node = self.store.node_mut(*node);
                node.ty = to;
                node.kind = kind;
            }
        }
        for body in bodies {
            if body.expression.is_none() {
                let node =
                    self.store.tables().definitions[body.definition].body;
                let kind = self.function(source, scope, &body.arms);
                self.store.node_mut(node).kind = kind;
            }
            let definition =
                self.store.tables().definitions[body.definition].clone();
            let mut body = definition.body;
            loop {
                let next = match &self.store.tables().nodes[body].kind {
                    hir::Kind::Block(parts) if parts.len() == 1 => {
                        Some(parts[0])
                    }
                    _ => None,
                };
                let Some(next) = next else { break };
                body = next;
            }
            if let hir::Kind::Function {
                parameters, hidden, ..
            } = &mut self.store.node_mut(body).kind
            {
                *parameters = definition.parameters;
                *hidden = definition.hidden;
            }
        }
    }
}
