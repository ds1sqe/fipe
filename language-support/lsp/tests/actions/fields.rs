//! Rename and the record field labels that spell a name once or twice.

use std::{fs, path::Path};

use fipe_base::error::{cli, Entry};
use serde_json::{json, Value};

use super::common::{at, change, message, open, rename, uri};
use super::{exchange_with_encoding, refusal};

const NAMES: [&str; 6] = ["Shape", "result", "answer", "Point", "_", "r #"];
const ENCODINGS: [(&str, bool); 2] = [("utf-8", false), ("utf-16", true)];

/// The line and column of byte `offset`, counted in the encoding.
fn place(text: &str, offset: usize, utf16: bool) -> (u32, u32) {
    let line = text[..offset].matches('\n').count();
    let start = text[..offset].rfind('\n').map_or(0, |n| n + 1);
    let part = &text[start..offset];
    let column = if utf16 {
        part.encode_utf16().count()
    } else {
        part.len()
    };
    (line.try_into().unwrap(), column.try_into().unwrap())
}

/// The cursor at the start, inside and just after `word`, which is
/// written once in `text` after `before`.
fn cursors(text: &str, before: &str, word: &str) -> [usize; 3] {
    let start = text.find(before).unwrap() + before.len();
    [start, start + 2, start + word.len()]
}

fn refused(replies: &[Value], id: u64, entry: &Entry) {
    let reply = message(replies, id);
    assert_eq!(reply["error"]["code"], -32803, "{reply}");
    assert!(reply.get("result").is_none(), "{reply}");
    refusal(replies, id, entry);
}

fn named(replies: &[Value], id: u64, entry: &Entry) {
    let reply = message(replies, id);
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    refusal(replies, id, entry);
}

