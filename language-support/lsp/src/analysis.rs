//! One document's stages, from its text to its check diagnostics, and
//! the queries the actions ask of them.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use fipe::ast::{ExprKind, Module, Node};
use fipe::infer::infer_partial;
use fipe::lex::lex;
use fipe::parse::parse_partial;
use fipe::resolve::{resolve_partial_at, Origin, Resolved, Target};
use fipe::typed::Typed;
use fipe::types::Scheme;

use crate::hover::{Content, Documentation};
use crate::loader::{self, File, Host};

/// Where a span lies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The document itself.
    This,
    /// A file module the document uses, by index into `files`.
    File(usize),
    /// A host declaration file, by namespace.
    Host(String),
    /// The prelude, which has no file.
    Prelude,
}

/// A located span.
pub type Located = (Source, (usize, usize));

/// One wire presentation, explicitly associated with its shared diagnostic.
#[derive(Clone, Debug)]
pub(crate) struct RenderedDiagnostic {
    pub span: (usize, usize),
    pub message: String,
    pub common: Option<usize>,
    pub additional: Vec<usize>,
}

/// A document analysed against the host and the files it uses.
pub struct Analysis {
    pub(crate) path: Option<PathBuf>,
    pub text: String,
    pub module: Module,
    pub files: Vec<File>,
    /// `files` as the crate takes them.
    pairs: Vec<(String, Module)>,
    pub resolved: Resolved,
    pub typed: Typed,
    /// Each diagnostic of the document, by byte span.
    pub diagnostics: Vec<((usize, usize), String)>,
    pub(crate) common: Vec<fipe::analysis::Diagnostic>,
    pub(crate) rendered: Vec<RenderedDiagnostic>,
    pub(crate) diagnostic_sources: Vec<Source>,
}

impl Analysis {
    /// Analyse `text`, read from `path` when it has one: its file
    /// modules are looked up beside it, through `open` first.
    #[must_use]
    pub fn new(
        text: &str,
        path: Option<&Path>,
        host: &Host,
        open: &dyn Fn(&Path) -> Option<String>,
    ) -> Self {
        let module = parse_partial(lex(text));
        let files = path.map_or_else(Vec::new, |path| {
            loader::files(path, &module, &host.declarations, open)
        });
        let pairs: Vec<(String, Module)> = files
            .iter()
            .map(|file| (file.stem.clone(), file.module.clone()))
            .collect();
        let stem = path
            .and_then(Path::file_stem)
            .and_then(|stem| stem.to_str());
        let (snapshot, diagnostic_sources) =
            snapshot(&module, text, &files, &pairs, host, stem);
        let mut analysis = Self {
            path: path.map(Path::to_path_buf),
            text: String::from(text),
            module,
            files,
            pairs,
            resolved: snapshot.resolved,
            typed: snapshot.typed,
            diagnostics: Vec::new(),
            common: snapshot.diagnostics,
            rendered: Vec::new(),
            diagnostic_sources,
        };
        let stem = path
            .and_then(Path::file_stem)
            .and_then(|stem| stem.to_str());
        analysis.diagnostics = analysis.check(host, stem);
        analysis
    }

