//! Diagnostics and answers to document and workspace queries.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use fipe_base::error::{self, cli};
use lsp_types::{
    CodeActionParams, Diagnostic, DiagnosticSeverity, Hover, HoverContents,
    InlayHintParams, Location, MarkupContent, MarkupKind,
    TextDocumentPositionParams, Uri,
};
use serde_json::{json, Value};

use super::{
    actions, analysis, decl, diagnostic, format, labelled, origin, position,
    prelude_file, publish, resolve, shared, uri, Analysis, Answer, Origin,
    Server, Source,
};
use crate::actions::{code, hints, rename, signature, symbols};
use crate::analysis::{Located, Primary};

impl Server {
    /// The diagnostics of open document `uri`, as a notification.
    pub(super) fn diagnose(&self, uri: &str) -> Option<Value> {
        let analysis = self.analyse(uri)?;
        let mut diagnostics: Vec<Diagnostic> = analysis
            .rendered
            .iter()
            .map(|rendered| self.analysis_diagnostic(&analysis, uri, rendered))
            .collect();
        if let Some((entry, detail)) = self
            .reload_error
            .as_ref()
            .and_then(|failure| failure.error.notice())
        {
            let message = format!("declaration file reload failed; using last accepted declaration file metadata: {detail}");
            diagnostics.push(diagnostic(entry, message));
        }
        publish(uri, diagnostics)
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub(super) fn analysis_diagnostic(
        &self,
        analysis: &Analysis,
        uri: &str,
        rendered: &analysis::RenderedDiagnostic,
    ) -> Diagnostic {
        use fipe_analysis::analysis::Severity;
        let span = rendered.span;
        let matches = |location: &fipe_analysis::analysis::Location| {
            location.source == 0
                && (location.span.start, location.span.end) == span
        };
        let (common, entry) = match rendered.primary {
            Primary::Shared(index) => {
                let diagnostic = &analysis.common[index];
                (Some(diagnostic), diagnostic.entry)
            }
            Primary::Local(entry) => (None, entry),
        };
        let severity = common.map_or(DiagnosticSeverity::ERROR, |diagnostic| {
            match diagnostic.severity {
                Severity::Error => DiagnosticSeverity::ERROR,
                Severity::Warning => DiagnosticSeverity::WARNING,
                Severity::Information => DiagnosticSeverity::INFORMATION,
                Severity::Hint => DiagnosticSeverity::HINT,
            }
        });
        let mut related = Vec::new();
        if let Ok(document) = uri.parse::<Uri>() {
            let mut add = |location: &fipe_analysis::analysis::Location,
                           message: &str| {
                let source =
                    analysis.diagnostic_sources.get(location.source)?;
                let location = self.location(
                    analysis,
                    &document,
                    &(source.clone(), (location.span.start, location.span.end)),
                )?;
                let item = lsp_types::DiagnosticRelatedInformation {
                    location,
                    message: message.to_owned(),
                };
                if !related.contains(&item) {
                    related.push(item);
                }
                Some(())
            };
            let additional = rendered
                .additional
                .iter()
                .map(|&index| &analysis.common[index]);
            for item in common.into_iter().chain(additional) {
                if !matches(&item.location) {
                    let _ = add(&item.location, &item.message);
                }
                for item in &item.related {
                    let _ = add(&item.location, &item.message);
                }
            }
        }
        Diagnostic {
            range: position::range(&analysis.text, span, self.encoding),
            severity: Some(severity),
            related_information: (!related.is_empty()).then_some(related),
            ..diagnostic(entry, rendered.message.clone())
        }
    }

    /// The analysis of an open document, made once per change.
    pub(super) fn analyse(&self, uri: &str) -> Option<Rc<Analysis>> {
        if self.selected_declaration_file(uri).is_some() {
            return None;
        }
        if let Some(kept) = self.analyses.borrow().get(uri) {
            return Some(Rc::clone(kept));
        }
        let text = self.documents.get(uri)?;
        let path = uri.parse::<Uri>().ok().and_then(|uri| uri::path(&uri));
        let open =
            |path: &Path| self.documents.get(uri::of(path).as_str()).cloned();
        let analysis =
            Rc::new(Analysis::new(text, path.as_deref(), &self.host, &open));
        self.analyses
            .borrow_mut()
            .insert(String::from(uri), Rc::clone(&analysis));
        Some(analysis)
    }

    /// The analysis and byte offset of a position, for a request about
    /// the name there: a position just after a name is on it, as an
    /// editor's cursor at a word's end is.
    pub(super) fn at(
        &self,
        position: &TextDocumentPositionParams,
    ) -> Option<(Rc<Analysis>, usize)> {
        let analysis = self.analyse(position.text_document.uri.as_str())?;
        let offset =
            position::offset(&analysis.text, position.position, self.encoding);
        let offset = analysis.on_name(offset);
        Some((analysis, offset))
    }

    /// The analysis and byte offset of a position, unadjusted.
    fn at_exactly(
        &self,
        position: &TextDocumentPositionParams,
    ) -> Option<(Rc<Analysis>, usize)> {
        let analysis = self.analyse(position.text_document.uri.as_str())?;
        let offset =
            position::offset(&analysis.text, position.position, self.encoding);
        Some((analysis, offset))
    }

    /// The URI and text of a source the analysis of `document` names.
    pub(super) fn place<'a>(
        &'a self,
        analysis: &'a Analysis,
        document: &Uri,
        source: &Source,
    ) -> Option<(Uri, &'a str)> {
        match source {
            Source::This => Some((document.clone(), analysis.text.as_str())),
            Source::File(index) => {
                let file = analysis.files.get(*index)?;
                Some((uri::of(&file.path), file.text.as_str()))
            }
            Source::Host(name) => {
                let (path, text) = self.host.source(name)?;
                if let Some(selected) = self
                    .declaration_files
                    .iter()
                    .find(|selected| selected.input.module == *name)
                {
                    if self.reload_error.is_some() {
                        return None;
                    }
                    if let Some((uri, buffer)) =
                        self.declaration_file_buffer(selected).ok()?
                    {
                        return if buffer == text {
                            Some((uri.parse().ok()?, text))
                        } else {
                            None
                        };
                    }
                    if std::fs::canonicalize(path).ok()? != selected.canonical
                        || std::fs::read_to_string(path).ok()? != text
                    {
                        return None;
                    }
                    return Some((uri::of(path), text));
                }
                let path = std::fs::canonicalize(path).ok()?;
                Some((uri::of(&path), text))
            }
            Source::Prelude => {
                let path = prelude_file()?;
                Some((uri::of(&path), decl::prelude_source()))
            }
        }
    }

