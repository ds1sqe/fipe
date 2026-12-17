//! Names, definitions, references and hover content at a source position.

use fipe_ast::ast::ExprKind;
use fipe_semantic::types::Scheme;

use crate::actions::rename::{self, Matching, Symbol};

use super::{
    ast, decl, declaration_lines, declared, export_site, import_spans,
    member_spans, name_at, namespace, origin, resolve, resolve_partial_at,
    token, with_origin, Analysis, Content, Host, Located, Module, Node, Origin,
    Resolved, Source, Target,
};

impl Analysis {
    /// The start of the name segment at `offset`, or `offset` when no
    /// name is there: a cursor just after a name is on the name.
    #[must_use]
    pub fn on_name(&self, offset: usize) -> usize {
        if let Some(link) = self.documentation_link_at(offset) {
            return self
                .resolved
                .references
                .iter()
                .find(|reference| {
                    link.name_span.start <= reference.span.start
                        && reference.span.end <= link.name_span.end
                        && reference.span.start <= offset
                        && offset <= reference.span.end
                })
                .map_or(offset, |reference| reference.span.start);
        }
        name_at(&self.text, offset).map_or(offset, |(start, _)| start)
    }

    /// A real documentation symbol link at an original source offset.
    #[must_use]
    pub fn documentation_link_at(
        &self,
        offset: usize,
    ) -> Option<&resolve::DocumentationLink> {
        self.resolved
            .documentation_links
            .iter()
            .find(|link| link.span.start <= offset && offset < link.span.end)
    }

    /// Whether `name` is written in the document as a name or the
    /// first segment of one.
    #[must_use]
    pub fn mentions(&self, name: &str) -> bool {
        crate::actions::rename::mentions(&self.text, name)
    }

    /// The node under byte `offset` and what it names.
    #[must_use]
    pub fn target_at(&self, offset: usize) -> Option<(Node, Target)> {
        let node = self.module.at(offset)?;
        let target = match node {
            Node::Expr(id) => self.resolved.expr(id),
            Node::Pattern(id) => self.resolved.pattern(id),
            Node::Type(id) => self.resolved.ty(id),
        }?;
        Some((node, target.clone()))
    }

    /// What the `use` segment under byte `offset` names: its module, or
    /// what its imported name names in each namespace.
    #[must_use]
    pub fn import_at(&self, offset: usize) -> Option<Vec<Target>> {
        let within =
            |span: token::Span| span.start <= offset && offset <= span.end;
        self.resolved.imports.iter().find_map(|import| {
            if import.alias_span.is_some_and(within) {
                Some(if import.targets.is_empty() {
                    vec![Target::Module(import.module.clone())]
                } else {
                    import.targets.clone()
                })
            } else if import.module_spans.iter().copied().any(within) {
                Some(vec![Target::Module(import.module.clone())])
            } else if import.name_span.is_some_and(within)
                && !import.targets.is_empty()
            {
                Some(import.targets.clone())
            } else {
                None
            }
        })
    }

    /// What byte `offset` names: the node's target, or a `use`
    /// segment's targets.
    #[must_use]
    pub fn targets_at(&self, offset: usize) -> Vec<Target> {
        if let Some(link) = self.documentation_link_at(offset) {
            return self
                .reference_at(offset)
                .map(|reference| reference.target.clone())
                .or_else(|| {
                    link.target.clone().filter(|target| {
                        !matches!(target, Target::Members { .. })
                    })
                })
                .into_iter()
                .collect();
        }
        self.target_at(offset).map_or_else(
            || self.import_at(offset).unwrap_or_default(),
            |(_, target)| vec![target],
        )
    }

