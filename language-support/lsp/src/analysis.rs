//! One document's stages, from its text to its check diagnostics, and
//! the queries the actions ask of them.

mod documentation;
mod queries;

use std::fmt::Write;
use std::path::{Path, PathBuf};

use fipe_analysis::analysis;
use fipe_ast::ast::{self, Module, Node};
use fipe_base::{
    error::{hst, Entry},
    token,
};
use fipe_lex::lex::lex;
use fipe_parse::parse::parse_partial;
use fipe_semantic::{
    decl,
    infer::infer_partial,
    resolve::{self, resolve_partial_at, Origin, Resolved, Target},
    typed::Typed,
};

use crate::hover::Content;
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

/// Shared findings also supply severity and related locations.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Primary {
    Shared(usize),
    Local(&'static Entry),
}

/// One wire presentation, including any additional shared diagnostics.
#[derive(Clone, Debug)]
pub(crate) struct RenderedDiagnostic {
    pub span: (usize, usize),
    pub message: String,
    pub primary: Primary,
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
    pub(crate) common: Vec<analysis::Diagnostic>,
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
        let (resolved, typed, common, input_error) = match snapshot {
            Ok(snapshot) => (
                snapshot.resolved,
                snapshot.typed,
                snapshot.diagnostics,
                None,
            ),
            Err(error) => {
                // Keep partial stages for queries even when the source map fails.
                let (resolved, _) = resolve_partial_at(
                    &module,
                    &host.declarations,
                    &pairs,
                    stem,
                );
                let (typed, _) = infer_partial(
                    &module,
                    &resolved,
                    &host.declarations,
                    &pairs,
                );
                (resolved, typed, Vec::new(), Some(error))
            }
        };
        let mut analysis = Self {
            path: path.map(Path::to_path_buf),
            text: String::from(text),
            module,
            files,
            pairs,
            resolved,
            typed,
            diagnostics: Vec::new(),
            common,
            rendered: Vec::new(),
            diagnostic_sources,
        };
        analysis.diagnostics = analysis.check(host, stem, input_error);
        analysis
    }

    /// The catalogue entry of each published diagnostic, by byte span:
    /// what a client sends back in a code action request.
    ///
    /// ```
    /// use fipe_base::error::res;
    /// use fipe_lsp::{analysis::Analysis, loader::Host};
    /// let analysis = Analysis::new("missing", None, &Host::default(), &|_| None);
    /// let entries = analysis.entries();
    /// assert_eq!(entries.len(), analysis.diagnostics.len());
    /// assert_eq!(entries[0].1, Some(&res::UNKNOWN_NAME));
    /// ```
    #[must_use]
    pub fn entries(&self) -> Vec<((usize, usize), Option<&'static Entry>)> {
        self.rendered
            .iter()
            .map(|rendered| {
                let entry = match rendered.primary {
                    Primary::Shared(index) => self.common[index].entry,
                    Primary::Local(entry) => entry,
                };
                (rendered.span, Some(entry))
            })
            .collect()
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    fn check(
        &mut self,
        host: &Host,
        stem: Option<&str>,
        input_error: Option<analysis::InputError>,
    ) -> Vec<((usize, usize), String)> {
        self.rendered.clear();
        let mut diagnostics = Vec::new();
        for error in &host.errors {
            let message = format!("host declarations: {error}");
            diagnostics.push(((0, 0), message.clone()));
            self.rendered.push(RenderedDiagnostic {
                span: (0, 0),
                message,
                primary: Primary::Local(&hst::CONFIGURATION),
                additional: Vec::new(),
            });
        }
        diagnostics.extend(self.read_diagnostics(stem));
        if let Some(error) = input_error {
            let message = error.to_string();
            diagnostics.push(((0, 0), message.clone()));
            self.rendered.push(RenderedDiagnostic {
                span: (0, 0),
                message,
                primary: Primary::Local(error.entry()),
                additional: Vec::new(),
            });
            return diagnostics;
        }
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
                    primary: Primary::Shared(common),
                    additional: Vec::new(),
                }),
                Source::File(index)
                    if Some(self.files[*index].stem.as_str()) == stem =>
                {
                    here.push(RenderedDiagnostic {
                        span,
                        message,
                        primary: Primary::Shared(common),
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
    #[deny(clippy::wildcard_enum_match_arm)]
    fn read_diagnostics(
        &mut self,
        stem: Option<&str>,
    ) -> Vec<((usize, usize), String)> {
        let mut diagnostics = Vec::new();
        for file in &self.files {
            if let Some(error) = &file.read_error {
                let span = resolve::imported_modules(&self.module)
                    .into_iter()
                    .find_map(|(root, span)| {
                        resolve::module_key(stem, &root)
                            .iter()
                            .any(|key| {
                                file.stem == *key
                                    || file.stem.starts_with(&format!("{key}."))
                            })
                            .then_some((span.start, span.end))
                    })
                    .unwrap_or((0, 0));
                let message = format!(
                    "{}: cannot read: {error}",
                    loader::visible_path(&file.path)
                );
                diagnostics.push((span, message.clone()));
                self.rendered.push(RenderedDiagnostic {
                    span,
                    message,
                    primary: Primary::Local(&hst::CONFIGURATION),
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
                    loader::visible_path(&file.path)
                } else {
                    format!("{}.fipe", file.stem)
                },
                diagnostic.message
            ),
            primary: Primary::Shared(common),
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
}

impl Analysis {
    /// The start of the declared name under byte `offset` in one of the
    /// document's items: a type, a constructor, a field, an impl member
    /// or a declaration, which are names, not nodes.
    #[must_use]
    pub fn item_name_at(&self, offset: usize) -> Option<usize> {
        let on = |name: &ast::Name| {
            name.span.start <= offset && offset <= name.span.end
        };
        for entry in &self.module.entries {
            let ast::Entry::Item(item) = entry else {
                continue;
            };
            let mut names: Vec<&ast::Name> = Vec::new();
            match &item.kind {
                ast::ItemKind::Type { name, members, .. } => {
                    names.push(name);
                    for member in members.iter().flatten() {
                        match member {
                            ast::Member::Field(field) => {
                                names.push(&field.name);
                            }
                            ast::Member::Constructor {
                                name, fields, ..
                            } => {
                                names.push(name);
                                names.extend(fields.iter().map(|f| &f.name));
                            }
                        }
                    }
                }
                ast::ItemKind::Impl { members, .. } => {
                    for member in members {
                        if let ast::ImplMember::Named { name, .. } = member {
                            names.push(name);
                        }
                    }
                }
                ast::ItemKind::Declare { name, .. } => names.push(name),
                ast::ItemKind::Use { .. } => {}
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
            decl::prelude_source(),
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
) -> Option<token::Span> {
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
) -> Option<(&'a decl::Namespace, Source)> {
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
        matches!(token.kind, token::Kind::Name(_))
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
    use ast::{Entry, ItemKind};
    let mut spans = Vec::new();
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        match &item.kind {
            ItemKind::Type {
                name,
                members: Some(members),
                ..
            } if name.segments.last().is_some_and(|last| last == ty) => {
                type_member_spans(members, member, &mut spans);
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
                impl_member_spans(members, member, &mut spans);
            }
            _ => {}
        }
    }
    spans
}

fn type_member_spans(
    members: &[ast::Member],
    member: &str,
    spans: &mut Vec<(usize, usize)>,
) {
    for declared in members {
        let name = match declared {
            ast::Member::Field(field) => &field.name,
            ast::Member::Constructor { name, .. } => name,
        };
        if name.segments == [member] {
            spans.push((name.span.start, name.span.end));
        }
    }
}

fn impl_member_spans(
    members: &[ast::ImplMember],
    member: &str,
    spans: &mut Vec<(usize, usize)>,
) {
    for declared in members {
        let ast::ImplMember::Named { name, .. } = declared else {
            continue;
        };
        if name.segments == [member] {
            spans.push((name.span.start, name.span.end));
        }
    }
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
) -> (
    Result<analysis::Snapshot, analysis::InputError>,
    Vec<Source>,
) {
    use analysis::{Options, Sources};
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
    texts.push(decl::prelude_source());
    places.push(Source::Prelude);
    let sources = Sources {
        texts: &texts,
        current: 0,
        origins: &origins,
        current_file: stem,
    };
    let snapshot = analysis::analyze(
        module,
        &host.declarations,
        pairs,
        sources,
        Options::default(),
    );
    (snapshot, places)
}