    /// A located span as an LSP location.
    pub(super) fn location(
        &self,
        analysis: &Analysis,
        document: &Uri,
        (source, span): &Located,
    ) -> Option<Location> {
        let (uri, text) = self.place(analysis, document, source)?;
        Some(Location::new(
            uri,
            position::range(text, *span, self.encoding),
        ))
    }

    pub(super) fn signature_help(
        &self,
        position: &TextDocumentPositionParams,
    ) -> Value {
        let Some((analysis, offset)) = self.at_exactly(position) else {
            return Value::Null;
        };
        signature::signature_help(&analysis, &self.host, offset)
            .and_then(|help| serde_json::to_value(help).ok())
            .unwrap_or(Value::Null)
    }

    pub(super) fn document_symbols(&self, uri: &Uri) -> Value {
        let Some(analysis) = self.analyse(uri.as_str()) else {
            return Value::Null;
        };
        let range = |span: (usize, usize)| {
            position::range(&analysis.text, span, self.encoding)
        };
        let found: Vec<_> = symbols::of_module(
            &analysis.module,
            &analysis.text,
            Some(&analysis.typed),
        )
        .iter()
        .map(|symbol| symbols::document_symbol(symbol, &range))
        .collect();
        serde_json::to_value(found).unwrap_or(Value::Null)
    }