    fn check(
        &mut self,
        host: &Host,
        stem: Option<&str>,
    ) -> Vec<((usize, usize), String)> {
        self.rendered.clear();
        let mut diagnostics = Vec::new();
        for error in &host.errors {
            let message = format!("host declarations: {error}");
            diagnostics.push(((0, 0), message.clone()));
            self.rendered.push(RenderedDiagnostic {
                span: (0, 0),
                message,
                common: None,
                additional: Vec::new(),
            });
        }
        diagnostics.extend(self.read_diagnostics(stem));
        let mut here = Vec::new();
        let mut files: Vec<(usize, RenderedDiagnostic)> = Vec::new();
        for (common, diagnostic) in self.common.iter().enumerate() {
            let span =
                (diagnostic.location.span.start, diagnostic.location.span.end);
            let message = diagnostic.message.clone();
            match &self.diagnostic_sources[diagnostic.location.source] {
                Source::This => here.push(RenderedDiagnostic {
                    span,
                    message,
                    common: Some(common),
                    additional: Vec::new(),
                }),
                Source::File(index)
                    if Some(self.files[*index].stem.as_str()) == stem =>
                {
                    here.push(RenderedDiagnostic {
                        span,
                        message,
                        common: Some(common),
                        additional: Vec::new(),
                    });
                }
                Source::File(index) => {
                    if let Some((_, rendered)) =
                        files.iter_mut().find(|(file, _)| file == index)
                    {
                        rendered.additional.push(common);
                    } else {
                        files.push((
                            *index,
                            self.imported_diagnostic(*index, common),
                        ));
                    }
                }
                Source::Host(_) | Source::Prelude => {}
            }
        }
        // Preserve the legacy per-file summary and cascade presentation.
        here.retain(|rendered| {
            let said = self
                .text
                .get(rendered.span.0..rendered.span.1)
                .unwrap_or_default();
            !files.iter().any(|(file, _)| {
                let stem = &self.files[*file].stem;
                said == stem || said.starts_with(&format!("{stem}."))
            })
        });
        diagnostics.extend(
            here.iter()
                .map(|rendered| (rendered.span, rendered.message.clone())),
        );
        self.rendered.extend(here);
        for (_, mut rendered) in files {
            match rendered.additional.len() {
                0 => {}
                1 => rendered.message.push_str(" (and 1 more)"),
                more => {
                    let _ = write!(rendered.message, " (and {more} more)");
                }
            }
            diagnostics.push((rendered.span, rendered.message.clone()));
            self.rendered.push(rendered);
        }
        diagnostics
    }

    /// Read failures belong to the selected import, without trying another file.
    fn read_diagnostics(
        &mut self,
        stem: Option<&str>,
    ) -> Vec<((usize, usize), String)> {
        let mut diagnostics = Vec::new();
        for file in &self.files {
            if let Some(error) = &file.read_error {
                let span = fipe::resolve::imported_modules(&self.module)
                    .into_iter()
                    .find_map(|(root, span)| {
                        fipe::resolve::module_key(stem, &root)
                            .iter()
                            .any(|key| {
                                file.stem == *key
                                    || file.stem.starts_with(&format!("{key}."))
                            })
                            .then_some((span.start, span.end))
                    })
                    .unwrap_or((0, 0));
                let message =
                    format!("{}: cannot read: {error}", file.path.display());
                diagnostics.push((span, message.clone()));
                self.rendered.push(RenderedDiagnostic {
                    span,
                    message,
                    common: None,
                    additional: Vec::new(),
                });
            }
        }
        diagnostics
    }

    fn imported_diagnostic(
        &self,
        file: usize,
        common: usize,
    ) -> RenderedDiagnostic {
        let diagnostic = &self.common[common];
        let at = diagnostic
            .related
            .iter()
            .find(|related| related.location.source == 0)
            .map_or((0, 0), |related| {
                (related.location.span.start, related.location.span.end)
            });
        let file = &self.files[file];
        let line = file.text[..diagnostic.location.span.start]
            .matches('\n')
            .count()
            + 1;
        RenderedDiagnostic {
            span: at,
            message: format!(
                "in {}, line {line}: {}",
                if file.stem.contains('.') {
                    file.path.display().to_string()
                } else {
                    format!("{}.fipe", file.stem)
                },
                diagnostic.message
            ),
            common: Some(common),
            additional: Vec::new(),
        }
    }

