//! Request dispatch, initialization and updates to documents and the host.

#![deny(clippy::wildcard_enum_match_arm)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use fipe_base::error::cli;
use fipe_host::display_path;
use lsp_types::{
    CodeActionParams, CompletionParams, Diagnostic, DocumentFormattingParams,
    DocumentSymbolParams, GotoDefinitionParams, HoverParams, InlayHintParams,
    ReferenceParams, RenameParams, SignatureHelpParams, Uri,
    WorkspaceSymbolParams,
};
use serde_json::{json, Value};

use super::{
    diagnostic, format, initialize_declaration_files, labelled, loader,
    position, publish, uri, Answer, DeclarationFile, DeclarationFileError,
    Encoding, Host, Phase, ReloadFailure, SelectedDeclarationFile, Server,
};
use crate::loader::DeclarationFileProblem;

/// Keep the location and entry of every declaration in the selected file.
fn declaration_file_diagnostics(
    error: &DeclarationFileError,
    encoding: Encoding,
) -> Vec<Diagnostic> {
    let DeclarationFileProblem::Declarations { text, errors } = &error.reason
    else {
        return error
            .entry()
            .into_iter()
            .map(|entry| diagnostic(entry, error.to_string()))
            .collect();
    };
    let context = error.input.context(loader::visible_path);
    errors
        .iter()
        .map(|declaration| {
            let (site, message) = declaration.diagnostic(text);
            let range = site.map_or_else(Default::default, |span| {
                position::range(text, (span.start, span.end), encoding)
            });
            Diagnostic {
                range,
                ..diagnostic(
                    declaration.reason.entry(),
                    format!("{context}: {message}"),
                )
            }
        })
        .collect()
}

impl SelectedDeclarationFile {
    fn resolve(input: DeclarationFile) -> Result<Self, (i64, String)> {
        let canonical =
            std::fs::canonicalize(&input.path).map_err(|error| {
                let context =
                    input.context(|path| display_path(path).into_owned());
                let reason = labelled(
                    &cli::LSP_RESOLVE_INTERFACE,
                    format_args!("cannot resolve: {error}"),
                );
                (-32602, format!("{context}: {reason}"))
            })?;
        Ok(Self { input, canonical })
    }
}

impl Server {
    pub(super) fn request(&mut self, method: &str, params: Value) -> Answer {
        match (self.phase, method) {
            (Phase::Waiting, "initialize") => self.initialize(&params),
            (Phase::Waiting, _) => Err((
                -32002,
                labelled(
                    &cli::LSP_NOT_INITIALIZED,
                    "the server is not initialized",
                ),
            )),
            (Phase::ShutDown, _) => Err((
                -32600,
                labelled(&cli::LSP_SHUTDOWN, "the server is shut down"),
            )),
            (Phase::Running, "initialize") => Err((
                -32600,
                labelled(
                    &cli::LSP_INITIALIZED,
                    "the server is already initialized",
                ),
            )),
            (Phase::Running, "shutdown") => {
                self.phase = Phase::ShutDown;
                Ok(Value::Null)
            }
            (Phase::Running, _) => self.query(method, params),
        }
    }

    fn query(&self, method: &str, params: Value) -> Answer {
        let invalid = |error| {
            (
                -32602,
                labelled(
                    &cli::LSP_PARAMS,
                    format_args!("invalid params for {method}: {error}"),
                ),
            )
        };
        match method {
            "textDocument/definition" => {
                let params: GotoDefinitionParams =
                    serde_json::from_value(params).map_err(invalid)?;
                Ok(self.definition(&params.text_document_position_params))
            }
            "textDocument/references" => {
                let params: ReferenceParams =
                    serde_json::from_value(params).map_err(invalid)?;
                Ok(self.references(
                    &params.text_document_position,
                    params.context.include_declaration,
                ))
            }
            "textDocument/hover" => {
                let params: HoverParams =
                    serde_json::from_value(params).map_err(invalid)?;
                Ok(self.hover(&params.text_document_position_params))
            }
            "textDocument/completion" => {
                let params: CompletionParams =
                    serde_json::from_value(params).map_err(invalid)?;
                Ok(self.completion(&params.text_document_position))
            }
            "textDocument/rename" => {
                let params: RenameParams =
                    serde_json::from_value(params).map_err(invalid)?;
                self.rename(&params)
            }
            "textDocument/signatureHelp" => {
                let params: SignatureHelpParams =
                    serde_json::from_value(params).map_err(invalid)?;
                Ok(self.signature_help(&params.text_document_position_params))
            }
            "textDocument/documentSymbol" => {
                let params: DocumentSymbolParams =
                    serde_json::from_value(params).map_err(invalid)?;
                Ok(self.document_symbols(&params.text_document.uri))
            }
            "workspace/symbol" => {
                let params: WorkspaceSymbolParams =
                    serde_json::from_value(params).map_err(invalid)?;
                Ok(self.workspace_symbols(&params.query))
            }
            "textDocument/inlayHint" => {
                let params: InlayHintParams =
                    serde_json::from_value(params).map_err(invalid)?;
                Ok(self.inlay_hints(&params))
            }
            "textDocument/codeAction" => {
                let params: CodeActionParams =
                    serde_json::from_value(params).map_err(invalid)?;
                Ok(self.code_actions(&params))
            }
            "textDocument/formatting" => {
                let params: DocumentFormattingParams =
                    serde_json::from_value(params).map_err(invalid)?;
                self.formatting(&params.text_document.uri)
            }
            _ => Err((
                -32601,
                labelled(
                    &cli::LSP_UNSUPPORTED,
                    format_args!("method not found: {method}"),
                ),
            )),
        }
    }

