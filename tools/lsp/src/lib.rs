//! A language server for Fipe over the `fipe` crate: diagnostics from
//! every stage, go to definition, references, hover, completion,
//! signature help, document and workspace symbols, inlay hints, code
//! actions, rename and formatting. The server
//! holds no parser, resolver or checker of its own; it asks the crate
//! and presents the answers.
//!
//! One thread reads requests from a byte stream and answers each in
//! turn, analysing a whole document again on every change.

pub mod actions;
pub mod analysis;
pub mod format;
mod hover;
pub mod loader;
pub mod position;
pub mod transport;
pub mod uri;
pub mod words;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lsp_types::{
    CodeActionParams, CompletionParams, Diagnostic, DiagnosticSeverity,
    DocumentFormattingParams, DocumentSymbolParams, GotoDefinitionParams,
    Hover, HoverContents, HoverParams, InlayHintParams, Location,
    MarkupContent, MarkupKind, PublishDiagnosticsParams, ReferenceParams,
    RenameParams, SignatureHelpParams, TextDocumentPositionParams, Uri,
    WorkspaceSymbolParams,
};
use serde_json::{json, Value};

use actions::{code, hints, rename, signature, symbols};
use analysis::{Analysis, Located, Source};
use fipe::resolve::{Origin, Target};
use loader::{Host, Interface, InterfaceError, InterfaceProblem};
use position::Encoding;
use transport::Frame;

/// What the server starts with; the client's `initializationOptions`
/// may name another host directory (`{"host": "<dir>"}`).
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The directory of the host's declaration files.
    pub host: Option<PathBuf>,
}

/// What the client asked for at `initialize`.
#[derive(Clone, Copy, Debug)]
struct Asked {
    /// Whether inlay hints are offered (`initializationOptions.inlayHints`,
    /// true unless false).
    inlay_hints: bool,
}

/// Where the server is in the protocol's lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Before `initialize`: every request but it is refused.
    Waiting,
    Running,
    /// After `shutdown`: every request is refused; `exit` ends cleanly.
    ShutDown,
}

/// Original selection and its initial canonical identity, including after deletion.
struct SelectedInterface {
    input: Interface,
    canonical: PathBuf,
}

impl SelectedInterface {
    fn matches(&self, path: &Path) -> bool {
        uri::same_path(path, &self.input.path)
            || uri::same_path(path, &self.canonical)
    }
}

enum ReloadError {
    Selection(InterfaceError),
    Input { input: Interface, message: String },
}

impl ReloadError {
    const fn input(&self) -> &Interface {
        match self {
            Self::Selection(error) => &error.input,
            Self::Input { input, .. } => input,
        }
    }

    fn message(&self) -> String {
        match self {
            Self::Selection(error) => error.to_string(),
            Self::Input { input, message } => format!(
                "interface {} ({}): {message}",
                input.module,
                input.path.display()
            ),
        }
    }
}

struct ReloadFailure {
    error: ReloadError,
    uri: String,
}

/// The server's state between messages.
struct Server {
    formatting: Option<Value>,
    host: Host,
    host_dir: Option<PathBuf>,
    interface_base: Host,
    interfaces: Vec<SelectedInterface>,
    reload_error: Option<ReloadFailure>,
    encoding: Encoding,
    asked: Asked,
    phase: Phase,
    /// Open documents' texts, by URI.
    documents: BTreeMap<String, String>,
    /// Each open document's analysis, kept until a document or a file
    /// on disk changes: requests between changes share it.
    analyses: RefCell<BTreeMap<String, Rc<Analysis>>>,
}

/// Serve the protocol over `input` and `output` until `exit` or the end
/// of the input; whether the client shut the server down first.
///
/// # Errors
/// A transport failure, or a header without a length: the framing is
/// lost.
pub fn serve(
    input: &mut impl BufRead,
    output: &mut impl Write,
    options: &Options,
) -> io::Result<bool> {
    let mut server = Server {
        formatting: None,
        host: loader::host(options.host.as_deref()),
        host_dir: options.host.clone(),
        interface_base: Host::default(),
        interfaces: Vec::new(),
        reload_error: None,
        encoding: Encoding::Utf16,
        asked: Asked { inlay_hints: true },
        phase: Phase::Waiting,
        documents: BTreeMap::new(),
        analyses: RefCell::new(BTreeMap::new()),
    };
    while let Some(frame) = transport::frame(input)? {
        let message = match frame {
            Frame::Message(message) => message,
            Frame::TooLong(length) => {
                let text = format!("a message of {length} bytes is too long");
                transport::write(output, &error(&Value::Null, -32700, &text))?;
                continue;
            }
            Frame::Unparsable(reason) => {
                let text = format!("parse error: {reason}");
                transport::write(output, &error(&Value::Null, -32700, &text))?;
                continue;
            }
        };
        let id = message.get("id").cloned();
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // A response from the client, or no message at all.
            if message.get("result").is_none() && message.get("error").is_none()
            {
                let id = id.unwrap_or(Value::Null);
                let text = "invalid request: no method";
                transport::write(output, &error(&id, -32600, text))?;
            }
            continue;
        };
        if method == "exit" {
            return Ok(server.phase == Phase::ShutDown);
        }
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match id {
            Some(id) => {
                let reply = match server.request(method, params) {
                    Ok(result) => {
                        json!({"jsonrpc": "2.0", "id": id, "result": result})
                    }
                    Err((code, text)) => error(&id, code, &text),
                };
                transport::write(output, &reply)?;
            }
            None if server.phase == Phase::Running => {
                for published in server.notification(method, &params) {
                    transport::write(output, &published)?;
                }
            }
            None => {}
        }
    }
    Ok(server.phase == Phase::ShutDown)
}