    /// The span of a node of `module`.
    #[must_use]
    pub fn span(module: &Module, node: Node) -> Option<(usize, usize)> {
        let span = match node {
            Node::Expr(id) => module.expr(id)?.span,
            Node::Pattern(id) => module.pattern(id)?.span,
            Node::Type(id) => module.ty(id)?.span,
        };
        Some((span.start, span.end))
    }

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
    ) -> Option<&fipe::resolve::DocumentationLink> {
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
        let within = |span: fipe::token::Span| {
            span.start <= offset && offset <= span.end
        };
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
            let fipe::ast::Entry::Item(item) = entry else {
                continue;
            };
            let fipe::ast::ItemKind::Type {
                name,
                members: Some(members),
                ..
            } = &item.kind
            else {
                continue;
            };
            for member in members {
                if let fipe::ast::Member::Constructor { name: built, .. } =
                    member
                {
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
        let at =
            |span: fipe::token::Span| span.start <= start && end <= span.end;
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
            fipe::ast::PatternKind::Name(name)
            | fipe::ast::PatternKind::Default { name, .. } => {
                Some(Target::Local { site: name.span })
            }
            _ => None,
        }
    }

    fn file_index(&self, stem: &str) -> Option<usize> {
        self.files.iter().position(|file| file.stem == stem)
    }

    /// The resolution of file module `index`, as a used module.
    fn file_resolved(&self, host: &Host, index: usize) -> Resolved {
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

    fn documentation_destination(
        &self,
        owner: &Source,
        (origin, span): &(Origin, fipe::token::Span),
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
                    Source::Prelude => fipe::decl::prelude_source(),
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
    pub fn reference_at(
        &self,
        offset: usize,
    ) -> Option<&fipe::resolve::Reference> {
        let offset = self.on_name(offset);
        self.resolved.references.iter().find(|reference| {
            reference.span.start <= offset && offset < reference.span.end
        })
    }

    /// Rename locations across the current document and its loaded modules.
    #[must_use]
    pub fn rename_references(
        &self,
        host: &Host,
        symbol: &crate::actions::rename::Symbol,
    ) -> Vec<Located> {
        use crate::actions::rename::{self, Symbol};
        let mut found: Vec<_> = rename::sites(&self.resolved, symbol)
            .into_iter()
            .map(|span| (Source::This, span))
            .collect();
        let defined_in = match symbol {
            Symbol::Target(target) => origin(target).and_then(|origin| {
                if let Origin::File(key) = origin {
                    self.file_index(key)
                } else {
                    None
                }
            }),
            Symbol::Alias(alias) => {
                if let Origin::File(key) = &alias.origin {
                    self.file_index(key)
                } else {
                    None
                }
            }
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
                rename::sites(&resolved, &local)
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
    fn scheme_at(&self, site: (usize, usize)) -> Option<&Scheme> {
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

    fn source<'a>(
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
                fipe::decl::prelude_source(),
            )),
        }
    }

    fn content_at(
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

    pub(crate) fn documentation_at(
        &self,
        host: &Host,
        source: &Source,
        start: usize,
    ) -> Option<Documentation> {
        let (module, _) = self.source(host, source)?;
        let blocks: Vec<_> = module
            .logical_documentation_blocks()
            .into_iter()
            .filter(|block| {
                block
                    .name
                    .is_some_and(|name| (name.start..name.end).contains(&start))
                    || block
                        .parameter
                        .as_ref()
                        .and_then(|parameter| parameter.pattern)
                        .and_then(|pattern| module.pattern(pattern))
                        .is_some_and(|pattern| {
                            (pattern.span.start..pattern.span.end)
                                .contains(&start)
                        })
            })
            .collect();
        if blocks.is_empty() {
            return None;
        }
        let mut result = Documentation {
            source: source.clone(),
            text: String::new(),
            links: Vec::new(),
            parameters: Vec::new(),
        };
        for block in blocks {
            let mut body = self.documentation(host, source, &block.text)?;
            if let Some(parameter) = block.parameter {
                if let Some(name) = parameter.name.or(parameter.label) {
                    body = body.labeled(&name);
                    result.parameters.push((
                        parameter.slot,
                        name,
                        body.clone(),
                    ));
                }
            }
            result.append(&body);
        }
        Some(result)
    }

    fn documentation_resolved<'a>(
        &'a self,
        host: &Host,
        source: &Source,
        module: &Module,
    ) -> std::borrow::Cow<'a, Resolved> {
        use std::borrow::Cow;
        match source {
            Source::This => Cow::Borrowed(&self.resolved),
            Source::File(index) => Cow::Owned(self.file_resolved(host, *index)),
            Source::Host(name) => Cow::Owned(
                fipe::resolve::resolve_declared_source(
                    module,
                    &host.declarations,
                    &if name == "commands" {
                        Origin::Commands
                    } else {
                        Origin::Host(name.clone())
                    },
                )
                .0,
            ),
            Source::Prelude => Cow::Owned(
                fipe::resolve::resolve_declared_source(
                    module,
                    &host.declarations,
                    &Origin::Prelude,
                )
                .0,
            ),
        }
    }

    fn typed_documentation(
        &self,
        host: &Host,
        source: &Source,
        module: &Module,
        resolved: &Resolved,
    ) -> Vec<fipe::typed::DocumentationLink> {
        match source {
            Source::This => self.typed.documentation.clone(),
            Source::File(_) => {
                infer_partial(module, resolved, &host.declarations, &self.pairs)
                    .0
                    .documentation
            }
            Source::Host(name) => fipe::infer::infer_declared_documentation(
                &host.declarations,
                &if name == "commands" {
                    Origin::Commands
                } else {
                    Origin::Host(name.clone())
                },
            ),
            Source::Prelude => fipe::infer::infer_declared_documentation(
                &host.declarations,
                &Origin::Prelude,
            ),
        }
    }

    fn documentation(
        &self,
        host: &Host,
        source: &Source,
        text: &fipe::documentation::Text,
    ) -> Option<Documentation> {
        let (module, _) = self.source(host, source)?;
        let resolved = self.documentation_resolved(host, source, module);
        let typed_links =
            self.typed_documentation(host, source, module, &resolved);
        let mut links: Vec<_> = resolved
            .documentation_links
            .iter()
            .filter_map(|link| {
                let span = fipe::token::Span {
                    start: text.text_offset(link.span.start)?,
                    end: text.text_offset(link.span.end)?,
                };
                if !link.errors.is_empty() {
                    return None;
                }
                let target = link.target.as_ref()?;
                let place = match target {
                    Target::Local { site } => {
                        Some((source.clone(), (site.start, site.end)))
                    }
                    Target::TypeMember { ty, member }
                        if matches!(
                            ty.as_ref(),
                            Target::Type {
                                origin: Origin::This,
                                ..
                            }
                        ) =>
                    {
                        let Target::Type { name, .. } = ty.as_ref() else {
                            return None;
                        };
                        let (_, source_text) = self.source(host, source)?;
                        member_spans(module, source_text, name, member)
                            .into_iter()
                            .next()
                            .map(|span| (source.clone(), span))
                    }
                    Target::Value {
                        origin: Origin::This,
                        ..
                    }
                    | Target::Type {
                        origin: Origin::This,
                        ..
                    }
                    | Target::Constructor {
                        origin: Origin::This,
                        ..
                    } => resolved
                        .site(target)
                        .or_else(|| export_site(&resolved, target))
                        .map(|span| (source.clone(), (span.start, span.end))),
                    Target::Module(Origin::This) => {
                        Some((source.clone(), (0, 0)))
                    }
                    Target::Members { .. } => typed_links
                        .iter()
                        .find(|checked| {
                            checked.span == link.span
                                && checked.issues.is_empty()
                        })
                        .and_then(|checked| checked.members.last())
                        .and_then(|member| member.destination.as_ref())
                        .and_then(|destination| {
                            self.documentation_destination(source, destination)
                        }),
                    _ => self.definition(host, target).into_iter().next(),
                }?;
                Some((span, place))
            })
            .collect();
        links.sort_by_key(|(span, _)| span.start);
        Some(Documentation {
            source: source.clone(),
            text: text.text.clone(),
            links,
            parameters: Vec::new(),
        })
    }
}