    /// The symbols matching `query` in every open document and the
    /// file modules beside them, as flat symbol information.
    pub(super) fn workspace_symbols(&self, query: &str) -> Value {
        let mut found = Vec::new();
        let mut seen: Vec<PathBuf> = Vec::new();
        let open: Vec<String> = self.documents.keys().cloned().collect();
        for uri in open {
            let Some(analysis) = self.analyse(&uri) else {
                continue;
            };
            let mut modules = vec![(
                uri,
                &analysis.module,
                analysis.text.as_str(),
                Some(&analysis.typed),
            )];
            for file in &analysis.files {
                if seen.contains(&file.path)
                    || self.documents.contains_key(uri::of(&file.path).as_str())
                {
                    continue;
                }
                seen.push(file.path.clone());
                modules.push((
                    uri::of(&file.path).as_str().to_string(),
                    &file.module,
                    file.text.as_str(),
                    None,
                ));
            }
            for (uri, module, text, typed) in modules {
                let Ok(uri) = uri.parse::<Uri>() else {
                    continue;
                };
                self.matching_symbols(
                    query,
                    &uri,
                    text,
                    symbols::of_module(module, text, typed),
                    &mut found,
                );
            }
        }
        serde_json::to_value(found).unwrap_or(Value::Null)
    }

    fn matching_symbols(
        &self,
        query: &str,
        uri: &Uri,
        text: &str,
        module_symbols: Vec<symbols::Symbol>,
        found: &mut Vec<lsp_types::SymbolInformation>,
    ) {
        for symbol in module_symbols {
            for symbol in std::iter::once(&symbol).chain(&symbol.children) {
                if !symbols::matches(query, &symbol.name) {
                    continue;
                }
                #[allow(deprecated)]
                // A field of the protocol's struct.
                found.push(lsp_types::SymbolInformation {
                    name: symbol.name.clone(),
                    kind: symbol.kind,
                    tags: None,
                    deprecated: None,
                    location: Location::new(
                        uri.clone(),
                        position::range(text, symbol.selection, self.encoding),
                    ),
                    container_name: None,
                });
            }
        }
    }

    pub(super) fn inlay_hints(&self, params: &InlayHintParams) -> Value {
        if !self.asked.inlay_hints {
            return Value::Null;
        }
        let Some(analysis) = self.analyse(params.text_document.uri.as_str())
        else {
            return Value::Null;
        };
        let text = &analysis.text;
        let start = position::offset(text, params.range.start, self.encoding);
        let end = position::offset(text, params.range.end, self.encoding);
        let found: Vec<lsp_types::InlayHint> =
            hints::hints(&analysis, (start, end))
                .into_iter()
                .map(|hint| lsp_types::InlayHint {
                    position: position::range(
                        text,
                        (hint.offset, hint.offset),
                        self.encoding,
                    )
                    .start,
                    label: lsp_types::InlayHintLabel::String(hint.label),
                    kind: Some(lsp_types::InlayHintKind::TYPE),
                    text_edits: None,
                    tooltip: None,
                    padding_left: Some(false),
                    padding_right: Some(false),
                    data: None,
                })
                .collect();
        serde_json::to_value(found).unwrap_or(Value::Null)
    }

