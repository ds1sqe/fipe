//! Scripted sessions: requests in, responses and events out, through
//! the session the binary runs and through the binary over stdio.

use fipe_dap::{
    protocol::{self, Incoming},
    session::{Control, Session},
};
use serde_json::{json, Value};
use std::{
    io::{BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

mod common;

use common::{expected, root};

// Keep sibling spawns from inheriting the reader being deliberately closed.
static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn substituted(text: &str, root: &str) -> String {
    let encoded = serde_json::to_string(root).unwrap();
    text.replace("${ROOT}", &encoded[1..encoded.len() - 1])
}

/// The scripted session `tests/sessions/<name>.json`.
fn script(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/sessions")
        .join(format!("{name}.json"));
    serde_json::from_str(&substituted(
        &std::fs::read_to_string(path).unwrap(),
        root().to_str().unwrap(),
    ))
    .unwrap()
}

/// Every message the session sends for `requests`, in order.
fn drive(requests: &[Value]) -> Vec<Value> {
    let mut session = Session::default();
    let mut sent = Vec::new();
    for request in requests {
        let control = session.handle(request);
        session.settle();
        sent.extend(session.out.take());
        if control == Control::Exit {
            break;
        }
    }
    sent
}

fn events(sent: &[Value]) -> Vec<&Value> {
    sent.iter().filter(|m| m["type"] == "event").collect()
}

/// The text of the output events of `category`: `console` for the
/// trace's lines, `stdout` and `stderr` for the program's output.
fn outputs<'a>(sent: &'a [Value], category: &str) -> Vec<&'a str> {
    events(sent)
        .into_iter()
        .filter(|e| e["event"] == "output" && e["body"]["category"] == category)
        .map(|e| e["body"]["output"].as_str().unwrap())
        .collect()
}

fn launch(arguments: Value) -> Vec<Value> {
    let mut launch =
        json!({ "seq": 2, "type": "request", "command": "launch" });
    launch["arguments"] = arguments;
    drive(&[
        json!({ "seq": 1, "type": "request", "command": "initialize" }),
        launch,
        json!({ "seq": 3, "type": "request", "command": "configurationDone" }),
    ])
}

/// The launch response of a session over `arguments`, and its events.
fn refused_launch(arguments: Value) -> (Value, Vec<Value>) {
    let sent = launch(arguments);
    let response = sent
        .iter()
        .find(|m| m["command"] == "launch")
        .expect("a launch response")
        .clone();
    let events = events(&sent).into_iter().cloned().collect();
    (response, events)
}

fn framed(body: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

/// A fresh directory under the test target for `name`.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[path = "sessions/back.rs"]
mod back;
#[path = "sessions/hosts.rs"]
mod hosts;
#[path = "sessions/launch.rs"]
mod launch;
#[path = "sessions/malformed.rs"]
mod malformed;
#[path = "sessions/registered.rs"]
mod registered;
#[path = "sessions/replay.rs"]
mod replay;
#[path = "sessions/sleep.rs"]
mod sleep;
#[path = "sessions/sources.rs"]
mod sources;
#[path = "sessions/stdio.rs"]
mod stdio;
#[path = "sessions/stepping.rs"]
mod stepping;