impl Analysis {
    /// The start of the declared name under byte `offset` in one of the
    /// document's items: a type, a constructor, a field, an impl member
    /// or a declaration, which are names, not nodes.
    #[must_use]
    pub fn item_name_at(&self, offset: usize) -> Option<usize> {
        let on = |name: &fipe::ast::Name| {
            name.span.start <= offset && offset <= name.span.end
        };
        for entry in &self.module.entries {
            let fipe::ast::Entry::Item(item) = entry else {
                continue;
            };
            let mut names: Vec<&fipe::ast::Name> = Vec::new();
            match &item.kind {
                fipe::ast::ItemKind::Type { name, members, .. } => {
                    names.push(name);
                    for member in members.iter().flatten() {
                        match member {
                            fipe::ast::Member::Field(field) => {
                                names.push(&field.name);
                            }
                            fipe::ast::Member::Constructor {
                                name,
                                fields,
                                ..
                            } => {
                                names.push(name);
                                names.extend(fields.iter().map(|f| &f.name));
                            }
                        }
                    }
                }
                fipe::ast::ItemKind::Impl { members, .. } => {
                    for member in members {
                        if let fipe::ast::ImplMember::Named { name, .. } =
                            member
                        {
                            names.push(name);
                        }
                    }
                }
                fipe::ast::ItemKind::Declare { name, .. } => names.push(name),
                fipe::ast::ItemKind::Use { .. } => {}
            }
            if let Some(name) = names.into_iter().find(|name| on(name)) {
                return Some(name.span.start);
            }
        }
        None
    }