/// An error response.
fn error(id: &Value, code: i64, text: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": text},
    })
}

type Answer = Result<Value, (i64, String)>;

fn initialize_interfaces(
    params: &Value,
) -> Result<Vec<loader::Interface>, (i64, String)> {
    let mut interfaces = Vec::new();
    if let Some(selected) = params["initializationOptions"].get("interfaces") {
        let selected = selected.as_array().ok_or_else(|| {
            (-32602, String::from("interfaces must be an array"))
        })?;
        for entry in selected {
            let module = entry.get("module").and_then(Value::as_str);
            let path = entry.get("path").and_then(Value::as_str);
            let (Some(module), Some(path)) = (module, path) else {
                return Err((
                    -32602,
                    String::from(
                        "each interface requires string module and path",
                    ),
                ));
            };
            interfaces.push(loader::Interface {
                module: module.to_owned(),
                path: PathBuf::from(path),
            });
        }
    }
    Ok(interfaces)
}

fn invalid(error: &serde_json::Error) -> (i64, String) {
    (-32602, format!("invalid params: {error}"))
}

impl Server {
    fn request(&mut self, method: &str, params: Value) -> Answer {
        match (self.phase, method) {
            (Phase::Waiting, "initialize") => {
                return self.initialize(&params);
            }
            (Phase::Waiting, _) => {
                return Err((
                    -32002,
                    String::from("the server is not initialized"),
                ));
            }
            (Phase::ShutDown, _) => {
                return Err((-32600, String::from("the server is shut down")));
            }
            (Phase::Running, "initialize") => {
                return Err((
                    -32600,
                    String::from("the server is already initialized"),
                ));
            }
            (Phase::Running, "shutdown") => {
                self.phase = Phase::ShutDown;
                return Ok(Value::Null);
            }
            (Phase::Running, _) => {}
        }
        match method {
            "textDocument/definition" => {
                let params: GotoDefinitionParams =
                    serde_json::from_value(params).map_err(|e| invalid(&e))?;
                Ok(self.definition(&params.text_document_position_params))
            }
            "textDocument/references" => {
                let params: ReferenceParams =
                    serde_json::from_value(params).map_err(|e| invalid(&e))?;
                Ok(self.references(
                    &params.text_document_position,
                    params.context.include_declaration,
                ))
            }
            "textDocument/hover" => {
                let params: HoverParams =
                    serde_json::from_value(params).map_err(|e| invalid(&e))?;
                Ok(self.hover(&params.text_document_position_params))
            }
            "textDocument/completion" => {
                let params: CompletionParams =
                    serde_json::from_value(params).map_err(|e| invalid(&e))?;
                Ok(self.completion(&params.text_document_position))
            }
            "textDocument/rename" => {
                let params: RenameParams =
                    serde_json::from_value(params).map_err(|e| invalid(&e))?;
                self.rename(&params)
            }
            "textDocument/signatureHelp" => {
                let params: SignatureHelpParams =
                    serde_json::from_value(params).map_err(|e| invalid(&e))?;
                Ok(self.signature_help(&params.text_document_position_params))
            }
            "textDocument/documentSymbol" => {
                let params: DocumentSymbolParams =
                    serde_json::from_value(params).map_err(|e| invalid(&e))?;
                Ok(self.document_symbols(&params.text_document.uri))
            }
            "workspace/symbol" => {
                let params: WorkspaceSymbolParams =
                    serde_json::from_value(params).map_err(|e| invalid(&e))?;
                Ok(self.workspace_symbols(&params.query))
            }
            "textDocument/inlayHint" => {
                let params: InlayHintParams =
                    serde_json::from_value(params).map_err(|e| invalid(&e))?;
                Ok(self.inlay_hints(&params))
            }
            "textDocument/codeAction" => {
                let params: CodeActionParams =
                    serde_json::from_value(params).map_err(|e| invalid(&e))?;
                Ok(self.code_actions(&params))
            }
            "textDocument/formatting" => {
                let params: DocumentFormattingParams =
                    serde_json::from_value(params).map_err(|e| invalid(&e))?;
                self.formatting(&params.text_document.uri)
            }
            _ => Err((-32601, format!("method not found: {method}"))),
        }
    }