    pub(super) fn code_actions(&self, params: &CodeActionParams) -> Value {
        let uri = &params.text_document.uri;
        let Some(analysis) = self.analyse(uri.as_str()) else {
            return Value::Null;
        };
        let text = &analysis.text;
        let range = (
            position::offset(text, params.range.start, self.encoding),
            position::offset(text, params.range.end, self.encoding),
        );
        let diagnostics: Vec<_> = params
            .context
            .diagnostics
            .iter()
            .map(|diagnostic| {
                (
                    (
                        position::offset(
                            text,
                            diagnostic.range.start,
                            self.encoding,
                        ),
                        position::offset(
                            text,
                            diagnostic.range.end,
                            self.encoding,
                        ),
                    ),
                    sent_entry(diagnostic),
                )
            })
            .collect();
        let path = uri::path(uri);
        let open =
            |path: &Path| self.documents.get(uri::of(path).as_str()).cloned();
        let check = |candidate: &str| {
            Analysis::new(candidate, path.as_deref(), &self.host, &open)
                .diagnostics
                .len()
        };
        let actions: Vec<lsp_types::CodeAction> = code::actions(
            &analysis,
            &self.host,
            path.as_deref(),
            range,
            &diagnostics,
            &check,
        )
        .into_iter()
        .map(|action| {
            let edits: Vec<lsp_types::TextEdit> = action
                .edits
                .into_iter()
                .map(|(span, new_text)| lsp_types::TextEdit {
                    range: position::range(text, span, self.encoding),
                    new_text,
                })
                .collect();
            // The protocol keys a workspace edit by `Uri`.
            #[allow(clippy::mutable_key_type)]
            let mut changes = std::collections::HashMap::new();
            changes.insert(uri.clone(), edits);
            lsp_types::CodeAction {
                title: action.title,
                kind: Some(lsp_types::CodeActionKind::from(action.kind)),
                diagnostics: None,
                edit: Some(lsp_types::WorkspaceEdit {
                    changes: Some(changes),
                    document_changes: None,
                    change_annotations: None,
                }),
                command: None,
                is_preferred: None,
                disabled: None,
                data: None,
            }
        })
        .collect();
        serde_json::to_value(actions).unwrap_or(Value::Null)
    }

    pub(super) fn definition(
        &self,
        position: &TextDocumentPositionParams,
    ) -> Value {
        let Some((analysis, offset)) = self.at(position) else {
            return Value::Null;
        };
        let document = &position.text_document.uri;
        let located = analysis.definitions_at(&self.host, offset);
        if located.is_empty() {
            return Value::Null;
        }
        let locations: Vec<Location> = located
            .iter()
            .filter_map(|located| self.location(&analysis, document, located))
            .collect();
        serde_json::to_value(locations).unwrap_or(Value::Null)
    }

    pub(super) fn references(
        &self,
        position: &TextDocumentPositionParams,
        declaration: bool,
    ) -> Value {
        let Some((analysis, offset)) = self.at(position) else {
            return Value::Null;
        };
        let document = &position.text_document.uri;
        if let Some(alias) = analysis
            .reference_at(offset)
            .and_then(|reference| reference.alias.as_ref())
        {
            return self.alias_references(
                document,
                &analysis,
                alias,
                declaration,
            );
        }
        let mut located: Vec<Located> = Vec::new();
        let mut targets = analysis.targets_at(offset);
        if targets.is_empty() {
            targets.extend(analysis.declaration_at(offset));
        }
        let mut importers = Vec::new();
        for target in &targets {
            for place in analysis.references(&self.host, target, declaration) {
                if !located.contains(&place) {
                    located.push(place);
                }
            }
            // The files beside the document that import what it defines.
            let shared = shared(&analysis, target);
            if let (Some(Origin::This), Some(_)) =
                (origin(&shared), rename::old_name(&analysis.text, target))
            {
                importers.extend(
                    self.importers(document, &rename::Symbol::Target(shared)),
                );
            }
        }
        let mut locations: Vec<Location> = located
            .iter()
            .filter_map(|located| self.location(&analysis, document, located))
            .collect();
        for (uri, text, span) in importers {
            let location =
                Location::new(uri, position::range(&text, span, self.encoding));
            if !locations.contains(&location) {
                locations.push(location);
            }
        }
        serde_json::to_value(locations).unwrap_or(Value::Null)
    }

    fn alias_references(
        &self,
        document: &Uri,
        analysis: &Analysis,
        alias: &resolve::Alias,
        declaration: bool,
    ) -> Value {
        let symbol = rename::Symbol::Alias(alias.clone());
        let mut locations: Vec<_> = analysis
            .rename_references(&self.host, &symbol)
            .iter()
            .filter_map(|place| self.location(analysis, document, place))
            .collect();
        if alias.origin == Origin::This
            && analysis
                .resolved
                .exports
                .iter()
                .any(|export| export.span == alias.site)
        {
            locations.extend(
                self.importers(document, &symbol).into_iter().map(
                    |(uri, text, span)| {
                        Location::new(
                            uri,
                            position::range(&text, span, self.encoding),
                        )
                    },
                ),
            );
        }
        let source = match &alias.origin {
            Origin::This => Some(Source::This),
            Origin::File(key) => analysis
                .files
                .iter()
                .position(|file| &file.stem == key)
                .map(Source::File),
            Origin::Host(key) => Some(Source::Host(key.clone())),
            _ => None,
        };
        let definition = source.and_then(|source| {
            self.location(
                analysis,
                document,
                &(source, (alias.site.start, alias.site.end)),
            )
        });
        if let Some(definition) = definition {
            if declaration {
                locations.push(definition);
            } else {
                locations.retain(|location| *location != definition);
            }
        }
        let mut unique = Vec::new();
        for location in locations {
            if !unique.contains(&location) {
                unique.push(location);
            }
        }
        serde_json::to_value(unique).unwrap_or(Value::Null)
    }