    /// The name of the type of a member chain's head, from its typing.
    fn head_type(&self, head: &Target) -> Option<String> {
        let shown = match head {
            // A top-level binding is a local of its own module, typed by
            // its scheme; a lexical one by its pattern.
            Target::Local { site } => {
                match self.scheme_at((site.start, site.end)) {
                    Some(scheme) => scheme.to_string(),
                    None => match self.module.at(site.start)? {
                        Node::Pattern(id) => {
                            self.typed.pattern(id)?.to_string()
                        }
                        _ => return None,
                    },
                }
            }
            Target::Value {
                origin: Origin::This,
                ..
            } => {
                let site = self.resolved.site(head)?;
                self.scheme_at((site.start, site.end))?.to_string()
            }
            _ => return None,
        };
        let name = type_head(&shown);
        (!name.is_empty()).then_some(name)
    }

    /// Where the type named `ty` declares `member`, as a field, a
    /// constructor or an impl member, in the document, its file
    /// modules, the host's declaration files and the prelude.
    #[must_use]
    pub fn member_sites(
        &self,
        host: &Host,
        ty: &str,
        member: &str,
    ) -> Vec<Located> {
        let mut found = Vec::new();
        let mut search = |module: &Module, text: &str, source: Source| {
            for span in member_spans(module, text, ty, member) {
                found.push((source.clone(), span));
            }
        };
        search(&self.module, &self.text, Source::This);
        for (index, file) in self.files.iter().enumerate() {
            search(&file.module, &file.text, Source::File(index));
        }
        for (namespace, _, text) in &host.sources {
            let declared = if namespace == "commands" {
                host.declarations.commands.as_ref()
            } else {
                host.declarations.get_module(namespace)
            };
            if let Some(declared) = declared {
                search(&declared.module, text, Source::Host(namespace.clone()));
            }
        }
        search(
            &host.declarations.prelude.module,
            fipe::decl::prelude_source(),
            Source::Prelude,
        );
        found
    }

    /// A module's own documentation, never an importer's adjacent prose.
    fn module_hover(&self, host: &Host, target: &Target) -> Option<Content> {
        let (source, code) = match target {
            Target::Module(Origin::File(stem)) => {
                let index = self.file_index(stem)?;
                (
                    Source::File(index),
                    format!(
                        "module {stem}: {}",
                        if stem.contains('.') {
                            self.files[index].path.display().to_string()
                        } else {
                            format!("{stem}.fipe")
                        }
                    ),
                )
            }
            Target::Module(Origin::Host(name)) => {
                (Source::Host(name.clone()), format!("host module {name}"))
            }
            _ => return None,
        };
        let doc = self
            .source(host, &source)
            .and_then(|(module, _)| module.doc.as_ref())
            .and_then(|doc| self.documentation(host, &source, doc));
        Some(Content { code, doc })
    }

    /// What hovering a `use` segment shows: its actual module or declaration.
    fn import_hover(&self, host: &Host, offset: usize) -> Option<Content> {
        let target = self.import_at(offset)?.into_iter().next()?;
        if matches!(target, Target::Module(_)) {
            return self.module_hover(host, &target);
        }
        let (source, (start, _)) =
            self.definition(host, &target).into_iter().next()?;
        self.content_at(host, &source, start)
    }
}

