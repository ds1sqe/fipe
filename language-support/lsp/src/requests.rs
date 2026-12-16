//! Request dispatch, initialization and updates to documents and the host.

use std::collections::BTreeMap;
use std::path::PathBuf;

use lsp_types::{
    CodeActionParams, CompletionParams, Diagnostic, DiagnosticSeverity,
    DocumentFormattingParams, DocumentSymbolParams, GotoDefinitionParams,
    HoverParams, InlayHintParams, ReferenceParams, RenameParams,
    SignatureHelpParams, Uri, WorkspaceSymbolParams,
};
use serde_json::{json, Value};

use super::{
    decl, format, initialize_interfaces, invalid, loader, position, publish,
    uri, Answer, Encoding, Host, Interface, InterfaceError, Phase, ReloadError,
    ReloadFailure, SelectedInterface, Server,
};
use crate::loader::InterfaceProblem;

impl Server {
    pub(super) fn request(&mut self, method: &str, params: Value) -> Answer {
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
                        |path| decl::visible(&path.to_string_lossy())
                            .into_owned()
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
                                decl::visible(&input.module),
                                decl::visible(&input.path.to_string_lossy())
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

    pub(super) fn selected_interface(
        &self,
        uri: &str,
    ) -> Option<&SelectedInterface> {
        let path = uri.parse::<Uri>().ok().and_then(|uri| uri::path(&uri))?;
        self.interfaces
            .iter()
            .find(|selected| selected.matches(&path))
    }

    pub(super) fn interface_buffer<'a>(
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
                    .map(|error| {
                        let (site, message) = error.diagnostic(text);
                        let entry = error.reason.entry();
                        Diagnostic {
                            range: site.map_or_else(Default::default, |span| {
                                position::range(
                                    text,
                                    (span.start, span.end),
                                    self.encoding,
                                )
                            }),
                            code: Some(lsp_types::NumberOrString::String(
                                entry.code.into(),
                            )),
                            data: Some(json!({ "id": entry.id })),
                            severity: Some(DiagnosticSeverity::ERROR),
                            source: Some(String::from("fipe")),
                            message: format!(
                                "interface {} ({}): {message}",
                                decl::visible(&input.module),
                                decl::visible(&input.path.to_string_lossy())
                            ),
                            ..Diagnostic::default()
                        }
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
    pub(super) fn notification(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Vec<Value> {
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
}