    pub(super) fn hover(&self, position: &TextDocumentPositionParams) -> Value {
        let Some((analysis, offset)) = self.at(position) else {
            return Value::Null;
        };
        let cards = actions::complete::spot_hover_content(
            &analysis, &self.host, offset,
        )
        .or_else(|| {
            analysis
                .hover_content(&self.host, offset)
                .map(|content| vec![content])
        });
        let Some(cards) = cards else {
            return Value::Null;
        };
        let document = &position.text_document.uri;
        let destination = |owner: &Source, place: &Located| {
            self.place(&analysis, document, owner)?;
            let location = self.location(&analysis, document, place)?;
            let uri = location.uri.as_str().split('#').next()?;
            Some(format!(
                "{uri}#L{},{}",
                u64::from(location.range.start.line) + 1,
                u64::from(location.range.start.character) + 1
            ))
        };
        let text = cards
            .iter()
            .map(|card| card.markdown(&destination))
            .collect::<Vec<_>>()
            .join("\n\n");
        let hover = Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: text,
            }),
            range: None,
        };
        serde_json::to_value(hover).unwrap_or(Value::Null)
    }

    pub(super) fn completion(
        &self,
        position: &TextDocumentPositionParams,
    ) -> Value {
        let Some((analysis, offset)) = self.at_exactly(position) else {
            return Value::Null;
        };
        let path = uri::path(&position.text_document.uri);
        let open =
            |path: &Path| self.documents.get(uri::of(path).as_str()).cloned();
        let reanalyse = |text: &str| {
            Analysis::new(text, path.as_deref(), &self.host, &open)
        };
        let dir = path.as_deref().and_then(Path::parent);
        let items = actions::complete::complete(
            &analysis, &self.host, dir, offset, &reanalyse,
        );
        serde_json::to_value(items).unwrap_or(Value::Null)
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub(super) fn formatting(&self, document: &Uri) -> Answer {
        if self.selected_declaration_file(document.as_str()).is_some() {
            return Err((
                -32803,
                labelled(
                    &cli::LSP_FORMAT_INTERFACE,
                    "formatting selected declaration file buffers is unavailable",
                ),
            ));
        }
        let analysis = self.analyse(document.as_str()).ok_or_else(|| {
            (
                -32803,
                labelled(&cli::LSP_DOCUMENT, "the document is not open"),
            )
        })?;
        let text = &analysis.text;
        let formatted =
            format::script(text, document, self.formatting.as_ref())
                .map_err(|message| (-32803, message))?;
        if formatted == *text {
            return Ok(json!([]));
        }
        let end = position::position(text, text.len(), self.encoding);
        Ok(json!([{
            "range": {"start": {"line": 0, "character": 0}, "end": end},
            "newText": formatted,
        }]))
    }
}

/// The catalogue entry a client sent back with a diagnostic: the id of
/// its `data`, else its `code`. None for a diagnostic without either.
fn sent_entry(diagnostic: &Diagnostic) -> Option<&'static error::Entry> {
    let id = diagnostic
        .data
        .as_ref()
        .and_then(|data| data["id"].as_str());
    let code = match &diagnostic.code {
        Some(lsp_types::NumberOrString::String(code)) => Some(code.as_str()),
        Some(lsp_types::NumberOrString::Number(_)) | None => None,
    };
    id.and_then(error::find)
        .or_else(|| code.and_then(error::find))
}