    /// What the declaration under byte `offset` defines: a top-level
    /// value, type or constructor of the document, or a local's binder.
    #[must_use]
    pub fn declaration_at(&self, offset: usize) -> Option<Target> {
        let (start, end) = name_at(&self.text, offset)?;
        let word = self.text.get(start..end)?;
        let mut candidates = vec![
            Target::Value {
                origin: Origin::This,
                name: String::from(word),
            },
            Target::Type {
                origin: Origin::This,
                name: String::from(word),
            },
        ];
        for entry in &self.module.entries {
            let ast::Entry::Item(item) = entry else {
                continue;
            };
            let ast::ItemKind::Type {
                name,
                members: Some(members),
                ..
            } = &item.kind
            else {
                continue;
            };
            for member in members {
                if let ast::Member::Constructor { name: built, .. } = member {
                    if built.segments == [word] {
                        candidates.push(Target::Constructor {
                            origin: Origin::This,
                            ty: name.segments.join("."),
                            name: String::from(word),
                        });
                    }
                }
            }
        }
        let at = |span: token::Span| span.start <= start && end <= span.end;
        if let Some(found) = candidates
            .into_iter()
            .find(|candidate| self.resolved.site(candidate).is_some_and(at))
        {
            return Some(found);
        }
        let Some(Node::Pattern(id)) = self.module.at(offset) else {
            return None;
        };
        match &self.module.pattern(id)?.kind {
            ast::PatternKind::Name(name)
            | ast::PatternKind::Default { name, .. } => {
                Some(Target::Local { site: name.span })
            }
            _ => None,
        }
    }

    pub(super) fn file_index(&self, stem: &str) -> Option<usize> {
        self.files.iter().position(|file| file.stem == stem)
    }

    /// The resolution of file module `index`, as a used module.
    pub(crate) fn file_resolved(&self, host: &Host, index: usize) -> Resolved {
        let module = &self.files[index].module;
        resolve_partial_at(
            module,
            &host.declarations,
            &self.pairs,
            Some(&self.files[index].stem),
        )
        .0
    }

    /// The names file module `index` exports.
    #[must_use]
    pub fn file_exports(&self, host: &Host, index: usize) -> Vec<String> {
        self.file_resolved(host, index)
            .exports
            .into_iter()
            .map(|export| export.name)
            .collect()
    }

    /// Definitions at a source offset, including checked documentation tails.
    #[must_use]
    pub fn definitions_at(&self, host: &Host, offset: usize) -> Vec<Located> {
        if let Some(member) = self
            .typed
            .documentation
            .iter()
            .flat_map(|link| &link.members)
            .find(|member| {
                member.span.start <= offset && offset <= member.span.end
            })
        {
            return member
                .destination
                .as_ref()
                .and_then(|destination| {
                    self.documentation_destination(&Source::This, destination)
                })
                .into_iter()
                .collect();
        }
        let mut places = Vec::new();
        for target in self.targets_at(offset) {
            for place in self.definition(host, &target) {
                if !places.contains(&place) {
                    places.push(place);
                }
            }
        }
        places
    }

    pub(super) fn documentation_destination(
        &self,
        owner: &Source,
        (origin, span): &(Origin, token::Span),
    ) -> Option<Located> {
        let source = match origin {
            Origin::This => owner.clone(),
            Origin::File(stem) => Source::File(self.file_index(stem)?),
            Origin::Host(name) => Source::Host(name.clone()),
            Origin::Commands => Source::Host("commands".into()),
            Origin::Prelude => Source::Prelude,
            Origin::Line(_) => return None,
        };
        Some((source, (span.start, span.end)))
    }