/// The ranges of every edit of reply `id`, in file name and range order.
fn edits(replies: &[Value], id: u64) -> Vec<(String, u64, u64)> {
    let reply = message(replies, id);
    let changes = reply["result"]["changes"].as_object().expect("edits");
    let mut found = Vec::new();
    for (address, list) in changes {
        let name = address.rsplit('/').next().unwrap().to_owned();
        for edit in list.as_array().unwrap() {
            assert!(edit["newText"].is_string());
            let start = &edit["range"]["start"];
            found.push((
                name.clone(),
                start["line"].as_u64().unwrap(),
                start["character"].as_u64().unwrap(),
            ));
        }
    }
    found.sort();
    found
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Ask for every name at each offset, returning the ids by cursor.
fn ask_all(
    messages: &mut Vec<Value>,
    script: &str,
    text: &str,
    offsets: &[usize],
    utf16: bool,
) -> Vec<(u64, &'static str)> {
    let mut asked = Vec::new();
    for offset in offsets {
        for name in NAMES {
            let id = messages.len() as u64;
            let site = place(text, *offset, utf16);
            messages.push(rename(id, script, site, name));
            asked.push((id, name));
        }
    }
    asked
}

/// Every name asked at the start, inside and after each of two labels.
fn label_requests(
    messages: &mut Vec<Value>,
    script: &str,
    text: &str,
    utf16: bool,
) -> Vec<u64> {
    let mut ids = Vec::new();
    // The label of the construction, then the label of the pattern.
    for before in ["\", Point { ", "\nPoint { "] {
        let offsets = cursors(text, before, "answer");
        for (id, _) in ask_all(messages, script, text, &offsets, utf16) {
            ids.push(id);
        }
    }
    ids
}

#[test]
fn a_separate_field_label_is_refused_and_selects_no_type() {
    let dir = scratch("separate-field");
    let script = uri(&dir.join("main.fipe"));
    for (encoding, utf16) in ENCODINGS {
        for end in ["\n", "\r\n"] {
            let text = format!(
                "type Point {{ answer: Integer }}{end}answer = 4{end}\
                 p = (\"é🌱\", Point {{ answer: answer }}){end}\
                 Point {{ answer: n }} = Point {{ answer: 4 }}{end}n{end}"
            );
            let mut messages = vec![open(&script, &text)];
            let labels = label_requests(&mut messages, &script, &text, utf16);
            let value = text.find(": answer }").unwrap() + 2;
            let site = place(&text, value, utf16);
            messages.push(rename(100, &script, site, "result"));
            messages.push(at(101, "textDocument/definition", &script, site));
            let binding = place(&text, text.find("n }").unwrap(), utf16);
            messages.push(rename(102, &script, binding, "m"));
            let replies =
                exchange_with_encoding(&messages, &json!({}), encoding);
            assert_eq!(labels.len(), 36);
            for request in labels {
                refused(&replies, request, &cli::LSP_RENAME_MEMBER);
            }
            let (line, column) = site;
            let declaration = ("main.fipe".to_owned(), 1, 0);
            let name = ("main.fipe".to_owned(), line.into(), column.into());
            assert_eq!(edits(&replies, 100), [declaration, name]);
            let target = &message(&replies, 101)["result"][0];
            assert_eq!(target["range"]["start"]["line"], 1);
            assert_eq!(edits(&replies, 102).len(), 2);
        }
    }
}

/// What every name gets from a cursor on a binding whose edits include
/// a shared name, or on one that does not.
fn expect_binding(replies: &[Value], asked: &[(u64, &str)], discards: bool) {
    for (id, name) in asked {
        match *name {
            "Shape" | "Point" | "r #" => {
                named(replies, *id, &cli::LSP_RENAME_NAME);
            }
            "_" if discards => named(replies, *id, &cli::LSP_RENAME_DISCARD),
            "result" | "_" => refused(replies, *id, &cli::LSP_RENAME_SHORTHAND),
            _ => assert_eq!(edits(replies, *id).len(), 2),
        }
    }
}

#[test]
fn a_shared_name_is_refused_at_the_cursor_and_in_the_edits() {
    let dir = scratch("shared-field");
    let script = uri(&dir.join("main.fipe"));
    let take = "type Point { answer: Integer }\n\
                p = (\"é🌱\", Point { answer: 4 })\n\
                Point { answer } = p.1\nanswer\n";
    let build = "type Point { answer: Integer }\nanswer = 4\n\
                 p = (\"é🌱\", Point { answer })\np.1.answer\n";
    for (encoding, utf16) in ENCODINGS {
        for end in ["\n", "\r\n"] {
            let take = take.replace('\n', end);
            let build = build.replace('\n', end);
            let mut messages = vec![open(&script, &take)];
            let label = cursors(&take, "\nPoint { ", "answer");
            let on_label =
                ask_all(&mut messages, &script, &take, &label, utf16);
            let used = [take.rfind("answer").unwrap()];
            let on_use = ask_all(&mut messages, &script, &take, &used, utf16);
            messages.push(change(&script, &build));
            let label = cursors(&build, "\", Point { ", "answer");
            let in_build =
                ask_all(&mut messages, &script, &build, &label, utf16);
            let value = [build.find("answer = 4").unwrap()];
            let on_value =
                ask_all(&mut messages, &script, &build, &value, utf16);
            let replies =
                exchange_with_encoding(&messages, &json!({}), encoding);
            for (id, _) in on_label.iter().chain(&in_build) {
                refused(&replies, *id, &cli::LSP_RENAME_SHORTHAND);
            }
            assert_eq!(on_label.len() + in_build.len(), 36);
            expect_binding(&replies, &on_use, false);
            expect_binding(&replies, &on_value, true);
        }
    }
}

#[test]
fn writing_both_names_lets_the_value_rename_with_the_same_meaning() {
    let dir = scratch("both-names");
    let script = uri(&dir.join("main.fipe"));
    let shared = "type Point { answer: Integer }\nanswer = 4\n\
                  p = Point { answer }\np.answer\n";
    let both = shared.replace("{ answer }", "{ answer: answer }");
    let replies = exchange_with_encoding(
        &[
            open(&script, shared),
            rename(1, &script, (1, 0), "result"),
            change(&script, &both),
            rename(2, &script, (1, 0), "result"),
            rename(3, &script, (2, 12), "result"),
            at(4, "textDocument/definition", &script, (3, 2)),
        ],
        &json!({}),
        "utf-8",
    );
    refused(&replies, 1, &cli::LSP_RENAME_SHORTHAND);
    // The declaration and the name after the colon, never the label.
    let expected = [
        ("main.fipe".to_owned(), 1, 0),
        ("main.fipe".to_owned(), 2, 20),
    ];
    assert_eq!(edits(&replies, 2), expected);
    assert_eq!(message(&replies, 3)["error"]["code"], -32803);
    refusal(&replies, 3, &cli::LSP_RENAME_MEMBER);
    assert!(message(&replies, 4)["result"].is_array());
}

#[test]
fn a_shared_name_in_another_script_refuses_a_rename_from_any_importer() {
    let dir = scratch("shared-importers");
    let lib = dir.join("lib.fipe");
    let entry = dir.join("entry.fipe");
    let also = dir.join("also.fipe");
    let both = "use lib.answer\ntype Point { answer: Integer }\n\
                p = Point { answer: answer }\np.answer\n";
    let shared = both.replace("{ answer: answer }", "{ answer }");
    let (library, second) = ("pub answer = 4\n", "use lib.answer\nanswer\n");
    fs::write(&lib, library).unwrap();
    fs::write(&entry, both).unwrap();
    fs::write(&also, second).unwrap();
    let (lib_uri, entry_uri, also_uri) = (uri(&lib), uri(&entry), uri(&also));
    // The open text of the importer differs from the text on disk.
    let replies = exchange_with_encoding(
        &[
            open(&lib_uri, library),
            open(&also_uri, second),
            open(&entry_uri, both),
            change(&entry_uri, &shared),
            rename(1, &lib_uri, (0, 4), "result"),
            rename(2, &entry_uri, (0, 8), "result"),
            rename(3, &also_uri, (1, 0), "result"),
            rename(4, &entry_uri, (2, 12), "answer"),
            rename(5, &also_uri, (1, 0), "answer"),
            change(&entry_uri, both),
            rename(6, &lib_uri, (0, 4), "result"),
            rename(7, &also_uri, (1, 0), "result"),
        ],
        &json!({}),
        "utf-8",
    );
    for id in [1, 2, 3] {
        refused(&replies, id, &cli::LSP_RENAME_SHORTHAND);
    }
    // The cursor on the shared name itself never changes its answer.
    refused(&replies, 4, &cli::LSP_RENAME_SHORTHAND);
    assert!(edits(&replies, 5).len() > 3);
    for id in [6, 7] {
        let names: Vec<_> =
            edits(&replies, id).into_iter().map(|edit| edit.0).collect();
        let files = ["also", "also", "entry", "entry", "lib"]
            .map(|n| format!("{n}.fipe"));
        assert_eq!(names, files);
    }
    assert_eq!(fs::read_to_string(&entry).unwrap(), both);
    assert_eq!(fs::read_to_string(&also).unwrap(), second);
    assert_eq!(fs::read_to_string(&lib).unwrap(), library);
}

#[test]
fn another_field_and_an_explicit_binding_keep_their_edits() {
    let dir = scratch("other-fields");
    let script = uri(&dir.join("main.fipe"));
    let text = "type Point { n: Integer, answer: Integer }\nn = 4\n\
                p = Point { n, answer: 9 }\nanswer = p.n\nanswer\n\
                Point { n: m, answer: k } = p\nm\n";
    let replies = exchange_with_encoding(
        &[
            open(&script, text),
            rename(1, &script, (3, 0), "result"),
            rename(2, &script, (6, 0), "result"),
            rename(3, &script, (1, 0), "q"),
            rename(4, &script, (5, 8), "q"),
        ],
        &json!({}),
        "utf-8",
    );
    assert_eq!(edits(&replies, 1).len(), 2);
    assert_eq!(edits(&replies, 2).len(), 2);
    refused(&replies, 3, &cli::LSP_RENAME_SHORTHAND);
    refused(&replies, 4, &cli::LSP_RENAME_MEMBER);
}

/// The message of the refusal of reply `id`.
fn detail(replies: &[Value], id: u64) -> String {
    let reply = message(replies, id);
    reply["error"]["message"].as_str().unwrap().to_owned()
}

#[test]
fn the_refusal_names_the_script_and_place_of_the_shared_name() {
    let dir = scratch("shared-place");
    let lib = dir.join("lib.fipe");
    let entry = dir.join("entry.fipe");
    let library = "pub answer = 4\n";
    let text = "use lib.answer\ntype Point { answer: Integer }\n\
                p = Point { answer }\np.answer\n";
    fs::write(&lib, library).unwrap();
    fs::write(&entry, text).unwrap();
    let (lib_uri, entry_uri) = (uri(&lib), uri(&entry));
    let replies = exchange_with_encoding(
        &[
            open(&lib_uri, library),
            open(&entry_uri, text),
            rename(1, &lib_uri, (0, 4), "result"),
            rename(2, &entry_uri, (0, 8), "result"),
        ],
        &json!({}),
        "utf-8",
    );
    refused(&replies, 1, &cli::LSP_RENAME_SHORTHAND);
    refused(&replies, 2, &cli::LSP_RENAME_SHORTHAND);
    for id in [1, 2] {
        let text = detail(&replies, id);
        let place = format!("in {} at line 3, column 13", entry.display());
        assert!(text.ends_with(&place), "{text}");
        assert!(text.contains("`answer` is also a record field name"));
    }
}

#[test]
fn the_column_of_the_shared_name_is_counted_in_the_encoding() {
    let dir = scratch("shared-column");
    let script = uri(&dir.join("main.fipe"));
    let text = "type Point { answer: Integer }\nanswer = 4\n\
                p = (\"é🌱\", Point { answer })\np.answer\n";
    for (encoding, column) in [("utf-8", 24), ("utf-16", 21)] {
        let replies = exchange_with_encoding(
            &[open(&script, text), rename(1, &script, (1, 0), "result")],
            &json!({}),
            encoding,
        );
        refused(&replies, 1, &cli::LSP_RENAME_SHORTHAND);
        let place = format!("at line 3, column {column}");
        assert!(detail(&replies, 1).ends_with(&place), "{encoding}");
    }
}