    fn initialize(&mut self, params: &Value) -> Answer {
        format::options(params["initializationOptions"].get("formatting"))
            .map_err(|error| (-32602, String::from(error)))?;
        let interfaces = initialize_interfaces(params)?;
        let selected_host = params["initializationOptions"].get("host");
        let host_dir = match selected_host {
            None => self.host_dir.clone(),
            Some(Value::String(path)) if !path.is_empty() => {
                Some(PathBuf::from(path))
            }
            Some(_) => {
                return Err((
                    -32602,
                    String::from(
                        "host must be a nonempty directory path string",
                    ),
                ))
            }
        };
        let base = if selected_host.is_some() {
            loader::host(host_dir.as_deref())
        } else {
            self.host.clone()
        };
        if !base.errors.is_empty() {
            return Err((
                -32602,
                format!(
                    "host {}: {}",
                    host_dir.as_deref().map_or_else(
                        || String::from("<prelude>"),
                        |path| path.display().to_string()
                    ),
                    base.errors.join("; ")
                ),
            ));
        }
        let host = base
            .with_interfaces(&interfaces)
            .map_err(|error| (-32602, error.to_string()))?;
        let selected = interfaces
            .into_iter()
            .map(|input| {
                let canonical =
                    std::fs::canonicalize(&input.path).map_err(|error| {
                        (
                            -32602,
                            format!(
                                "interface {} ({}): cannot resolve: {error}",
                                input.module,
                                input.path.display()
                            ),
                        )
                    })?;
                Ok(SelectedInterface { input, canonical })
            })
            .collect::<Result<Vec<_>, (i64, String)>>()?;
        self.formatting =
            params["initializationOptions"].get("formatting").cloned();
        self.interface_base = base;
        self.interfaces = selected;
        self.host = host;
        self.host_dir = host_dir;
        self.phase = Phase::Running;
        if params["initializationOptions"]["inlayHints"] == false {
            self.asked.inlay_hints = false;
        }
        let offered = &params["capabilities"]["general"]["positionEncodings"];
        let utf8 = offered
            .as_array()
            .is_some_and(|kinds| kinds.iter().any(|kind| kind == "utf-8"));
        self.encoding = if utf8 {
            Encoding::Utf8
        } else {
            Encoding::Utf16
        };
        Ok(json!({
            "capabilities": {
                "positionEncoding": if utf8 { "utf-8" } else { "utf-16" },
                "textDocumentSync": 2,
                "definitionProvider": true,
                "referencesProvider": true,
                "hoverProvider": true,
                "completionProvider": {"triggerCharacters": [".", "-"]},
                "renameProvider": true,
                "documentFormattingProvider": true,
                "signatureHelpProvider": {"triggerCharacters": [" ", "("]},
                "documentSymbolProvider": true,
                "workspaceSymbolProvider": true,
                "inlayHintProvider": self.asked.inlay_hints,
                "codeActionProvider": {
                    "codeActionKinds": ["quickfix", "refactor.rewrite"],
                },
            },
            "serverInfo": {
                "name": "fipe-lsp",
                "version": env!("CARGO_PKG_VERSION"),
            },
        }))
    }

    fn selected_interface(&self, uri: &str) -> Option<&SelectedInterface> {
        let path = uri.parse::<Uri>().ok().and_then(|uri| uri::path(&uri))?;
        self.interfaces
            .iter()
            .find(|selected| selected.matches(&path))
    }