    /// Where `target` is defined.
    #[must_use]
    pub fn definition(&self, host: &Host, target: &Target) -> Vec<Located> {
        if let Target::Local { site } = target {
            return vec![(Source::This, (site.start, site.end))];
        }
        match target {
            Target::TypeMember { ty, member } => {
                return match ty.as_ref() {
                    Target::Type { origin, name } => self
                        .source_module(host, origin)
                        .map(|(module, text, source)| {
                            member_spans(module, text, name, member)
                                .into_iter()
                                .map(|span| (source.clone(), span))
                                .collect()
                        })
                        .unwrap_or_default(),
                    _ => Vec::new(),
                };
            }
            Target::Members { head, members } => {
                let [member] = members.as_slice() else {
                    return Vec::new();
                };
                return self
                    .head_type(head)
                    .map(|name| self.member_sites(host, &name, member))
                    .unwrap_or_default();
            }
            _ => {}
        }
        match target {
            Target::Module(Origin::File(stem)) => {
                return self
                    .file_index(stem)
                    .map(|index| (Source::File(index), (0, 0)))
                    .into_iter()
                    .collect();
            }
            Target::Module(Origin::Host(name)) => {
                return host
                    .source(name)
                    .map(|_| (Source::Host(name.clone()), (0, 0)))
                    .into_iter()
                    .collect();
            }
            _ => {}
        }
        let Some(origin) = origin(target) else {
            return Vec::new();
        };
        match origin {
            Origin::This => self
                .resolved
                .site(target)
                .map(|span| (Source::This, (span.start, span.end)))
                .into_iter()
                .collect(),
            Origin::File(stem) => {
                let Some(index) = self.file_index(stem) else {
                    return Vec::new();
                };
                let local = with_origin(target, Origin::This);
                let resolved = self.file_resolved(host, index);
                // A value binding is a local of its own module; its
                // export names its site.
                resolved
                    .site(&local)
                    .or_else(|| export_site(&resolved, &local))
                    .map(|span| (Source::File(index), (span.start, span.end)))
                    .into_iter()
                    .collect()
            }
            Origin::Commands | Origin::Host(_) | Origin::Prelude => {
                declared(host, origin, target).into_iter().collect()
            }
            Origin::Line(_) => Vec::new(),
        }
    }

