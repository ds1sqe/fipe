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

use lsp_types::{Diagnostic, PublishDiagnosticsParams, Uri};
use serde_json::{json, Value};

use analysis::{Analysis, Source};
use fipe_semantic::{
    decl,
    resolve::{self, Origin, Target},
};
use loader::{Host, Interface, InterfaceError};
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