/// The spans in `resolved`'s `use` items that name `target`: a module's
/// segment, or an imported name's.
#[must_use]
pub fn import_spans(
    resolved: &Resolved,
    target: &Target,
) -> Vec<(usize, usize)> {
    resolved
        .imports
        .iter()
        .filter_map(|import| {
            let span = match target {
                Target::Module(module) => {
                    (import.module == *module).then_some(import.module_span)
                }
                _ => import
                    .targets
                    .contains(target)
                    .then_some(import.name_span)
                    .flatten(),
            }?;
            Some((span.start, span.end))
        })
        .collect()
}

/// The site of the export of `resolved` that names `target`.
#[must_use]
pub fn export_site(
    resolved: &Resolved,
    target: &Target,
) -> Option<fipe::token::Span> {
    resolved
        .exports
        .iter()
        .find(|export| export.target == *target)
        .map(|export| export.span)
}

/// The origin of a declared target.
const fn origin(target: &Target) -> Option<&Origin> {
    match target {
        Target::Value { origin, .. }
        | Target::Constructor { origin, .. }
        | Target::Type { origin, .. } => Some(origin),
        _ => None,
    }
}

/// `target` with its origin replaced.
#[must_use]
pub fn with_origin(target: &Target, origin: Origin) -> Target {
    match target {
        Target::Value { name, .. } => Target::Value {
            origin,
            name: name.clone(),
        },
        Target::Constructor { ty, name, .. } => Target::Constructor {
            origin,
            ty: ty.clone(),
            name: name.clone(),
        },
        Target::Type { name, .. } => Target::Type {
            origin,
            name: name.clone(),
        },
        other => other.clone(),
    }
}

/// The namespace of a host or prelude origin, and where it lies.
fn namespace<'a>(
    host: &'a Host,
    origin: &Origin,
) -> Option<(&'a fipe::decl::Namespace, Source)> {
    let declarations = &host.declarations;
    match origin {
        Origin::Prelude => Some((&declarations.prelude, Source::Prelude)),
        Origin::Commands => declarations
            .commands
            .as_ref()
            .map(|commands| (commands, Source::Host(String::from("commands")))),
        Origin::Host(name) => declarations
            .get_module(name)
            .map(|module| (module, Source::Host(name.clone()))),
        _ => None,
    }
}

/// The declaration of a host or prelude target.
fn declared(
    host: &Host,
    origin: &Origin,
    target: &Target,
) -> Option<(Source, (usize, usize))> {
    let (namespace, source) = namespace(host, origin)?;
    let found = match target {
        Target::Type { name, .. } => namespace.ty(name),
        Target::Value { name, .. } | Target::Constructor { name, .. } => {
            namespace.value(name).or_else(|| namespace.ty(name))
        }
        _ => None,
    }?;
    Some((source, (found.span.start, found.span.end)))
}

/// The declaration line and lines continued by a trailing type arrow.
fn declaration_lines(text: &str, start: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() || !text.is_char_boundary(start) || start > text.len() {
        return String::new();
    }
    let line = text[..start].matches('\n').count();
    let mut last = line;
    while last + 1 < lines.len() && lines[last].trim_end().ends_with("->") {
        last += 1;
    }
    lines
        .get(line..=last.min(lines.len().saturating_sub(1)))
        .unwrap_or_default()
        .join("\n")
}

/// The span of the name segment of `text` under byte `offset`, by the
/// crate's tokens: a dotted name's segment, or the whole name. A
/// position at a name's end is on it.
#[must_use]
pub fn name_at(text: &str, offset: usize) -> Option<(usize, usize)> {
    let lexed = lex(text);
    let token = lexed.tokens.iter().find(|token| {
        matches!(token.kind, fipe::token::Kind::Name(_))
            && token.span.start <= offset
            && offset <= token.span.end
    })?;
    let (start, end) = (token.span.start, token.span.end);
    let mut at = start;
    for segment in text.get(start..end)?.split('.') {
        let segment_end = at + segment.len();
        if at <= offset && offset <= segment_end {
            return Some((at, segment_end));
        }
        at = segment_end + 1;
    }
    Some((start, end))
}

