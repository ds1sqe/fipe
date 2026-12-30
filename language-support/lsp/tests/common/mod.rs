#![allow(dead_code)]

use std::io::Cursor;
use std::path::{Path, PathBuf};

use fipe_lsp::{serve, transport, Options};
use serde_json::{json, Value};

/// The repository the package sits in.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// The tests' target directory, written with the platform's separator
/// only. The variable may hold `/` on Windows, where the server shows
/// a path it reads from a URI with `\`.
pub fn target_tmp() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
        .components()
        .collect()
}

/// Writes a file in `dir` whose name is the given bytes. Gives `None`,
/// after saying so, only where macOS refuses a name that is not UTF-8
/// (os error 92, "Illegal byte sequence"); any other error stops the test.
#[cfg(unix)]
pub fn file_named_by_bytes(
    dir: &Path,
    name: &[u8],
    text: &str,
) -> Option<PathBuf> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let path = dir.join(OsStr::from_bytes(name));
    match std::fs::write(&path, text) {
        Ok(()) => Some(path),
        Err(refused)
            if cfg!(target_os = "macos")
                && refused.raw_os_error() == Some(92) =>
        {
            eprintln!(
                "skipped: the file system refuses the name {}: {refused}",
                path.display()
            );
            None
        }
        Err(refused) => panic!("{}: {refused}", path.display()),
    }
}

pub fn uri(path: &Path) -> String {
    fipe_lsp::uri::of(path).as_str().to_string()
}

pub fn open(uri: &str, text: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "method": "textDocument/didOpen",
        "params": {"textDocument": {
            "uri": uri, "languageId": "fipe", "version": 1, "text": text,
        }},
    })
}

pub fn at(
    id: u64,
    method: &str,
    uri: &str,
    (line, character): (u32, u32),
) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": method,
        "params": {
            "textDocument": {"uri": uri},
            "position": {"line": line, "character": character},
        },
    })
}

pub fn rename(id: u64, uri: &str, at: (u32, u32), name: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "textDocument/rename",
        "params": {
            "textDocument": {"uri": uri},
            "position": {"line": at.0, "character": at.1},
            "newName": name,
        },
    })
}

pub fn references(
    id: u64,
    uri: &str,
    position: (u32, u32),
    declaration: bool,
) -> Value {
    let mut message = at(id, "textDocument/references", uri, position);
    message["params"]["context"] = json!({ "includeDeclaration": declaration });
    message
}

pub fn message(replies: &[Value], id: u64) -> &Value {
    replies
        .iter()
        .find(|message| message["id"] == id)
        .unwrap_or_else(|| panic!("no reply {id}: {replies:?}"))
}

/// The (line, character) of the end of `text`.
pub fn end(text: &str) -> (u32, u32) {
    let line = text.matches('\n').count();
    let start = text.rfind('\n').map_or(0, |at| at + 1);
    (
        u32::try_from(line).unwrap(),
        u32::try_from(text.len() - start).unwrap(),
    )
}

/// The (line, character) of the first `needle` in `text`, in bytes.
pub fn find(text: &str, needle: &str) -> (u32, u32) {
    let at = text.find(needle).unwrap_or_else(|| panic!("no {needle}"));
    let line = text[..at].matches('\n').count();
    let start = text[..at].rfind('\n').map_or(0, |n| n + 1);
    (
        u32::try_from(line).unwrap(),
        u32::try_from(at - start).unwrap(),
    )
}

/// The labels a completion at the end of `text` offers.
pub fn labels(
    exchange: fn(&[Value]) -> Vec<Value>,
    path: &Path,
    text: &str,
) -> Vec<String> {
    let uri = uri(path);
    let replies = exchange(&[
        open(&uri, text),
        at(1, "textDocument/completion", &uri, end(text)),
    ]);
    message(&replies, 1)["result"]
        .as_array()
        .unwrap_or_else(|| panic!("{replies:?}"))
        .iter()
        .map(|item| item["label"].as_str().unwrap().to_string())
        .collect()
}

/// The first result of request `id`, as JSON.
pub fn result(replies: &[Value], id: u64) -> &Value {
    &message(replies, id)["result"]
}

/// Every message the server writes for `messages`, after an
/// `initialize` offering UTF-8, with the conformance host and
/// `options` as the initialization options' other keys.
pub fn exchange_with(options: &Value, messages: &[Value]) -> Vec<Value> {
    let mut input = Vec::new();
    let mut initialization =
        json!({ "host": root().join("tests/fixtures/host") });
    if let (Some(into), Some(from)) =
        (initialization.as_object_mut(), options.as_object())
    {
        for (key, value) in from {
            into.insert(key.clone(), value.clone());
        }
    }
    let initialize = json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {
            "capabilities": {"general": {"positionEncodings": ["utf-8"]}},
            "initializationOptions": initialization,
        },
    });
    let tail = [
        json!({"jsonrpc": "2.0", "id": 999, "method": "shutdown"}),
        json!({"jsonrpc": "2.0", "method": "exit"}),
    ];
    for message in std::iter::once(&initialize).chain(messages).chain(&tail) {
        transport::write(&mut input, message).unwrap();
    }
    let mut output = Vec::new();
    serve(&mut Cursor::new(input), &mut output, &Options::default()).unwrap();
    let mut read = Cursor::new(output);
    let mut replies = Vec::new();
    while let Some(message) = transport::read(&mut read).unwrap() {
        replies.push(message);
    }
    replies
}

pub fn exchange(messages: &[Value]) -> Vec<Value> {
    exchange_with(&json!({}), messages)
}

pub fn change(uri: &str, text: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "method": "textDocument/didChange",
        "params": {
            "textDocument": {"uri": uri, "version": 2},
            "contentChanges": [{"text": text}],
        },
    })
}
