use std::{fs, path::Path};

use fipe_base::error::{cli, Entry};
use serde_json::{json, Value};

use super::common::{at, change, end, find, message, open, rename, uri};
use super::{exchange, exchange_with_encoding, refusal};

fn refused(replies: &[Value], id: u64, entry: &Entry) {
    let reply = message(replies, id);
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    assert!(reply.get("result").is_none());
    refusal(replies, id, entry);
}

#[test]
fn a_public_binding_keeps_its_four_sites_after_a_refusal() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("replacement");
    fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("lib.fipe");
    let main = dir.join("main.fipe");
    let disk = "# earlier text\n";
    fs::write(&lib, disk).unwrap();
    fs::write(&main, disk).unwrap();
    let library = uri(&lib);
    let script = uri(&main);
    let edit = |line: u32, start: u32| {
        json!({"newText": "_v", "range": {
            "start": {"line": line, "character": start},
            "end": {"line": line, "character": start + 3}
        }})
    };
    for (encoding, column) in [("utf-8", 18), ("utf-16", 15)] {
        for end in ["\n", "\r\n"] {
            let source = format!("pub inc = n => n + 1{end}");
            let text = format!(
                "use lib.inc{end}pair = (\"é🌱\", inc 2){end}inc 3{end}"
            );
            for (doc, site) in [(&library, (0, 4)), (&script, (1, column))] {
                let replies = exchange_with_encoding(
                    &[
                        open(&library, disk),
                        change(&library, &source),
                        open(&script, disk),
                        change(&script, &text),
                        rename(1, doc, site, "step # note"),
                        rename(2, doc, site, "step\r\n\u{2028}"),
                        rename(3, doc, site, "_"),
                        rename(4, doc, site, "_v"),
                        at(5, "textDocument/definition", &script, (1, column)),
                    ],
                    &json!({}),
                    encoding,
                );
                refused(&replies, 1, &cli::LSP_RENAME_NAME);
                refused(&replies, 2, &cli::LSP_RENAME_NAME);
                let detail = &message(&replies, 2)["error"]["message"];
                assert!(detail.as_str().unwrap().contains(r"step\r\n\u{2028}"));
                refused(&replies, 3, &cli::LSP_RENAME_DISCARD);
                assert_eq!(
                    message(&replies, 4)["result"]["changes"],
                    json!({
                        &library: [edit(0, 4)],
                        &script: [edit(0, 8), edit(1, column), edit(2, 0)]
                    })
                );
                let target = &message(&replies, 5)["result"][0];
                assert_eq!(target["uri"], library);
                assert_eq!(target["range"], edit(0, 4)["range"]);
            }
        }
    }
    assert_eq!(fs::read_to_string(lib).unwrap(), disk);
    assert_eq!(fs::read_to_string(main).unwrap(), disk);
}

#[test]
fn an_underscore_discards_only_a_name_pattern() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("binding");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("lib.fipe"), "pub inc = n => n + 1\n").unwrap();
    let script = uri(&dir.join("main.fipe"));
    for text in [
        "v = 4\nv\n",
        "v: Integer = 4\nv\n",
        "apply = v => v + 1\napply 3\n",
        "apply = n => {\n    v = n + 1\n    v\n}\napply 3\n",
        "(v, rest) = (4, 0)\nv\n",
        "v = 4\n",
    ] {
        for (offset, _) in text.match_indices('v') {
            let site = end(&text[..offset]);
            let replies =
                exchange(&[open(&script, text), rename(1, &script, site, "_")]);
            refused(&replies, 1, &cli::LSP_RENAME_DISCARD);
        }
    }
    for text in [
        "use lib as v\nv.inc 3\n",
        "use lib.inc as v\nv 3\n",
        "apply = n (v = 1) => n + v\napply 3\n",
    ] {
        let last = end(&text[..text.rfind('v').unwrap()]);
        let replies = exchange(&[
            open(&script, text),
            rename(1, &script, find(text, "v"), "_"),
            rename(2, &script, last, "_"),
        ]);
        let changes = &message(&replies, 1)["result"]["changes"];
        assert_eq!(changes, &message(&replies, 2)["result"]["changes"]);
        assert_eq!(changes.as_object().unwrap().len(), 1);
        let edits = changes[&script].as_array().unwrap();
        assert_eq!(edits.len(), 2);
        assert!(edits.iter().all(|edit| edit["newText"] == "_"));
    }
}

#[test]
fn an_existing_underscore_still_reports_the_conflict_first() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("earlier-name");
    fs::create_dir_all(&dir).unwrap();
    let lib = uri(&dir.join("lib.fipe"));
    let main = uri(&dir.join("main.fipe"));
    let replies = exchange(&[
        open(&lib, "pub value = 4\n"),
        open(&main, "use lib.value\n_ = 13\nvalue\n"),
        rename(1, &lib, (0, 4), "_"),
        rename(2, &main, (2, 0), "_"),
    ]);
    for (id, place) in [(1, "an affected file"), (2, "this file")] {
        refused(&replies, id, &cli::LSP_RENAME_CONFLICT);
        let detail = &message(&replies, id)["error"]["message"];
        assert!(detail.as_str().unwrap().ends_with(place), "{detail}");
    }
}