/// The spans of the names of `member` that the type named `ty` declares
/// in `module`, whose text is `text`.
fn member_spans(
    module: &Module,
    text: &str,
    ty: &str,
    member: &str,
) -> Vec<(usize, usize)> {
    use fipe::ast::{Entry, ImplMember, ItemKind, Member};
    let named = |name: &fipe::ast::Name| name.segments == [member];
    let mut spans = Vec::new();
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        match &item.kind {
            ItemKind::Type {
                name,
                members: Some(members),
                ..
            } if name.segments.last().is_some_and(|last| last == ty) => {
                for declared in members {
                    let name = match declared {
                        Member::Field(field) => &field.name,
                        Member::Constructor { name, .. } => name,
                    };
                    if named(name) {
                        spans.push((name.span.start, name.span.end));
                    }
                }
            }
            ItemKind::Impl {
                target, members, ..
            } => {
                let written = module
                    .ty(*target)
                    .and_then(|t| text.get(t.span.start..t.span.end))
                    .unwrap_or_default();
                if target_head(written) != ty {
                    continue;
                }
                for declared in members {
                    if let ImplMember::Named { name, .. } = declared {
                        if named(name) {
                            spans.push((name.span.start, name.span.end));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    spans
}

/// The name heading a printed type, past its limits.
///
/// `Literal a => Vec<a>` is `Vec`; `[]` for an array, whose impls are written on
/// `[T; n]`; empty for a tuple (`a * b`), a function or a variable's
/// punctuation.
#[must_use]
pub fn type_head(shown: &str) -> String {
    let shown = shown.rsplit("=>").next().unwrap_or_default().trim();
    let mut depth = 0usize;
    for (at, c) in shown.char_indices() {
        match c {
            '(' | '[' | '<' => depth += 1,
            ')' | ']' | '>' => depth = depth.saturating_sub(1),
            _ if depth == 0
                && (shown[at..].starts_with(" * ")
                    || shown[at..].starts_with(" -> ")) =>
            {
                return String::new();
            }
            _ => {}
        }
    }
    if shown.starts_with('[') {
        return String::from("[]");
    }
    shown
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.')
        .collect()
}

/// The head of an impl's written target, as [`type_head`] names it.
#[must_use]
pub fn target_head(written: &str) -> &str {
    if written.trim_start().starts_with('[') {
        "[]"
    } else {
        written.split(['<', ' ']).next().unwrap_or_default().trim()
    }
}

/// Build one shared diagnostic snapshot after the loader has prepared files.
fn snapshot(
    module: &Module,
    text: &str,
    files: &[File],
    pairs: &[(String, Module)],
    host: &Host,
    stem: Option<&str>,
) -> (fipe::analysis::Snapshot, Vec<Source>) {
    use fipe::analysis::{Diagnostic, Location, Options, Severity, Sources};
    let mut texts = vec![text];
    let mut places = vec![Source::This];
    let mut origins = Vec::new();
    for (index, file) in files.iter().enumerate() {
        origins.push((Origin::File(file.stem.clone()), texts.len()));
        texts.push(file.text.as_str());
        places.push(Source::File(index));
    }
    for (name, _, source) in &host.sources {
        let origin = if name == "commands" {
            Origin::Commands
        } else {
            Origin::Host(name.clone())
        };
        origins.push((origin, texts.len()));
        texts.push(source.as_str());
        places.push(Source::Host(name.clone()));
    }
    origins.push((Origin::Prelude, texts.len()));
    texts.push(fipe::decl::prelude_source());
    places.push(Source::Prelude);
    let sources = Sources {
        texts: &texts,
        current: 0,
        origins: &origins,
        current_file: stem,
    };
    let snapshot = fipe::analysis::analyze(
        module,
        &host.declarations,
        pairs,
        sources,
        Options::default(),
    )
    .unwrap_or_else(|error| {
        // A source-catalog failure is visible, never an empty successful check.
        let (resolved, _) =
            resolve_partial_at(module, &host.declarations, pairs, stem);
        let (typed, _) =
            infer_partial(module, &resolved, &host.declarations, pairs);
        fipe::analysis::Snapshot {
            resolved,
            typed,
            diagnostics: vec![Diagnostic {
                location: Location {
                    source: 0,
                    span: fipe::token::Span::default(),
                },
                severity: Severity::Error,
                code: "analysis.input",
                message: error.to_string(),
                related: Vec::new(),
            }],
        }
    });
    (snapshot, places)
}
