//! A language server for Fipe: diagnostics from every stage, go to
//! definition, references, hover, completion, signature help, document and
//! workspace symbols, inlay hints, code actions, rename and formatting. The
//! server holds no parser, resolver or checker of its own; it asks the
//! pipeline crates and presents their answers.
//!
//! One thread reads requests from a byte stream and answers each in
//! turn, analysing a whole document again on every change.

pub mod actions;
pub mod analysis;
pub mod format;
mod hover;
pub mod loader;
pub mod position;
mod queries;
mod renaming;
mod requests;
pub mod transport;
pub mod uri;
pub mod words;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use fipe_base::error::{cli, Entry};
use lsp_types::{
    Diagnostic, DiagnosticSeverity, NumberOrString, PublishDiagnosticsParams,
    Uri,
};
use serde_json::{json, Value};

use analysis::{Analysis, Source};
use fipe_semantic::{
    decl,
    resolve::{self, Origin, Target},
};
use loader::{DeclarationFile, DeclarationFileError, Host};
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
struct SelectedDeclarationFile {
    input: DeclarationFile,
    canonical: PathBuf,
}

impl SelectedDeclarationFile {
    fn matches(&self, path: &Path) -> bool {
        uri::same_path(path, &self.input.path)
            || uri::same_path(path, &self.canonical)
    }
}

struct ReloadFailure {
    error: DeclarationFileError,
    uri: String,
}

/// The server's state between messages.
struct Server {
    formatting: Option<Value>,
    host: Host,
    host_dir: Option<PathBuf>,
    declaration_file_base: Host,
    declaration_files: Vec<SelectedDeclarationFile>,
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

/// Serve requests until `exit` or the end of `input`. Return whether
/// the client shut the server down first. Request errors go to `output`.
///
/// ```
/// use fipe_lsp::{serve, transport, Options};
/// let mut input = &b"Content-Length: 2\r\n\r\n{}"[..];
/// let mut output = Vec::new();
/// assert!(!serve(&mut input, &mut output, &Options::default()).unwrap());
/// let reply = transport::read(&mut output.as_slice()).unwrap().unwrap();
/// assert_eq!(reply["error"]["code"], -32600);
/// assert_eq!(reply["error"]["message"],
///     "error[CLI131] cli.lsp.method: invalid request: expected a string method");
/// ```
///
/// # Errors
/// Returns an I/O error if reading or writing fails or a header is
/// invalid, including a missing or unreadable final `Content-Length`.
pub fn serve(
    input: &mut impl BufRead,
    output: &mut impl Write,
    options: &Options,
) -> io::Result<bool> {
    serve_with_entry(input, output, options).map_err(|(_, error)| error)
}

/// Serve as in [`serve`], retaining the cause of a transport error.
///
/// ```
/// use fipe_lsp::{serve_with_entry, Options};
/// let mut input = &b"X: 1\r\n\r\n"[..];
/// let (entry, error) =
///     serve_with_entry(&mut input, &mut Vec::new(), &Options::default()).unwrap_err();
/// assert_eq!(entry.code, "cli.lsp.missing-length");
/// assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
/// ```
///
/// # Errors
/// The catalogue entry and original I/O error for a read, header or write
/// that ends the session. Request errors go to the client in replies.
#[deny(clippy::wildcard_enum_match_arm)]
pub fn serve_with_entry(
    input: &mut impl BufRead,
    output: &mut impl Write,
    options: &Options,
) -> Result<bool, (&'static Entry, io::Error)> {
    let mut server = Server {
        formatting: None,
        host: loader::host(options.host.as_deref()),
        host_dir: options.host.clone(),
        declaration_file_base: Host::default(),
        declaration_files: Vec::new(),
        reload_error: None,
        encoding: Encoding::Utf16,
        asked: Asked { inlay_hints: true },
        phase: Phase::Waiting,
        documents: BTreeMap::new(),
        analyses: RefCell::new(BTreeMap::new()),
    };
    let mut send = |message: &Value| {
        transport::write(output, message)
            .map_err(|error| (&cli::LSP_WRITE, error))
    };
    while let Some(frame) = transport::frame_with_entry(input)? {
        let message = match frame {
            Frame::Message(message) => message,
            Frame::TooLong(length) => {
                let text = labelled(
                    &cli::LSP_BODY_SIZE,
                    format_args!("a message of {length} bytes is too long"),
                );
                send(&error(&Value::Null, -32700, &text))?;
                continue;
            }
            Frame::Unparsable(reason) => {
                let text = labelled(
                    &cli::LSP_JSON,
                    format_args!("parse error: {reason}"),
                );
                send(&error(&Value::Null, -32700, &text))?;
                continue;
            }
        };
        let id = message.get("id").cloned();
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // A response from the client, or no message at all.
            if message.get("result").is_none() && message.get("error").is_none()
            {
                let id = id.unwrap_or(Value::Null);
                let text = labelled(
                    &cli::LSP_METHOD,
                    "invalid request: expected a string method",
                );
                send(&error(&id, -32600, &text))?;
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
                send(&reply)?;
            }
            None if server.phase == Phase::Running => {
                for published in server.notification(method, &params) {
                    send(&published)?;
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

/// Request refusals carry the label in their message. Publications have
/// separate code and id fields and keep their original detail.
fn labelled(entry: &Entry, detail: impl std::fmt::Display) -> String {
    format!("{}: {}", entry.label(), decl::visible(&detail.to_string()))
}

fn initialize_declaration_files(
    params: &Value,
) -> Result<Vec<loader::DeclarationFile>, (i64, String)> {
    if params["initializationOptions"].get("interfaces").is_some() {
        return Err((
            -32602,
            labelled(
                &cli::LSP_INTERFACES,
                "the setting interfaces is now named declarations",
            ),
        ));
    }
    let mut declaration_files = Vec::new();
    if let Some(selected) = params["initializationOptions"].get("declarations")
    {
        let selected = selected.as_array().ok_or_else(|| {
            (
                -32602,
                labelled(&cli::LSP_INTERFACES, "declarations must be an array"),
            )
        })?;
        for entry in selected {
            let module = entry.get("module").and_then(Value::as_str);
            let path = entry.get("path").and_then(Value::as_str);
            let (Some(module), Some(path)) = (module, path) else {
                return Err((
                    -32602,
                    labelled(
                        &cli::LSP_INTERFACE,
                        "each declaration file requires string module and path",
                    ),
                ));
            };
            declaration_files.push(loader::DeclarationFile {
                module: module.to_owned(),
                path: PathBuf::from(path),
            });
        }
    }
    Ok(declaration_files)
}

/// A file holding the prelude's source, which has none of its own on
/// disk, so a client can open a prelude declaration: written once per
/// server version under the system's temporary directory.
fn prelude_file() -> Option<PathBuf> {
    let dir = std::env::temp_dir()
        .join(format!("fipe-lsp-{}", env!("CARGO_PKG_VERSION")));
    let path = dir.join("prelude.fipe");
    let source = decl::prelude_source();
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

/// Every publication takes its code and id from one catalogue entry.
fn diagnostic(entry: &Entry, message: String) -> Diagnostic {
    Diagnostic {
        severity: Some(DiagnosticSeverity::ERROR),
        source: Some(String::from("fipe")),
        code: Some(NumberOrString::String(entry.code.into())),
        data: Some(json!({ "id": entry.id })),
        message,
        ..Diagnostic::default()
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
#[path = "selected_path_tests.rs"]
mod selected_path_tests;

#[cfg(test)]
#[path = "shared_diagnostic_tests.rs"]
mod shared_diagnostic_tests;