    fn initialize(&mut self, params: &Value) -> Answer {
        format::apply_for_request(
            &mut format::Options::default(),
            params["initializationOptions"].get("formatting"),
        )
        .map_err(|message| (-32602, message))?;
        let declaration_files = initialize_declaration_files(params)?;
        let selected_host = params["initializationOptions"].get("host");
        let host_dir = match selected_host {
            None => self.host_dir.clone(),
            Some(Value::String(path)) if !path.is_empty() => {
                Some(PathBuf::from(path))
            }
            Some(_) => {
                return Err((
                    -32602,
                    labelled(
                        &cli::LSP_HOST,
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
                        |path| display_path(path).into_owned()
                    ),
                    base.errors.join("; ")
                ),
            ));
        }
        let host = base
            .with_declaration_files(&declaration_files)
            .map_err(|error| (-32602, error.refusal()))?;
        let selected = declaration_files
            .into_iter()
            .map(SelectedDeclarationFile::resolve)
            .collect::<Result<Vec<_>, (i64, String)>>()?;
        self.formatting =
            params["initializationOptions"].get("formatting").cloned();
        self.declaration_file_base = base;
        self.declaration_files = selected;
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

    pub(super) fn selected_declaration_file(
        &self,
        uri: &str,
    ) -> Option<&SelectedDeclarationFile> {
        let path = uri.parse::<Uri>().ok().and_then(|uri| uri::path(&uri))?;
        self.declaration_files
            .iter()
            .find(|selected| selected.matches(&path))
    }

    pub(super) fn declaration_file_buffer<'a>(
        &'a self,
        selected: &SelectedDeclarationFile,
    ) -> Result<Option<(&'a str, &'a str)>, DeclarationFileError> {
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
                    return Err(DeclarationFileError {
                        input: selected.input.clone(),
                        reason: DeclarationFileProblem::Buffers {
                            first: prior_uri.to_owned(),
                            second: uri.clone(),
                        },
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

    fn declaration_file_candidate(&self) -> Result<Host, DeclarationFileError> {
        let mut buffers = BTreeMap::new();
        for selected in &self.declaration_files {
            if std::fs::canonicalize(&selected.input.path)
                .is_ok_and(|path| path != selected.canonical)
            {
                return Err(DeclarationFileError {
                    input: selected.input.clone(),
                    reason: DeclarationFileProblem::TargetChanged,
                });
            }
            if let Some((_, text)) = self.declaration_file_buffer(selected)? {
                buffers.insert(selected.input.path.clone(), text.to_owned());
            }
        }
        let inputs: Vec<_> = self
            .declaration_files
            .iter()
            .map(|selected| selected.input.clone())
            .collect();
        self.declaration_file_base
            .with_declaration_files_open(&inputs, &|path| {
                buffers.get(path).cloned()
            })
    }

    fn declaration_file_error_uri(&self, input: &DeclarationFile) -> String {
        let selected = self
            .declaration_files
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

    fn reload_declaration_files(&mut self) -> Vec<Value> {
        let mut published = Vec::new();
        if let Some(prior) = self.reload_error.take() {
            published.extend(publish(&prior.uri, Vec::new()));
        }
        match self.declaration_file_candidate() {
            Ok(candidate) => self.host = candidate,
            Err(error) => {
                let uri = self.declaration_file_error_uri(&error.input);
                self.reload_error = Some(ReloadFailure { error, uri });
            }
        }
        self.analyses.borrow_mut().clear();
        for uri in self.documents.keys() {
            if self.selected_declaration_file(uri).is_some() {
                published.extend(publish(uri, Vec::new()));
            } else {
                published.extend(self.diagnose(uri));
            }
        }
        if let Some(failure) = &self.reload_error {
            let diagnostics =
                declaration_file_diagnostics(&failure.error, self.encoding);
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
                        .any(|uri| {
                            self.selected_declaration_file(uri).is_some()
                        })
                });
            if selected {
                return self.reload_declaration_files();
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
        if self.selected_declaration_file(&uri).is_some() {
            let mut published = Vec::new();
            if method == "textDocument/didClose" {
                published.extend(publish(&uri, Vec::new()));
            }
            published.extend(self.reload_declaration_files());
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
