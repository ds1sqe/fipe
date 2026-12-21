//! Offline metadata selection, reloads and editor responses.

mod common;

use common::uri;
use fipe_check::check;
use fipe_hir::hir;
use fipe_lex::lex;
use fipe_lsp::{
    loader::{self, DeclarationFile, DeclarationFileProblem, Host},
    serve, transport, Options,
};
use fipe_parse::parse;
use fipe_semantic::decl;
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Cursor, Write},
    path::{Path, PathBuf},
};

fn directory(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("lsp-declarations-{name}"));
    if path.exists() {
        fs::remove_dir_all(&path).unwrap();
    }
    fs::create_dir_all(&path).unwrap();
    path.canonicalize().unwrap()
}
fn input(module: &str, path: &Path) -> DeclarationFile {
    DeclarationFile {
        module: module.to_owned(),
        path: path.to_owned(),
    }
}
fn initialize(id: u64, options: &Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"initialize","params":{
        "capabilities":{"general":{"positionEncodings":["utf-8"]}},"initializationOptions":options}})
}
fn open(path: &Path, text: &str) -> Value {
    common::open(&uri(path), text)
}
fn at(id: u64, method: &str, path: &Path, line: u32, character: u32) -> Value {
    common::at(id, method, &uri(path), (line, character))
}
fn response(messages: &[Value], id: u64) -> &Value {
    messages.iter().find(|m| m["id"] == id).unwrap()
}
fn exchange(messages: &[Value], options: &Options, writer: &mut impl Write) {
    let mut framed = Vec::new();
    for message in messages {
        transport::write(&mut framed, message).unwrap();
    }
    transport::write(
        &mut framed,
        &json!({"jsonrpc":"2.0","id":999,"method":"shutdown"}),
    )
    .unwrap();
    transport::write(&mut framed, &json!({"jsonrpc":"2.0","method":"exit"}))
        .unwrap();
    assert!(serve(&mut Cursor::new(framed), writer, options).unwrap());
}
fn decode(bytes: Vec<u8>) -> Vec<Value> {
    let mut cursor = Cursor::new(bytes);
    let mut messages = Vec::new();
    while let Some(message) = transport::read(&mut cursor).unwrap() {
        messages.push(message);
    }
    messages
}
fn run(messages: &[Value]) -> Vec<Value> {
    let mut bytes = Vec::new();
    exchange(messages, &Options::default(), &mut bytes);
    decode(bytes)
}

enum DiskEdit {
    Write(PathBuf, Vec<u8>),
    Remove(PathBuf),
    #[cfg(unix)]
    Relink(PathBuf, PathBuf),
}

struct ScriptedOutput {
    bytes: Vec<u8>,
    edits: Vec<(u64, Vec<DiskEdit>)>,
}
impl Write for ScriptedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        if let Ok(message) = serde_json::from_slice::<Value>(bytes) {
            if let Some(index) =
                self.edits.iter().position(|(id, _)| message["id"] == *id)
            {
                for edit in self.edits.remove(index).1 {
                    match edit {
                        DiskEdit::Write(path, bytes) => fs::write(path, bytes)?,
                        DiskEdit::Remove(path) => fs::remove_file(path)?,
                        #[cfg(unix)]
                        DiskEdit::Relink(path, target) => {
                            fs::remove_file(&path)?;
                            std::os::unix::fs::symlink(target, path)?;
                        }
                    }
                }
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn scripted(
    messages: &[Value],
    edits: Vec<(u64, Vec<DiskEdit>)>,
    options: &Options,
) -> Vec<Value> {
    let mut writer = ScriptedOutput {
        bytes: Vec::new(),
        edits,
    };
    exchange(messages, options, &mut writer);
    assert!(writer.edits.is_empty());
    decode(writer.bytes)
}
fn changed(path: &Path, text: &str) -> Value {
    common::change(&uri(path), text)
}
fn close(path: &Path) -> Value {
    json!({"jsonrpc":"2.0","method":"textDocument/didClose","params":{"textDocument":{"uri":uri(path)}}})
}
fn watched(uri: &str, kind: u32) -> Value {
    json!({"jsonrpc":"2.0","method":"workspace/didChangeWatchedFiles","params":{"changes":[{"uri":uri,"type":kind}]}})
}
fn diagnostics_before<'a>(
    messages: &'a [Value],
    id: u64,
    path: &Path,
) -> &'a Value {
    let end = messages.iter().position(|m| m["id"] == id).unwrap();
    &messages[..end]
        .iter()
        .rev()
        .find(|m| {
            m["method"] == "textDocument/publishDiagnostics"
                && m["params"]["uri"] == uri(path)
        })
        .unwrap()["params"]["diagnostics"]
}
fn no_location(messages: &[Value], id: u64) {
    let value = &response(messages, id)["result"];
    assert!(value.is_null() || value == &json!([]), "{id}: {value}");
}
fn stale(messages: &[Value], id: u64, client: &Path) {
    let diagnostics = diagnostics_before(messages, id, client);
    assert!(
        diagnostics.as_array().unwrap().iter().any(|d| d["message"]
            .as_str()
            .unwrap()
            .contains("using last accepted declaration file metadata")),
        "{diagnostics}"
    );
}

#[path = "../../../tests/fixtures/inspection/standard.rs"]
mod inspection;

#[path = "declarations/completion.rs"]
mod completion;
#[path = "declarations/hover.rs"]
mod hover;
#[path = "declarations/inspection_view.rs"]
mod inspection_view;
#[path = "declarations/reload.rs"]
mod reload;
#[path = "declarations/resources.rs"]
mod resources;
#[path = "declarations/selection.rs"]
mod selection;
#[path = "declarations/symbols.rs"]
mod symbols;