    fn source_module<'a>(
        &'a self,
        host: &'a Host,
        origin: &Origin,
    ) -> Option<(&'a Module, &'a str, Source)> {
        match origin {
            Origin::This => Some((&self.module, &self.text, Source::This)),
            Origin::File(stem) => {
                let index = self.file_index(stem)?;
                let file = &self.files[index];
                Some((&file.module, &file.text, Source::File(index)))
            }
            Origin::Prelude | Origin::Host(_) | Origin::Commands => {
                let (namespace, source) = namespace(host, origin)?;
                let text = match &source {
                    Source::Prelude => decl::prelude_source(),
                    Source::Host(name) => host.source(name)?.1,
                    _ => return None,
                };
                Some((&namespace.module, text, source))
            }
            Origin::Line(_) => None,
        }
    }

    /// Every use of `target` in the document and the file modules it
    /// uses, and its definition when `declaration` is set.
    #[must_use]
    pub fn references(
        &self,
        host: &Host,
        target: &Target,
        declaration: bool,
    ) -> Vec<Located> {
        let defined_in = match origin(target) {
            Some(Origin::File(stem)) => self.file_index(stem),
            _ => None,
        };
        let mut found = Vec::new();
        for node in self.resolved.uses(target) {
            if let Some(span) = Self::span(&self.module, node) {
                found.push((Source::This, span));
            }
        }
        for span in import_spans(&self.resolved, target) {
            found.push((Source::This, span));
        }
        found.extend(
            self.resolved
                .documentation_uses(target)
                .into_iter()
                .map(|span| (Source::This, (span.start, span.end))),
        );
        // A file module sees a target of its own as `This`, and one of
        // another file module by that module's stem.
        let file_module = matches!(target, Target::Module(Origin::File(_)));
        if file_module || matches!(origin(target), Some(Origin::File(_))) {
            for (index, file) in self.files.iter().enumerate() {
                let local = if Some(index) == defined_in {
                    with_origin(target, Origin::This)
                } else {
                    target.clone()
                };
                let resolved = self.file_resolved(host, index);
                let own = (Some(index) == defined_in)
                    .then(|| export_site(&resolved, &local))
                    .flatten()
                    .map(|site| Target::Local { site });
                let mut nodes: Vec<Node> = resolved.uses(&local).collect();
                if let Some(own) = &own {
                    nodes.extend(resolved.uses(own));
                }
                for node in nodes {
                    if let Some(span) = Self::span(&file.module, node) {
                        found.push((Source::File(index), span));
                    }
                }
                for span in import_spans(&resolved, &local) {
                    found.push((Source::File(index), span));
                }
                let mut documentation = resolved.documentation_uses(&local);
                if let Some(own) = &own {
                    documentation.extend(resolved.documentation_uses(own));
                }
                found.extend(
                    documentation.into_iter().map(|span| {
                        (Source::File(index), (span.start, span.end))
                    }),
                );
            }
        }
        if declaration {
            for located in self.definition(host, target) {
                if !found.contains(&located) {
                    found.push(located);
                }
            }
        }
        found
    }

    /// The exact name segment at the cursor, including an explicit alias.
    #[must_use]
    pub fn reference_at(&self, offset: usize) -> Option<&resolve::Reference> {
        let offset = self.on_name(offset);
        self.resolved.references.iter().find(|reference| {
            reference.span.start <= offset && offset < reference.span.end
        })
    }

    /// Recorded name locations across the current document and its loaded modules.
    ///
    /// A record's type and constructor share a single declaration.
    /// For a name such as `lib.Light.answer` the recorded segments alone
    /// can omit the type or name a constructor. The editor's rename request
    /// reads the expression too and checks imports used by other scripts.
    ///
    /// ```
    /// use fipe_lsp::{actions::rename, analysis::Analysis, loader::Host};
    /// let host = Host::default();
    /// let text = "type Point { x: Integer }\np: Point = Point 4\n";
    /// let analysis = Analysis::new(text, None, &host, &|_| None);
    /// let (name, _) = rename::selected(&analysis, text.rfind("Point").unwrap()).unwrap();
    /// assert_eq!(analysis.rename_references(&host, &name).len(), 3);
    /// ```
    #[must_use]
    pub fn rename_references(
        &self,
        host: &Host,
        symbol: &Symbol,
    ) -> Vec<Located> {
        self.symbol_sites(host, symbol, self.rename_matching(host, symbol))
    }

    pub(crate) fn rename_matching(
        &self,
        host: &Host,
        symbol: &Symbol,
    ) -> Matching {
        let Symbol::Target(Target::Type { .. } | Target::Constructor { .. }) =
            symbol
        else {
            return Matching::Exact;
        };
        match symbol.origin() {
            Some(Origin::This) => rename::declared(&self.resolved, symbol),
            Some(Origin::File(stem)) => {
                self.file_index(stem).map_or(Matching::Exact, |index| {
                    rename::declared(&self.file_resolved(host, index), symbol)
                })
            }
            _ => Matching::Exact,
        }
    }

    pub(crate) fn symbol_sites(
        &self,
        host: &Host,
        symbol: &Symbol,
        matching: Matching,
    ) -> Vec<Located> {
        let mut found: Vec<_> =
            rename::matching_sites(&self.resolved, symbol, matching)
                .into_iter()
                .map(|span| (Source::This, span))
                .collect();
        let defined_in = match symbol.origin() {
            Some(Origin::File(key)) => self.file_index(key),
            _ => None,
        };
        for (index, _) in self
            .files
            .iter()
            .enumerate()
            .filter(|_| defined_in.is_some())
        {
            let local = if Some(index) == defined_in {
                symbol.with_origin(Origin::This)
            } else {
                symbol.clone()
            };
            let resolved = self.file_resolved(host, index);
            found.extend(
                rename::matching_sites(&resolved, &local, matching)
                    .into_iter()
                    .map(|span| (Source::File(index), span)),
            );
        }
        if let Symbol::Target(target) = symbol {
            for place in self.definition(host, target) {
                if !found.contains(&place) {
                    found.push(place);
                }
            }
        }
        found
    }

    /// The scheme of the binding whose name pattern spans `site`.
    pub(super) fn scheme_at(&self, site: (usize, usize)) -> Option<&Scheme> {
        self.typed.bindings().find_map(|(id, scheme)| {
            let ExprKind::Bind { pattern, .. } = &self.module.expr(id)?.kind
            else {
                return None;
            };
            let span = self.module.pattern(*pattern)?.span;
            ((span.start, span.end) == site).then_some(scheme)
        })
    }

    /// What hovering byte `offset` shows: a binding's scheme, an
    /// expression's inferred type, or a host or prelude declaration.
    #[must_use]
    pub fn hover(&self, host: &Host, offset: usize) -> Option<String> {
        self.hover_content(host, offset).map(Content::legacy)
    }

    pub(crate) fn hover_content(
        &self,
        host: &Host,
        offset: usize,
    ) -> Option<Content> {
        if self.documentation_link_at(offset).is_some() {
            if let Some(target @ Target::Module(_)) =
                self.targets_at(offset).first()
            {
                return self.module_hover(host, target);
            }
            let (source, (start, _)) =
                self.definitions_at(host, offset).into_iter().next()?;
            return self.content_at(host, &source, start);
        }
        if let Some(start) = self.item_name_at(offset) {
            return self.content_at(host, &Source::This, start);
        }
        let Some(node) = self.module.at(offset) else {
            return self.import_hover(host, offset);
        };
        let target = self
            .target_at(offset)
            .map(|(_, target)| target)
            .or_else(|| self.declaration_at(offset));
        let place = target.as_ref().and_then(|target| {
            (!matches!(target, Target::Members { .. }))
                .then(|| self.definition(host, target).into_iter().next())
                .flatten()
        });
        if let Some(target) = &target {
            if matches!(target, Target::Module(_)) {
                return self.module_hover(host, target);
            }
            if matches!(
                origin(target),
                Some(Origin::Commands | Origin::Host(_) | Origin::Prelude)
            ) {
                let (source, (start, _)) = place?;
                return self.content_at(host, &source, start);
            }
        }
        let word = Self::span(&self.module, node)
            .and_then(|(start, end)| self.text.get(start..end))
            .unwrap_or_default();
        let site = target.as_ref().and_then(|target| match target {
            Target::Local { site } => Some((site.start, site.end)),
            Target::Value {
                origin: Origin::This,
                ..
            } => self
                .resolved
                .site(target)
                .map(|span| (span.start, span.end)),
            _ => None,
        });
        let code = if let Some(scheme) =
            site.and_then(|site| self.scheme_at(site))
        {
            format!("{word}: {scheme}")
        } else {
            match node {
                Node::Pattern(id) => {
                    let span = Self::span(&self.module, node)?;
                    if let Some(scheme) = self.scheme_at(span) {
                        format!("{word}: {scheme}")
                    } else {
                        format!("{word}: {}", self.typed.pattern(id)?)
                    }
                }
                Node::Expr(id) => format!("{word}: {}", self.typed.expr(id)?),
                Node::Type(_) => {
                    let (source, (start, _)) = place?;
                    return self.content_at(host, &source, start);
                }
            }
        };
        Some(Content {
            code,
            doc: place.and_then(|(source, (start, _))| {
                self.documentation_at(host, &source, start)
            }),
        })
    }

    pub(super) fn source<'a>(
        &'a self,
        host: &'a Host,
        source: &Source,
    ) -> Option<(&'a Module, &'a str)> {
        match source {
            Source::This => Some((&self.module, &self.text)),
            Source::File(index) => self
                .files
                .get(*index)
                .map(|file| (&file.module, file.text.as_str())),
            Source::Host(name) => {
                let namespace = if name == "commands" {
                    host.declarations.commands.as_ref()?
                } else {
                    host.declarations.get_module(name)?
                };
                Some((&namespace.module, host.source(name)?.1))
            }
            Source::Prelude => Some((
                &host.declarations.prelude.module,
                decl::prelude_source(),
            )),
        }
    }

    pub(super) fn content_at(
        &self,
        host: &Host,
        source: &Source,
        start: usize,
    ) -> Option<Content> {
        let (_, text) = self.source(host, source)?;
        Some(Content {
            code: declaration_lines(text, start),
            doc: self.documentation_at(host, source, start),
        })
    }
}