    fn interface_buffer<'a>(
        &'a self,
        selected: &SelectedInterface,
    ) -> Result<Option<(&'a str, &'a str)>, ReloadError> {
        let mut chosen: Option<(&str, &str, bool)> = None;
        for (uri, text) in &self.documents {
            let Some(path) =
                uri.parse::<Uri>().ok().and_then(|uri| uri::path(&uri))
            else {
                continue;
            };
            if !selected.matches(&path) {
                continue;
            }
            let original = uri::same_path(&path, &selected.input.path);
            if let Some((prior_uri, prior_text, prior_original)) = chosen {
                if prior_text != text {
                    return Err(ReloadError::Input {
                        input: selected.input.clone(),
                        message: format!(
                            "ambiguous interface buffers {prior_uri} and {uri}"
                        ),
                    });
                }
                if prior_original || !original {
                    continue;
                }
            }
            chosen = Some((uri, text, original));
        }
        Ok(chosen.map(|(uri, text, _)| (uri, text)))
    }

    fn interface_candidate(&self) -> Result<Host, ReloadError> {
        let mut buffers = BTreeMap::new();
        for selected in &self.interfaces {
            if std::fs::canonicalize(&selected.input.path)
                .is_ok_and(|path| path != selected.canonical)
            {
                return Err(ReloadError::Input {
                    input: selected.input.clone(),
                    message: String::from("selected target changed; start a new server to select it"),
                });
            }
            if let Some((_, text)) = self.interface_buffer(selected)? {
                buffers.insert(selected.input.path.clone(), text.to_owned());
            }
        }
        let inputs: Vec<_> = self
            .interfaces
            .iter()
            .map(|selected| selected.input.clone())
            .collect();
        self.interface_base
            .with_interfaces_open(&inputs, &|path| buffers.get(path).cloned())
            .map_err(ReloadError::Selection)
    }

    fn interface_error_uri(&self, input: &Interface) -> String {
        let selected = self
            .interfaces
            .iter()
            .find(|selected| selected.input.module == input.module);
        if let Some(selected) = selected {
            for wanted in [&input.path, &selected.canonical] {
                if let Some(uri) = self.documents.keys().find(|uri| {
                    uri.parse::<Uri>()
                        .ok()
                        .and_then(|uri| uri::path(&uri))
                        .is_some_and(|path| uri::same_path(&path, wanted))
                }) {
                    return uri.clone();
                }
            }
        }
        uri::of(&input.path).as_str().to_owned()
    }

    fn reload_interfaces(&mut self) -> Vec<Value> {
        let mut published = Vec::new();
        if let Some(prior) = self.reload_error.take() {
            published.extend(publish(&prior.uri, Vec::new()));
        }
        match self.interface_candidate() {
            Ok(candidate) => self.host = candidate,
            Err(error) => {
                let uri = self.interface_error_uri(error.input());
                self.reload_error = Some(ReloadFailure { error, uri });
            }
        }
        self.analyses.borrow_mut().clear();
        for uri in self.documents.keys() {
            if self.selected_interface(uri).is_some() {
                published.extend(publish(uri, Vec::new()));
            } else {
                published.extend(self.diagnose(uri));
            }
        }
        if let Some(failure) = &self.reload_error {
            let diagnostics = match &failure.error {
                ReloadError::Selection(InterfaceError {
                    input,
                    reason: InterfaceProblem::Declarations { text, errors },
                }) => errors
                    .iter()
                    .map(|error| Diagnostic {
                        range: position::range(
                            text,
                            (error.span.start, error.span.end),
                            self.encoding,
                        ),
                        severity: Some(DiagnosticSeverity::ERROR),
                        source: Some(String::from("fipe")),
                        message: format!(
                            "interface {} ({}): {}",
                            input.module,
                            input.path.display(),
                            error.reason
                        ),
                        ..Diagnostic::default()
                    })
                    .collect(),
                _ => vec![Diagnostic {
                    severity: Some(DiagnosticSeverity::ERROR),
                    source: Some(String::from("fipe")),
                    message: failure.error.message(),
                    ..Diagnostic::default()
                }],
            };
            published.extend(publish(&failure.uri, diagnostics));
        }
        published
    }

    /// Handle a notification; the messages it publishes.
    fn notification(&mut self, method: &str, params: &Value) -> Vec<Value> {
        if method == "workspace/didChangeWatchedFiles" {
            let selected =
                params["changes"].as_array().is_some_and(|changes| {
                    changes
                        .iter()
                        .filter(|change| {
                            matches!(change["type"].as_u64(), Some(1..=3))
                        })
                        .filter_map(|change| change["uri"].as_str())
                        .any(|uri| self.selected_interface(uri).is_some())
                });
            if selected {
                return self.reload_interfaces();
            }
            // A file changed on disk: every analysis may read it.
            self.analyses.borrow_mut().clear();
            let open: Vec<String> = self.documents.keys().cloned().collect();
            return open.iter().filter_map(|uri| self.diagnose(uri)).collect();
        }
        let uri = params["textDocument"]["uri"].as_str().map(String::from);
        let Some(uri) = uri else { return Vec::new() };
        match method {
            "textDocument/didOpen" => {
                let text = params["textDocument"]["text"].as_str();
                self.documents
                    .insert(uri.clone(), String::from(text.unwrap_or("")));
            }
            "textDocument/didChange" => {
                let Some(text) = self.documents.get(&uri) else {
                    return Vec::new();
                };
                let mut text = text.clone();
                for change in
                    params["contentChanges"].as_array().into_iter().flatten()
                {
                    self.apply(&mut text, change);
                }
                self.documents.insert(uri.clone(), text);
            }
            "textDocument/didClose" => {
                self.documents.remove(&uri);
            }
            _ => return Vec::new(),
        }
        if self.selected_interface(&uri).is_some() {
            let mut published = Vec::new();
            if method == "textDocument/didClose" {
                published.extend(publish(&uri, Vec::new()));
            }
            published.extend(self.reload_interfaces());
            return published;
        }
        // Any analysis may read the changed document as a file module.
        self.analyses.borrow_mut().clear();
        let mut published = Vec::new();
        if method == "textDocument/didClose" {
            published.extend(publish(&uri, Vec::new()));
        } else {
            published.extend(self.diagnose(&uri));
        }
        // The other open documents that use the changed one.
        let changed = uri.parse::<Uri>().ok().and_then(|uri| uri::path(&uri));
        if let Some(changed) = changed {
            let others: Vec<String> = self
                .documents
                .keys()
                .filter(|other| **other != uri)
                .cloned()
                .collect();
            for other in others {
                let uses = self.analyse(&other).is_some_and(|analysis| {
                    analysis.files.iter().any(|file| file.path == changed)
                });
                if uses {
                    published.extend(self.diagnose(&other));
                }
            }
        }
        published
    }

    /// Apply one content change to `text`: a range replaced, or the
    /// whole text when the change has no range.
    fn apply(&self, text: &mut String, change: &Value) {
        let Some(new) = change["text"].as_str() else {
            return;
        };
        let range =
            serde_json::from_value::<lsp_types::Range>(change["range"].clone());
        match range {
            Ok(range) => {
                let start = position::offset(text, range.start, self.encoding);
                let end = position::offset(text, range.end, self.encoding);
                if start <= end {
                    text.replace_range(start..end, new);
                }
            }
            Err(_) => *text = String::from(new),
        }
    }

    /// The diagnostics of open document `uri`, as a notification.
    fn diagnose(&self, uri: &str) -> Option<Value> {
        let analysis = self.analyse(uri)?;
        let mut diagnostics: Vec<Diagnostic> = analysis
            .rendered
            .iter()
            .map(|rendered| self.analysis_diagnostic(&analysis, uri, rendered))
            .collect();
        if let Some(failure) = &self.reload_error {
            diagnostics.push(Diagnostic {
                severity: Some(DiagnosticSeverity::ERROR),
                source: Some(String::from("fipe")),
                message: format!("interface reload failed; using last accepted interface metadata: {}", failure.error.message()),
                ..Diagnostic::default()
            });
        }
        publish(uri, diagnostics)
    }

    fn analysis_diagnostic(
        &self,
        analysis: &Analysis,
        uri: &str,
        rendered: &analysis::RenderedDiagnostic,
    ) -> Diagnostic {
        use fipe::analysis::Severity;
        let span = rendered.span;
        let matches = |location: &fipe::analysis::Location| {
            location.source == 0
                && (location.span.start, location.span.end) == span
        };
        let common =
            rendered.common.and_then(|index| analysis.common.get(index));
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
            let mut add = |location: &fipe::analysis::Location,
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
            for index in rendered.common.iter().chain(&rendered.additional) {
                let Some(item) = analysis.common.get(*index) else {
                    continue;
                };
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
            code: Some(lsp_types::NumberOrString::String(
                common
                    .map_or("host.configuration", |diagnostic| diagnostic.code)
                    .to_owned(),
            )),
            related_information: (!related.is_empty()).then_some(related),
            source: Some(String::from("fipe")),
            message: rendered.message.clone(),
            ..Diagnostic::default()
        }
    }

    /// The analysis of an open document, made once per change.
    fn analyse(&self, uri: &str) -> Option<Rc<Analysis>> {
        if self.selected_interface(uri).is_some() {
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
    fn at(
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
    fn place<'a>(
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
                    .interfaces
                    .iter()
                    .find(|selected| selected.input.module == *name)
                {
                    if self.reload_error.is_some() {
                        return None;
                    }
                    if let Some((uri, buffer)) =
                        self.interface_buffer(selected).ok()?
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
                Some((uri::of(&path), fipe::decl::prelude_source()))
            }
        }
    }

    /// A located span as an LSP location.
    fn location(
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

    fn signature_help(&self, position: &TextDocumentPositionParams) -> Value {
        let Some((analysis, offset)) = self.at_exactly(position) else {
            return Value::Null;
        };
        signature::signature_help(&analysis, &self.host, offset)
            .and_then(|help| serde_json::to_value(help).ok())
            .unwrap_or(Value::Null)
    }

    fn document_symbols(&self, uri: &Uri) -> Value {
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
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn workspace_symbols(&self, query: &str) -> Value {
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
                for symbol in symbols::of_module(module, text, typed) {
                    for symbol in
                        std::iter::once(&symbol).chain(&symbol.children)
                    {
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
                                position::range(
                                    text,
                                    symbol.selection,
                                    self.encoding,
                                ),
                            ),
                            container_name: None,
                        });
                    }
                }
            }
        }
        serde_json::to_value(found).unwrap_or(Value::Null)
    }

    fn inlay_hints(&self, params: &InlayHintParams) -> Value {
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

    fn code_actions(&self, params: &CodeActionParams) -> Value {
        let uri = &params.text_document.uri;
        let Some(analysis) = self.analyse(uri.as_str()) else {
            return Value::Null;
        };
        let text = &analysis.text;
        let range = (
            position::offset(text, params.range.start, self.encoding),
            position::offset(text, params.range.end, self.encoding),
        );
        let diagnostics: Vec<((usize, usize), String)> = params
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
                    diagnostic.message.clone(),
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

    fn definition(&self, position: &TextDocumentPositionParams) -> Value {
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

    fn references(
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
        alias: &fipe::resolve::Alias,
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

    fn hover(&self, position: &TextDocumentPositionParams) -> Value {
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
}

impl Server {
    /// An open document's text, or the disk's.
    fn text_of(&self, path: &Path) -> Option<String> {
        self.documents
            .get(uri::of(path).as_str())
            .cloned()
            .or_else(|| std::fs::read_to_string(path).ok())
    }

    fn completion(&self, position: &TextDocumentPositionParams) -> Value {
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

    fn rename(&self, params: &RenameParams) -> Answer {
        let failed = |text: &str| (-32803, String::from(text));
        let position = &params.text_document_position;
        let (analysis, offset) = self
            .at(position)
            .ok_or_else(|| failed("the document is not open"))?;
        let (symbol, old) =
            rename::selected(&analysis, offset).map_err(failed)?;
        let new = params.new_name.as_str();
        if !rename::valid(&old, new) {
            return Err((
                -32602,
                format!("`{new}` is not a name of the same case as `{old}`"),
            ));
        }
        if new == "self"
            && analysis.reference_at(offset).is_some_and(|reference| {
                reference.alias.is_some()
                    && matches!(reference.target, Target::Module(_))
            })
        {
            return Err((
                -32602,
                String::from("`self` is reserved for child import roots"),
            ));
        }
        // A name already written in the file might be captured or
        // shadow what the renamed name meant.
        if new != old && analysis.mentions(new) {
            return Err((
                -32602,
                format!("`{new}` is already used in this file"),
            ));
        }
        let document = &position.text_document.uri;
        // Each edited document's URI, text and the spans to replace.
        let mut edits: BTreeMap<String, (String, Vec<(usize, usize)>)> =
            BTreeMap::new();
        let mut add = |uri: &Uri, text: &str, span: Option<(usize, usize)>| {
            let Some(span) = span else { return };
            let entry = edits
                .entry(uri.as_str().to_string())
                .or_insert_with(|| (String::from(text), Vec::new()));
            if !entry.1.contains(&span) {
                entry.1.push(span);
            }
        };
        for (source, span) in analysis.rename_references(&self.host, &symbol) {
            if let Some((uri, text)) = self.place(&analysis, document, &source)
            {
                add(&uri, text, Some(span));
            }
        }
        // The document's own `use` segments are among the references.
        let shared = match &symbol {
            rename::Symbol::Target(target) => {
                rename::Symbol::Target(shared(&analysis, target))
            }
            rename::Symbol::Alias(_) => symbol.clone(),
        };
        let own = match &shared {
            rename::Symbol::Target(target) => {
                matches!(origin(target), Some(Origin::This))
            }
            rename::Symbol::Alias(alias) => {
                alias.origin == Origin::This
                    && analysis
                        .resolved
                        .exports
                        .iter()
                        .any(|export| export.span == alias.site)
            }
        };
        if own {
            for (uri, text, span) in self.importers(document, &shared) {
                add(&uri, &text, Some(span));
            }
        }
        if new != old
            && edits.values().any(|(text, _)| rename::mentions(text, new))
        {
            return Err((
                -32602,
                format!("`{new}` is already used in an affected file"),
            ));
        }
        let changes: serde_json::Map<String, Value> = edits
            .into_iter()
            .map(|(uri, (text, mut spans))| {
                spans.sort_unstable();
                let edits: Vec<Value> = spans
                    .iter()
                    .map(|span| {
                        json!({
                            "range": position::range(&text, *span, self.encoding),
                            "newText": new,
                        })
                    })
                    .collect();
                (uri, Value::Array(edits))
            })
            .collect();
        Ok(json!({ "changes": changes }))
    }

    /// Editable uses in the root documents and their imported module graphs.
    fn importers(
        &self,
        document: &Uri,
        symbol: &rename::Symbol,
    ) -> Vec<(Uri, String, (usize, usize))> {
        let Some(path) = uri::path(document) else {
            return Vec::new();
        };
        let open =
            |path: &Path| self.documents.get(uri::of(path).as_str()).cloned();
        let mut found = Vec::new();
        for candidate in self.importer_paths(&path) {
            let Some(text) = self.text_of(&candidate) else {
                continue;
            };
            let other =
                Analysis::new(&text, Some(&candidate), &self.host, &open);
            let Some(file) = other.files.iter().find(|file| file.path == path)
            else {
                continue;
            };
            let imported = symbol.with_origin(Origin::File(file.stem.clone()));
            let uri = uri::of(&candidate);
            for (source, span) in other.rename_references(&self.host, &imported)
            {
                let Some((uri, text)) = self.place(&other, &uri, &source)
                else {
                    continue;
                };
                if uri == *document {
                    continue;
                }
                let place = (uri, text.to_owned(), span);
                if !found.contains(&place) {
                    found.push(place);
                }
            }
        }
        found
    }

    /// Follow companion owners to the root, then examine only its source files.
    fn importer_paths(&self, path: &Path) -> Vec<PathBuf> {
        let mut root = path.to_path_buf();
        while let Some(directory) = root.parent() {
            let Some(name) =
                directory.file_name().and_then(|name| name.to_str())
            else {
                break;
            };
            let owner = directory.with_file_name(format!("{name}.fipe"));
            if !owner.is_file()
                && !self.documents.contains_key(uri::of(&owner).as_str())
            {
                break;
            }
            root = owner;
        }
        let Some(directory) = root.parent() else {
            return Vec::new();
        };
        let mut paths: Vec<_> = std::fs::read_dir(directory)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|other| {
                other
                    .extension()
                    .is_some_and(|extension| extension == "fipe")
                    && *other != path
            })
            .collect();
        paths.extend(self.documents.keys().filter_map(|document| {
            let document = document.parse().ok()?;
            let other = uri::path(&document)?;
            (other != path && other.parent() == Some(directory))
                .then_some(other)
        }));
        paths.sort();
        paths.dedup();
        paths
    }

    fn formatting(&self, document: &Uri) -> Answer {
        let failed = |text: &str| (-32803, String::from(text));
        if self.selected_interface(document.as_str()).is_some() {
            return Err(failed(
                "formatting selected interface buffers is unavailable",
            ));
        }
        let analysis = self
            .analyse(document.as_str())
            .ok_or_else(|| failed("the document is not open"))?;
        let text = &analysis.text;
        let mut options = match uri::path(document) {
            Some(path) => fipe_host::format::options(&path)
                .map_err(|error| failed(&error))?,
            None => format::Options::default(),
        };
        format::apply(&mut options, self.formatting.as_ref())
            .map_err(failed)?;
        let formatted = format::format_with(text, options).map_err(failed)?;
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

/// A file holding the prelude's source, which has none of its own on
/// disk, so a client can open a prelude declaration: written once per
/// server version under the system's temporary directory.
fn prelude_file() -> Option<PathBuf> {
    let dir = std::env::temp_dir()
        .join(format!("fipe-lsp-{}", env!("CARGO_PKG_VERSION")));
    let path = dir.join("prelude.fipe");
    let source = fipe::decl::prelude_source();
    if std::fs::read_to_string(&path).ok().as_deref() != Some(source) {
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::write(&path, source).ok()?;
    }
    std::fs::canonicalize(path).ok()
}

/// What other files know `target` as: a top-level binding is a local
/// of the document, and the value its export names for the files that
/// import it.
fn shared(analysis: &Analysis, target: &Target) -> Target {
    match target {
        Target::Local { site } => analysis
            .resolved
            .exports
            .iter()
            .find(|export| export.span == *site)
            .map_or_else(|| target.clone(), |export| export.target.clone()),
        _ => target.clone(),
    }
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

/// A `textDocument/publishDiagnostics` notification; none for a URI
/// that does not parse.
fn publish(uri: &str, diagnostics: Vec<Diagnostic>) -> Option<Value> {
    let uri = uri.parse::<Uri>().ok()?;
    let params = PublishDiagnosticsParams {
        uri,
        diagnostics,
        version: None,
    };
    Some(json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": params,
    }))
}

#[cfg(all(test, windows))]
mod selected_path_tests {
    use super::*;

    #[test]
    fn selected_paths_keep_original_and_canonical_identity_without_io() {
        let selected = SelectedInterface {
            input: Interface {
                module: "probe".into(),
                path: PathBuf::from(r"D:\missing\link.fipi"),
            },
            canonical: PathBuf::from(r"\\?\D:\missing\target.fipi"),
        };
        for text in [
            "file:///D:/missing/link.fipi",
            "file:///D:/missing/target.fipi",
        ] {
            let path = uri::path(&text.parse().unwrap()).unwrap();
            assert!(selected.matches(&path));
        }
        assert!(uri::same_path(
            Path::new(r"\\?\D:\missing\link.fipi"),
            &selected.input.path
        ));
        assert!(!uri::same_path(&selected.input.path, &selected.canonical));
        assert!(!selected.matches(Path::new(r"D:\missing\unselected.fipi")));
    }
}

#[cfg(test)]
mod shared_diagnostic_tests {
    use super::*;

    fn server() -> Server {
        Server {
            formatting: None,
            host: Host::default(),
            host_dir: None,
            interface_base: Host::default(),
            interfaces: Vec::new(),
            reload_error: None,
            encoding: Encoding::Utf16,
            asked: Asked { inlay_hints: true },
            phase: Phase::Running,
            documents: BTreeMap::new(),
            analyses: RefCell::new(BTreeMap::new()),
        }
    }

    #[test]
    fn shared_severity_codes_map_to_all_four_wire_values() {
        let server = server();
        let mut analysis =
            Analysis::new("missing", None, &server.host, &|_| None);
        assert_eq!(analysis.common.len(), 1);
        let location = analysis.common[0].location.clone();
        let span = (location.span.start, location.span.end);
        let message = analysis.common[0].message.clone();
        for (severity, number) in [
            (fipe::analysis::Severity::Error, 1),
            (fipe::analysis::Severity::Warning, 2),
            (fipe::analysis::Severity::Information, 3),
            (fipe::analysis::Severity::Hint, 4),
        ] {
            analysis.common[0].severity = severity;
            let diagnostic = server.analysis_diagnostic(
                &analysis,
                "file:///shared-diagnostic.fipe",
                &analysis::RenderedDiagnostic {
                    span,
                    message: message.clone(),
                    common: Some(0),
                    additional: Vec::new(),
                },
            );
            let wire = serde_json::to_value(diagnostic).unwrap();
            assert_eq!(wire["severity"], number);
            assert_eq!(wire["code"], "resolve.unknown-name");
        }
    }

    #[test]
    fn imported_diagnostic_keeps_file_location_in_wire_related_information() {
        let server = server();
        let text = "use broken\nbroken.value";
        let file = "pub value: Integer = True";
        let mut analysis = Analysis::new(text, None, &server.host, &|_| None);
        let parsed = fipe::parse::parse_partial(fipe::lex::lex(file));
        let pairs = vec![(String::from("broken"), parsed.clone())];
        let origins =
            [(fipe::resolve::Origin::File(String::from("broken")), 1)];
        let snapshot = fipe::analysis::analyze(
            &analysis.module,
            &server.host.declarations,
            &pairs,
            fipe::analysis::Sources {
                texts: &[text, file],
                current: 0,
                origins: &origins,
                current_file: None,
            },
            fipe::analysis::Options::default(),
        )
        .unwrap();
        analysis.files.push(loader::File {
            stem: String::from("broken"),
            path: std::env::temp_dir().join("shared-diagnostic-broken.fipe"),
            text: String::from(file),
            module: parsed,
            read_error: None,
        });
        analysis.common = snapshot.diagnostics;
        analysis.diagnostic_sources = vec![Source::This, Source::File(0)];
        let common = analysis
            .common
            .iter()
            .find(|diagnostic| diagnostic.location.source == 1)
            .unwrap();
        let imported = common
            .related
            .iter()
            .find(|related| related.message == "imported here")
            .unwrap();
        let span = (imported.location.span.start, imported.location.span.end);
        let diagnostic = server.analysis_diagnostic(
            &analysis,
            "file:///shared-diagnostic-main.fipe",
            &analysis::RenderedDiagnostic {
                span,
                message: String::from("file error summary"),
                common: analysis
                    .common
                    .iter()
                    .position(|diagnostic| core::ptr::eq(diagnostic, common)),
                additional: Vec::new(),
            },
        );
        assert_eq!(
            diagnostic.code,
            Some(lsp_types::NumberOrString::String(common.code.into()))
        );
        let related = diagnostic.related_information.unwrap();
        assert!(related.iter().any(|item| {
            item.location.uri == uri::of(&analysis.files[0].path)
                && item.message == common.message
        }));
        assert!(related.iter().any(|item| item.message == "imported here"));
    }
    fn nested_analysis(server: &Server) -> Analysis {
        let path = std::env::temp_dir().join("shared-diagnostic-main.fipe");
        Analysis::new("use a", Some(&path), &server.host, &|path| match path
            .file_stem()
            .and_then(|stem| stem.to_str())
        {
            Some("a") => Some(String::from("use b")),
            Some("b") => Some(String::from(
                "pub first: Integer = True\npub second: I64 = 2.5",
            )),
            _ => None,
        })
    }

    #[test]
    fn nested_file_summary_uses_the_actual_reaching_import() {
        let server = server();
        let analysis = nested_analysis(&server);
        let rendered = analysis
            .rendered
            .iter()
            .find(|rendered| {
                rendered.common.iter().chain(&rendered.additional).any(
                    |index| analysis.common[*index].code == "type.not-exact",
                )
            })
            .unwrap();
        assert_eq!(rendered.span, (4, 5));
        let wire = server.analysis_diagnostic(
            &analysis,
            "file:///shared-diagnostic-main.fipe",
            rendered,
        );
        assert_eq!(
            wire.code,
            Some(lsp_types::NumberOrString::String(
                analysis.common[rendered.common.unwrap()].code.into(),
            ))
        );
        let related = wire.related_information.unwrap();
        let file = analysis.files.iter().find(|file| file.stem == "b").unwrap();
        assert!(related
            .iter()
            .any(|item| item.location.uri == uri::of(&file.path)));
    }

    #[test]
    fn same_use_diagnostics_keep_distinct_codes_despite_identical_summary_words(
    ) {
        let server = server();
        let mut analysis = nested_analysis(&server);
        for (_, message) in &mut analysis.diagnostics {
            *message = String::from("legacy wording changed");
        }
        let mut codes = std::collections::BTreeSet::new();
        let mut indices = std::collections::BTreeSet::new();
        for rendered in &mut analysis.rendered {
            rendered.message = String::from("identical presentation words");
        }
        for (index, common) in analysis.common.iter().enumerate() {
            let rendered = analysis::RenderedDiagnostic {
                span: (4, 5),
                message: String::from("identical presentation words"),
                common: Some(index),
                additional: Vec::new(),
            };
            if !["type.mismatch", "type.not-exact"].contains(&common.code) {
                continue;
            }
            assert_eq!(rendered.span, (4, 5));
            let wire = server.analysis_diagnostic(
                &analysis,
                "file:///shared-diagnostic-main.fipe",
                &rendered,
            );
            assert_eq!(
                wire.code,
                Some(lsp_types::NumberOrString::String(common.code.into()))
            );
            assert_eq!(wire.message, "identical presentation words");
            let file =
                analysis.files.iter().find(|file| file.stem == "b").unwrap();
            assert!(wire.related_information.unwrap().iter().any(|item| {
                item.location.uri == uri::of(&file.path)
                    && item.message == common.message
            }));
            codes.insert(common.code);
            indices.insert(index);
        }
        assert_eq!(
            codes,
            std::collections::BTreeSet::from([
                "type.mismatch",
                "type.not-exact"
            ])
        );
        assert_eq!(indices.len(), 2);
    }
    #[test]
    fn nested_file_wire_group_keeps_every_actual_related_error_once() {
        let server = server();
        let analysis = nested_analysis(&server);
        assert_eq!(analysis.diagnostics.len(), 1);
        assert!(analysis.diagnostics[0].1.ends_with("(and 1 more)"));
        assert_eq!(analysis.rendered.len(), 1);
        let rendered = &analysis.rendered[0];
        assert_eq!(rendered.span, (4, 5));
        assert_eq!(rendered.additional.len(), 1);
        let first = &analysis.common[rendered.common.unwrap()];
        let wire = server.analysis_diagnostic(
            &analysis,
            "file:///shared-diagnostic-main.fipe",
            rendered,
        );
        assert_eq!(
            wire.code,
            Some(lsp_types::NumberOrString::String(first.code.into()))
        );
        let related = wire.related_information.unwrap();
        for index in rendered.common.iter().chain(&rendered.additional) {
            let common = &analysis.common[*index];
            let source = &analysis.diagnostic_sources[common.location.source];
            let expected = server
                .location(
                    &analysis,
                    &"file:///shared-diagnostic-main.fipe".parse().unwrap(),
                    &(
                        source.clone(),
                        (common.location.span.start, common.location.span.end),
                    ),
                )
                .unwrap();
            assert!(related.iter().any(|item| {
                item.location == expected && item.message == common.message
            }));
        }
        assert_eq!(
            related
                .iter()
                .filter(|item| item.message == "imported here")
                .count(),
            1
        );
    }
}
