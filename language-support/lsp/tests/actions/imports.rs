#[cfg(unix)]
#[path = "imports/declarations.rs"]
mod declarations;
#[path = "imports/members.rs"]
mod members;

use std::fs;
use std::path::{Path, PathBuf};

use fipe_base::error::cli;
use serde_json::{json, Value};

use super::common::{
    at, change, exchange_with, message, open, references, rename, uri,
};
use super::{edited, exchange, exchange_with_encoding, refusal};

fn file(folder: &Path, name: &str, text: &str) -> PathBuf {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

/// Writes a file whose name is the given bytes. A file system that refuses
/// names that are not UTF-8 (APFS) gives `None`, after saying so.
#[cfg(unix)]
fn file_named_by_bytes(dir: &Path, name: &[u8], text: &str) -> Option<PathBuf> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    fs::create_dir_all(dir).unwrap();
    let path = dir.join(OsStr::from_bytes(name));
    let Err(refused) = fs::write(&path, text) else {
        return Some(path);
    };
    // An ordinary name must still work, or the error is not about the name.
    fs::write(dir.join("ordinary.fipe"), text).unwrap();
    fs::remove_file(dir.join("ordinary.fipe")).unwrap();
    eprintln!("skipped: the file system refuses {name:?}: {refused}");
    None
}

fn changes(replies: &[Value], id: u64) -> &Value {
    let response = message(replies, id);
    assert!(response.get("error").is_none(), "{response}");
    &response["result"]["changes"]
}

fn close(doc: &str) -> Value {
    json!({
        "jsonrpc":"2.0", "method":"textDocument/didClose",
        "params":{"textDocument":{"uri":doc}}
    })
}

fn score(line: u32, start: u32) -> Value {
    json!({"newText":"score", "range":{
        "start":{"line":line,"character":start},
        "end":{"line":line,"character":start + 5}
    }})
}

#[test]
fn each_script_uses_its_open_address_and_ranges_until_close() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("import-uris");
    let owner = uri(&file(&dir, "lib.fipe", "pub total = 4\n"));
    let text = "use lib.total\ntotal\n";
    let caller = uri(&file(&dir, "entry.fipe", text));
    let disk = "use lib.total\nscore = 8\ntotal\n";
    let peer = uri(&file(&dir, "second.fipe", disk));
    let library = owner.replace("lib.fipe", "%6Cib.fipe");
    let other = peer.replace("second.fipe", "%73econd.fipe");
    for entry in [
        caller.replacen("file:///", "file://localhost/", 1),
        caller.replace("entry.fipe", "%65ntry.fipe"),
    ] {
        for (encoding, column) in [("utf-8", 18), ("utf-16", 15)] {
            let replies = exchange_with_encoding(
                &[
                    open(&entry, text),
                    change(
                        &entry,
                        "# New editor line here\nuse lib.total\ntotal\n",
                    ),
                    open(&library, "# In the editor\npub total = 4\n"),
                    open(&other, disk),
                    rename(1, &entry, (1, 13), "score"),
                    change(
                        &other,
                        "use lib.total\r\npair = (\"é🌱\", total)\r\n",
                    ),
                    rename(2, &entry, (1, 13), "_"),
                    rename(3, &entry, (1, 13), "score"),
                    rename(4, &library, (1, 9), "score"),
                    close(&other),
                    rename(5, &entry, (2, 0), "score"),
                    close(&library),
                    open(&other, text),
                    rename(6, &entry, (2, 0), "score"),
                ],
                &json!({}),
                encoding,
            );
            refusal(&replies, 1, &cli::LSP_RENAME_CONFLICT);
            refusal(&replies, 2, &cli::LSP_RENAME_DISCARD);
            assert_eq!(
                changes(&replies, 3),
                &json!({
                    &entry:[score(1, 8), score(2, 0)],
                    &library:[score(1, 4)],
                    &other:[score(0, 8), score(1, column)]
                })
            );
            assert_eq!(changes(&replies, 4), changes(&replies, 3));
            refusal(&replies, 5, &cli::LSP_RENAME_CONFLICT);
            assert_eq!(
                changes(&replies, 6),
                &json!({
                    &entry:[score(1, 8), score(2, 0)],
                    &owner:[score(0, 4)],
                    &other:[score(0, 8), score(1, 0)]
                })
            );
        }
    }
}

#[test]
fn a_request_prefers_its_own_buffer_then_the_usual_file_uri() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("two-spellings");
    let lib = uri(&file(&dir, "lib.fipe", "pub total = 4\n"));
    let entry = uri(&dir.join("entry.fipe"));
    let first = lib.replace("lib.fipe", "%6Cib.fipe");
    let second = lib.replace("lib.fipe", "l%69b.fipe");
    let replies = exchange(&[
        open(&second, "# a\n# b\npub total = 4\n"),
        open(&first, "# a\npub total = 4\n"),
        open(&lib, "pub total = 4\n"),
        open(&entry, "use lib.total\ntotal\n"),
        rename(1, &entry, (1, 0), "score"),
        rename(2, &second, (2, 4), "score"),
        close(&lib),
        rename(3, &entry, (0, 8), "score"),
        close(&first),
        rename(4, &entry, (0, 8), "score"),
    ]);
    for (id, address, line) in [
        (1, &lib, 0),
        (2, &second, 2),
        (3, &first, 1),
        (4, &second, 2),
    ] {
        assert_eq!(
            changes(&replies, id),
            &json!({
                address:[score(line, 4)],
                &entry:[score(0, 8), score(1, 0)]
            })
        );
    }
}

#[test]
fn a_companion_owner_and_its_child_can_both_be_unsaved() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("open-companion");
    let entry = uri(&file(&dir, "entry.fipe", "use kit.total\ntotal\n"));
    let kit = uri(&dir.join("kit.fipe")).replace("kit.fipe", "%6Bit.fipe");
    let part = uri(&dir.join("kit/part.fipe")).replacen(
        "file:///",
        "file://localhost/",
        1,
    );
    let peer = uri(&dir.join("peer.fipe")).replace("peer.fipe", "%70eer.fipe");
    let replies = exchange(&[
        open(&entry, "use kit.total\ntotal\n"),
        open(&part, "pub total = 4\n"),
        open(&kit, "pub use self.part.total\n"),
        open(&peer, "use kit\nkit.total\n"),
        rename(1, &entry, (0, 13), "score"),
        rename(2, &part, (0, 9), "score"),
        rename(3, &kit, (0, 23), "score"),
        rename(4, &peer, (1, 9), "score"),
    ]);
    for id in 1..=4 {
        assert_eq!(
            changes(&replies, id),
            &json!({
                &part:[score(0, 4)],
                &kit:[score(0, 18)],
                &entry:[score(0, 8), score(1, 0)],
                &peer:[score(1, 4)]
            })
        );
    }
}

#[test]
fn only_script_roots_contribute_other_edits_or_conflicts() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("script-roots");
    let lib = uri(&file(&dir, "lib.fipe", "pub total = 4\n"));
    let entry = uri(&file(&dir, "entry.fipe", "use lib.total\ntotal\n"));
    let selected = file(&dir, "api.fipi", "pub sample: Integer\n");
    let api = uri(&selected);
    let options =
        json!({"declarations":[{"module":"service","path":selected}]});
    let notes = uri(&dir.join("notes.txt"));
    let peer = uri(&dir.join("peer.fipe"));
    let replies = exchange_with(
        &options,
        &[
            open(&lib, "pub total = 4\n"),
            open(&entry, "use lib.total\ntotal\n"),
            open(&api, "use lib.total\npub score: Integer\n"),
            rename(1, &api, (0, 8), "score"),
            rename(2, &lib, (0, 4), "score"),
            rename(3, &entry, (0, 8), "score"),
            references(4, &lib, (0, 4), true),
            open(&notes, "use lib.total\nscore = 9\ntotal\n"),
            change(&api, "use lib.total\nscore = 7\ntotal\n"),
            rename(5, &lib, (0, 4), "score"),
            rename(6, &entry, (0, 8), "score"),
            open(&peer, "use lib.total\nscore = 5\ntotal\n"),
            rename(7, &entry, (0, 8), "score"),
            close(&peer),
            rename(8, &entry, (0, 8), "score"),
        ],
    );
    refusal(&replies, 1, &cli::LSP_DOCUMENT);
    for id in [2, 3, 5, 6, 8] {
        assert_eq!(
            changes(&replies, id),
            &json!({
                &lib:[score(0, 4)], &entry:[score(0, 8), score(1, 0)]
            })
        );
    }
    assert!(message(&replies, 4)["result"]
        .as_array()
        .unwrap()
        .iter()
        .any(|location| location["uri"] == api));
    refusal(&replies, 7, &cli::LSP_RENAME_CONFLICT);
}

#[cfg(unix)]
#[test]
fn a_path_needing_an_edit_must_have_its_own_file_uri() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("path-bytes");
    let lib = uri(&file(&dir, "lib.fipe", "pub total = 4\npub other = 9\n"));
    let entry = uri(&file(&dir, "entry.fipe", "use lib.total\ntotal\n"));
    let Some(path) = file_named_by_bytes(
        &dir,
        b"letter \xc3\xa9\\\t\n\xff.fipe",
        "use lib.total\nscore = 7\ntotal\n",
    ) else {
        return;
    };
    let peer = uri(&file(&dir, "letter é\\\t\n�.fipe", "unrelated = 4\n"));
    let replies = exchange(&[
        open(&lib, "pub total = 4\npub other = 9\n"),
        open(&entry, "use lib.total\ntotal\n"),
        open(&peer, "unrelated = 4\n"),
        rename(1, &entry, (1, 5), "score"),
        rename(2, &lib, (0, 4), "score"),
        rename(3, &entry, (1, 5), "_"),
        rename(4, &lib, (0, 4), "score #"),
        change(&peer, "use lib.total\nscore = 7\ntotal\n"),
        rename(5, &lib, (0, 4), "score"),
    ]);
    for id in [1, 2] {
        let reply = message(&replies, id);
        assert!(reply.get("result").is_none(), "{reply}");
        assert_eq!(reply["error"]["code"], -32803);
        refusal(&replies, id, &cli::LSP_RENAME_PATH);
        let detail = reply["error"]["message"].as_str().unwrap();
        assert!(detail.starts_with("error[CLI155] cli.lsp.rename-path: "));
        assert!(detail.ends_with(fipe_host::display_path(&path).as_ref()));
    }
    refusal(&replies, 3, &cli::LSP_RENAME_DISCARD);
    refusal(&replies, 4, &cli::LSP_RENAME_NAME);
    refusal(&replies, 5, &cli::LSP_RENAME_CONFLICT);

    fs::write(&path, "use lib.other\nscore = 7\nother\n").unwrap();
    let replies = exchange(&[
        open(&entry, "use lib.total\ntotal\n"),
        open(&peer, "# Open\nuse lib.total\ntotal\n"),
        rename(6, &entry, (0, 8), "score"),
    ]);
    assert_eq!(
        changes(&replies, 6),
        &json!({
            &lib:[score(0, 4)],
            &entry:[score(0, 8), score(1, 0)],
            &peer:[score(1, 8), score(2, 0)]
        })
    );
}

#[test]
fn a_record_import_and_the_declaration_change_the_same_sites() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("record-import");
    let definition = "pub type Point { pub x: Integer }\n";
    let lib = file(&dir, "lib.fipe", definition);
    let text = "use lib.[Point]\np: Point = Point { x: 4 }\nPoint { x } = p\n\
                type Wrap<Point> { pub item: Point }\nx\n";
    let main = file(&dir, "main.fipe", text);
    let client = "use lib.Point as Point\np: Point = Point 4\np.x\n";
    let peer = file(&dir, "peer.fipe", client);
    let replies = exchange(&[
        open(&uri(&lib), definition),
        open(&uri(&main), text),
        rename(1, &uri(&lib), (0, 9), "Shape"),
        rename(2, &uri(&main), (0, 14), "Shape"),
        rename(3, &uri(&main), (1, 3), "Shape"),
        rename(4, &uri(&main), (1, 11), "Shape"),
        rename(5, &uri(&main), (2, 0), "Shape"),
        open(&uri(&peer), client),
        rename(6, &uri(&peer), (0, 8), "Shape"),
        rename(7, &uri(&peer), (1, 11), "Local"),
    ]);
    for id in 2..=6 {
        assert_eq!(changes(&replies, id), changes(&replies, 1));
    }
    assert_eq!(
        edited(&replies, 1, &lib),
        definition.replace("Point", "Shape")
    );
    assert_eq!(
        edited(&replies, 1, &main),
        text.replacen("Point", "Shape", 4)
    );
    assert_eq!(
        edited(&replies, 1, &peer),
        client.replacen("Point", "Shape", 1)
    );
    assert_eq!(changes(&replies, 7).as_object().unwrap().len(), 1);
    assert_eq!(
        edited(&replies, 7, &peer),
        "use lib.Point as Local\np: Local = Local 4\np.x\n"
    );
}

#[test]
fn another_importer_can_rule_out_a_name_or_contribute_open_edits() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("open-importer");
    let lib = uri(&file(&dir, "lib.fipe", "pub answer = 4\n"));
    let entry = "use lib.answer\nanswer\n";
    let main = uri(&file(&dir, "main.fipe", entry));
    let disk = "# An earlier version\n";
    let peer = file(&dir, "peer.fipe", disk);
    let other = uri(&peer);
    file(&dir, "apart.fipe", "pub answer = 4\n");
    file(&dir, "one.fipe", "use apart.answer\nstep = 9\nanswer\n");
    let edit = |line: u32, start: u32| {
        json!({"newText": "step", "range": {
            "start": {"line": line, "character": start},
            "end": {"line": line, "character": start + 6}
        }})
    };
    for (encoding, column) in [("utf-8", 18), ("utf-16", 15)] {
        for ending in ["\n", "\r\n"] {
            let next = "use lib.[answer]\npair = (\"é🌱\", answer)\nanswer\n"
                .replace('\n', ending);
            let replies = exchange_with_encoding(
                &[
                    open(&main, entry),
                    open(&other, disk),
                    change(&other, "use lib.answer\nstep = 8\nanswer\n"),
                    rename(1, &main, (0, 8), "step"),
                    rename(2, &main, (1, 6), "step"),
                    change(&other, &next),
                    rename(3, &main, (0, 8), "_"),
                    rename(4, &main, (0, 8), "step"),
                    at(5, "textDocument/definition", &main, (1, 6)),
                ],
                &json!({}),
                encoding,
            );
            for id in [1, 2, 3] {
                let reply = message(&replies, id);
                assert!(reply.get("result").is_none(), "{reply}");
                assert_eq!(reply["error"]["code"], -32602);
            }
            refusal(&replies, 1, &cli::LSP_RENAME_CONFLICT);
            refusal(&replies, 2, &cli::LSP_RENAME_CONFLICT);
            refusal(&replies, 3, &cli::LSP_RENAME_DISCARD);
            assert_eq!(
                changes(&replies, 4),
                &json!({
                    &lib: [edit(0, 4)],
                    &main: [edit(0, 8), edit(1, 0)],
                    &other: [edit(0, 9), edit(1, column), edit(2, 0)]
                })
            );
            let location = &message(&replies, 5)["result"][0];
            assert_eq!(location["uri"], lib);
            assert_eq!(location["range"], edit(0, 4)["range"]);
        }
    }
    assert_eq!(fs::read_to_string(peer).unwrap(), disk);
}

#[test]
fn a_public_alias_follows_the_file_that_named_it() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("alias-owner");
    let lib = file(&dir, "lib.fipe", "pub value = 4\n");
    let alias = "pub use lib.value as value\n";
    let middle = file(&dir, "middle.fipe", alias);
    let exported = "pub use middle.value\n";
    let bridge = file(&dir, "bridge.fipe", exported);
    let entry = "use bridge.value as count\ncount\n";
    let main = file(&dir, "main.fipe", entry);
    let client = "use middle as source\nsource.value\n";
    let peer = file(&dir, "peer.fipe", client);
    let replies = exchange(&[
        open(&uri(&bridge), exported),
        rename(1, &uri(&bridge), (0, 20), "step # note"),
        rename(2, &uri(&bridge), (0, 20), "step"),
        open(&uri(&peer), client),
        rename(3, &uri(&peer), (1, 7), "step"),
        open(&uri(&middle), alias),
        rename(4, &uri(&middle), (0, 21), "step"),
        open(&uri(&main), entry),
        rename(5, &uri(&main), (0, 11), "step"),
    ]);
    refusal(&replies, 1, &cli::LSP_RENAME_NAME);
    for id in 3..=5 {
        assert_eq!(changes(&replies, id), changes(&replies, 2));
    }
    assert_eq!(changes(&replies, 2).as_object().unwrap().len(), 4);
    assert_eq!(edited(&replies, 2, &lib), "pub value = 4\n");
    assert_eq!(edited(&replies, 2, &middle), "pub use lib.value as step\n");
    assert_eq!(edited(&replies, 2, &bridge), "pub use middle.step\n");
    assert_eq!(
        edited(&replies, 2, &main),
        "use bridge.step as count\ncount\n"
    );
    assert_eq!(
        edited(&replies, 2, &peer),
        "use middle as source\nsource.step\n"
    );
}

#[test]
fn a_companion_and_its_public_module_alias_have_different_owners() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("child-import");
    let child = file(&dir, "pack/part.fipe", "pub value = 4\n");
    let owner = file(&dir, "pack.fipe", "pub use self.part as support\n");
    let entry = "use pack\npack.support.value\n";
    let main = file(&dir, "main.fipe", entry);
    let client = "use pack.support as local\nlocal.value\n";
    let peer = file(&dir, "peer.fipe", client);
    let replies = exchange(&[
        open(&uri(&main), entry),
        rename(1, &uri(&main), (1, 5), "kit"),
        rename(2, &uri(&main), (1, 13), "answer"),
    ]);
    assert_eq!(edited(&replies, 1, &child), "pub value = 4\n");
    assert_eq!(edited(&replies, 1, &owner), "pub use self.part as kit\n");
    assert_eq!(edited(&replies, 1, &main), "use pack\npack.kit.value\n");
    assert_eq!(
        edited(&replies, 1, &peer),
        "use pack.kit as local\nlocal.value\n"
    );
    assert_eq!(edited(&replies, 2, &child), "pub answer = 4\n");
    assert_eq!(
        edited(&replies, 2, &owner),
        "pub use self.part as support\n"
    );
    assert_eq!(
        edited(&replies, 2, &main),
        "use pack\npack.support.answer\n"
    );
    assert_eq!(
        edited(&replies, 2, &peer),
        "use pack.support as local\nlocal.answer\n"
    );
}

#[test]
fn a_named_constructor_has_its_own_declaration_even_with_the_type_name() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sum-import");
    let definition = "pub type Light { Light, Dark }\n";
    let lib = file(&dir, "lib.fipe", definition);
    let text = "use lib\np: lib.Light = lib.Light\n4\n";
    let main = file(&dir, "main.fipe", text);
    let replies = exchange(&[
        open(&uri(&main), text),
        rename(1, &uri(&main), (1, 7), "Day"),
        rename(2, &uri(&main), (1, 19), "Day"),
        open(&uri(&lib), definition),
        rename(3, &uri(&lib), (0, 9), "Day"),
        rename(4, &uri(&lib), (0, 17), "Day"),
    ]);
    assert_eq!(changes(&replies, 1), changes(&replies, 3));
    assert_eq!(changes(&replies, 2), changes(&replies, 4));
    assert_eq!(edited(&replies, 1, &lib), "pub type Day { Light, Dark }\n");
    assert_eq!(
        edited(&replies, 1, &main),
        "use lib\np: lib.Day = lib.Light\n4\n"
    );
    assert_eq!(edited(&replies, 2, &lib), "pub type Light { Day, Dark }\n");
    assert_eq!(
        edited(&replies, 2, &main),
        "use lib\np: lib.Light = lib.Day\n4\n"
    );
}

#[test]
fn a_grouped_import_keeps_the_other_constructor_when_the_type_changes() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("grouped-type");
    let definition = "pub type Light { Light, Dark }\n";
    let lib = file(&dir, "lib.fipe", definition);
    let text = "use lib.[Light, Dark]\np: Light = Dark\n4\n";
    let main = file(&dir, "main.fipe", text);
    let replies = exchange(&[
        open(&uri(&lib), definition),
        rename(1, &uri(&lib), (0, 9), "Day"),
        open(&uri(&main), text),
        rename(2, &uri(&main), (1, 3), "Day"),
        rename(3, &uri(&main), (0, 16), "Night"),
    ]);
    assert_eq!(changes(&replies, 1), changes(&replies, 2));
    assert_eq!(edited(&replies, 1, &lib), "pub type Day { Light, Dark }\n");
    assert_eq!(edited(&replies, 1, &main), text.replace("Light", "Day"));
    assert_eq!(
        edited(&replies, 3, &lib),
        definition.replace("Dark", "Night")
    );
    assert_eq!(edited(&replies, 3, &main), text.replace("Dark", "Night"));
}

const LIGHT: &str = "pub type Light { Light, Dark }\n";
const QUALIFIED: &str = "use lib\np: lib.Light = lib.Light\n4\n";

fn shared_import(replies: &[Value], id: u64) {
    let reply = message(replies, id);
    assert!(reply.get("result").is_none(), "{reply}");
    assert_eq!(reply["error"]["code"], -32803);
    refusal(replies, id, &cli::LSP_RENAME_IMPORT);
    assert_eq!(
        reply["error"]["message"],
        "error[CLI156] cli.lsp.rename-import: one import needs the name \
         `Light` for both a type and a constructor"
    );
}

#[test]
fn each_import_follows_only_the_declaration_its_script_uses() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("separate-names");
    let lib = file(&dir, "lib.fipe", LIGHT);
    let main = file(&dir, "entry.fipe", QUALIFIED);
    let typed = "use lib.[Light, Dark]\np: Light = Dark\n4\n";
    let as_type = file(&dir, "typed.fipe", typed);
    let built = "use lib.Light\np = Light\n4\n";
    let as_value = file(&dir, "built.fipe", built);
    let replies = exchange(&[
        open(&uri(&main), QUALIFIED),
        rename(1, &uri(&main), (1, 12), "Day"),
        rename(2, &uri(&main), (1, 24), "Day"),
        open(&uri(&as_type), typed),
        open(&uri(&as_value), built),
        open(&uri(&lib), LIGHT),
        rename(3, &uri(&as_type), (0, 9), "Day"),
        rename(4, &uri(&as_value), (0, 13), "Day"),
        rename(5, &uri(&lib), (0, 9), "Day"),
        rename(6, &uri(&lib), (0, 17), "Day"),
        change(
            &uri(&as_value),
            "use lib.Light\ntype Day { n: Integer }\np = Light\n4\n",
        ),
        rename(7, &uri(&main), (1, 7), "Day"),
        rename(8, &uri(&main), (1, 19), "Day"),
    ]);
    for id in [3, 5, 7] {
        assert_eq!(changes(&replies, id), changes(&replies, 1));
    }
    for id in [4, 6] {
        assert_eq!(changes(&replies, id), changes(&replies, 2));
    }
    assert_eq!(changes(&replies, 1).as_object().unwrap().len(), 3);
    assert_eq!(changes(&replies, 2).as_object().unwrap().len(), 3);
    assert_eq!(edited(&replies, 1, &lib), "pub type Day { Light, Dark }\n");
    assert_eq!(edited(&replies, 1, &as_type), typed.replace("Light", "Day"));
    assert_eq!(edited(&replies, 1, &as_value), built);
    assert_eq!(edited(&replies, 2, &lib), "pub type Light { Day, Dark }\n");
    assert_eq!(edited(&replies, 2, &as_type), typed);
    assert_eq!(
        edited(&replies, 2, &as_value),
        built.replace("Light", "Day")
    );
    refusal(&replies, 8, &cli::LSP_RENAME_CONFLICT);
}

#[test]
fn a_shared_import_needs_qualified_uses_before_renaming_either_name() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("one-import");
    let lib = uri(&file(&dir, "lib.fipe", LIGHT));
    let text = "use lib.Light\np: Light = Light\n4\n";
    let main = uri(&file(&dir, "entry.fipe", text)).replacen(
        "file:///",
        "file://localhost/",
        1,
    );
    let replies = exchange(&[
        open(&lib, LIGHT),
        open(&main, text),
        rename(1, &main, (0, 13), "Day "),
        rename(2, &main, (0, 13), "Day"),
        rename(3, &main, (1, 3), "Day"),
        rename(4, &main, (1, 11), "Day"),
        rename(5, &lib, (0, 9), "Day"),
        rename(6, &lib, (0, 17), "Day"),
        rename(7, &main, (1, 3), "Light"),
        change(&main, QUALIFIED),
        rename(8, &main, (1, 7), "Day"),
        rename(9, &main, (1, 19), "Day"),
        close(&main),
        rename(10, &lib, (0, 9), "Day"),
    ]);
    refusal(&replies, 1, &cli::LSP_RENAME_NAME);
    for id in [2, 3, 4, 5, 6, 10] {
        shared_import(&replies, id);
    }
    assert!(changes(&replies, 7).get(&main).is_some());
    for (id, start) in [(8, 7), (9, 19)] {
        assert_eq!(
            changes(&replies, id)[&main],
            json!([{"newText":"Day","range":{
                "start":{"line":1,"character":start},
                "end":{"line":1,"character":start + 5}
            }}])
        );
    }
}

#[test]
fn distinct_aliases_and_module_paths_can_use_different_declarations() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("two-aliases");
    let lib = file(&dir, "lib.fipe", LIGHT);
    let text = "use lib.[Light as Tag, Light as Form]\np: Tag = Form\n4\n";
    let entry = file(&dir, "entry.fipe", text);
    let typed =
        "use lib.Light\nuse lib as source\np: Light = source.Light\n4\n";
    let peer = file(&dir, "peer.fipe", typed);
    let replies = exchange(&[
        open(&uri(&entry), text),
        rename(1, &uri(&entry), (0, 9), "Day"),
        rename(2, &uri(&entry), (0, 23), "Day"),
        open(&uri(&peer), typed),
        rename(3, &uri(&peer), (0, 13), "Day"),
        rename(4, &uri(&peer), (2, 21), "Day"),
    ]);
    assert_eq!(changes(&replies, 1), changes(&replies, 3));
    assert_eq!(changes(&replies, 2), changes(&replies, 4));
    assert_eq!(edited(&replies, 1, &lib), "pub type Day { Light, Dark }\n");
    assert_eq!(edited(&replies, 2, &lib), "pub type Light { Day, Dark }\n");
    assert_eq!(
        edited(&replies, 1, &entry),
        text.replace("Light as Tag", "Day as Tag")
    );
    assert_eq!(
        edited(&replies, 2, &entry),
        text.replace("Light as Form", "Day as Form")
    );
    assert_eq!(
        edited(&replies, 1, &peer),
        typed.replacen("Light", "Day", 2)
    );
    assert_eq!(
        edited(&replies, 2, &peer),
        typed.replace("source.Light", "source.Day")
    );
}

#[test]
fn public_aliases_join_the_uses_of_one_import_across_clients() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("public-uses");
    let lib = file(&dir, "lib.fipe", LIGHT);
    let public = "pub use lib.Light as Local\n";
    let bridge = file(&dir, "bridge.fipe", public);
    let further = "pub use bridge.Local as Name\n";
    let more = file(&dir, "more.fipe", further);
    let typed = "use more.Name\nuse lib.Dark\np: Name = Dark\n4\n";
    let entry = file(&dir, "entry.fipe", typed);
    let peer = uri(&dir.join("peer.fipe")).replace("peer.fipe", "%70eer.fipe");
    let replies = exchange(&[
        open(&uri(&bridge), public),
        rename(1, &uri(&bridge), (0, 17), "Day"),
        open(&peer, "use more as source\np = source.Name\n4\n"),
        rename(2, &uri(&bridge), (0, 12), "Day"),
        open(&uri(&lib), LIGHT),
        rename(3, &uri(&lib), (0, 9), "Day"),
        rename(4, &uri(&lib), (0, 17), "Day"),
        rename(5, &uri(&bridge), (0, 21), "Day"),
        close(&peer),
        rename(6, &uri(&lib), (0, 9), "Day"),
    ]);
    assert_eq!(changes(&replies, 1), changes(&replies, 6));
    assert_eq!(changes(&replies, 1).as_object().unwrap().len(), 2);
    assert_eq!(edited(&replies, 1, &lib), "pub type Day { Light, Dark }\n");
    assert_eq!(edited(&replies, 1, &bridge), "pub use lib.Day as Local\n");
    for id in [2, 3, 4] {
        shared_import(&replies, id);
    }
    assert_eq!(changes(&replies, 5).as_object().unwrap().len(), 2);
    assert_eq!(edited(&replies, 5, &bridge), "pub use lib.Light as Day\n");
    assert_eq!(edited(&replies, 5, &more), "pub use bridge.Day as Name\n");
    assert_eq!(edited(&replies, 5, &entry), typed);
}

#[test]
fn a_public_import_can_export_the_module_for_both_clients() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("public-module");
    let lib = file(&dir, "lib.fipe", LIGHT);
    let bridge = file(&dir, "bridge.fipe", "pub use lib.Light\n");
    let typed = "use bridge.Light\nuse lib.Dark\np: Light = Dark\n4\n";
    let built = "use bridge.Light\np = Light\n4\n";
    let entry = file(&dir, "entry.fipe", typed);
    let peer = file(&dir, "peer.fipe", built);
    let replies = exchange(&[
        open(&uri(&lib), LIGHT),
        rename(1, &uri(&lib), (0, 9), "Day"),
        rename(2, &uri(&lib), (0, 17), "Day"),
    ]);
    shared_import(&replies, 1);
    shared_import(&replies, 2);
    fs::write(&bridge, "pub use lib\n").unwrap();
    fs::write(&entry, "use bridge.lib\np: lib.Light = lib.Dark\n4\n").unwrap();
    fs::write(&peer, "use bridge.lib\np = lib.Light\n4\n").unwrap();
    let replies = exchange(&[
        open(&uri(&lib), LIGHT),
        rename(3, &uri(&lib), (0, 9), "Day"),
        rename(4, &uri(&lib), (0, 17), "Day"),
    ]);
    for id in [3, 4] {
        assert_eq!(changes(&replies, id).as_object().unwrap().len(), 2);
    }
    assert_eq!(
        edited(&replies, 3, &entry),
        "use bridge.lib\np: lib.Day = lib.Dark\n4\n"
    );
    assert_eq!(
        edited(&replies, 4, &peer),
        "use bridge.lib\np = lib.Day\n4\n"
    );
}

#[cfg(unix)]
#[test]
fn only_the_role_needing_an_edit_requires_a_file_address() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("import-address");
    let lib = uri(&file(&dir, "lib.fipe", LIGHT));
    let text = "use lib.Light\np = Light\n4\n";
    if file_named_by_bytes(&dir, b"client-\xff.fipe", text).is_none() {
        return;
    }
    file(&dir, "client-�.fipe", "unrelated = 4\n");
    let replies = exchange(&[
        open(&lib, LIGHT),
        rename(1, &lib, (0, 9), "Day"),
        rename(2, &lib, (0, 17), "Day"),
    ]);
    assert_eq!(changes(&replies, 1).as_object().unwrap().len(), 1);
    assert!(changes(&replies, 1).get(&lib).is_some());
    refusal(&replies, 2, &cli::LSP_RENAME_PATH);
}

const SUN: &str = "pub type Light { Dark, Pale }\n";
const SKY: &str = "pub type Sky { Light, Cloud }\n";

#[test]
fn an_import_can_name_declarations_in_two_different_files() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("two-owners");
    let sun = file(&dir, "sun.fipe", SUN);
    let sky = file(&dir, "sky.fipe", SKY);
    let reexport = "pub use sun.Light\npub use sky.Light\n";
    let bridge = file(&dir, "bridge.fipe", reexport);
    let typed = "use bridge.Light\nuse sun.Dark\np: Light = Dark\n4\n";
    let entry = file(&dir, "entry.fipe", typed);
    let built = "use bridge.Light\nq = Light\n4\n";
    let peer = file(&dir, "peer.fipe", built);
    let direct =
        "use sun.[Light, Dark]\nuse sky.Light\np: Light = Dark\nq = Light\n4\n";
    let both = file(&dir, "direct.fipe", direct);
    let other = file(
        &dir,
        "other.fipe",
        "use sun.[Light, Dark]\np: Light = Dark\n4\n",
    );
    let replies = exchange(&[
        open(&uri(&entry), typed),
        rename(1, &uri(&entry), (0, 16), "Day"),
        open(&uri(&peer), built),
        rename(2, &uri(&peer), (0, 11), "Day"),
        open(&uri(&sun), SUN),
        open(&uri(&sky), SKY),
        rename(3, &uri(&sun), (0, 9), "Day"),
        rename(4, &uri(&sky), (0, 15), "Day"),
        change(
            &uri(&entry),
            "use bridge.Light\nuse sun.Dark\np: Light = Dark\nq = Light\n4\n",
        ),
        rename(5, &uri(&sun), (0, 9), "Day"),
        rename(6, &uri(&sky), (0, 15), "Day"),
    ]);
    assert_eq!(changes(&replies, 1), changes(&replies, 3));
    assert_eq!(changes(&replies, 2), changes(&replies, 4));
    assert_eq!(edited(&replies, 1, &sun), SUN.replace("Light", "Day"));
    assert_eq!(edited(&replies, 1, &sky), SKY);
    assert_eq!(
        edited(&replies, 1, &bridge),
        "pub use sun.Day\npub use sky.Light\n"
    );
    assert_eq!(edited(&replies, 1, &entry), typed.replace("Light", "Day"));
    assert_eq!(edited(&replies, 1, &peer), built);
    assert_eq!(
        edited(&replies, 1, &other),
        "use sun.[Day, Dark]\np: Day = Dark\n4\n"
    );
    assert_eq!(edited(&replies, 2, &sun), SUN);
    assert_eq!(edited(&replies, 2, &sky), SKY.replace("Light", "Day"));
    assert_eq!(
        edited(&replies, 2, &bridge),
        "pub use sun.Light\npub use sky.Day\n"
    );
    assert_eq!(edited(&replies, 2, &entry), typed);
    assert_eq!(edited(&replies, 2, &peer), built.replace("Light", "Day"));
    assert_eq!(
        edited(&replies, 2, &both),
        direct
            .replace("sky.Light", "sky.Day")
            .replace("q = Light", "q = Day")
    );
    shared_import(&replies, 5);
    shared_import(&replies, 6);
}

#[test]
fn two_public_aliases_with_one_spelling_have_their_own_sites() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("same-alias");
    let sun = file(&dir, "sun.fipe", SUN);
    file(&dir, "sky.fipe", SKY);
    let public = "pub use sun.Light as Known\npub use sky.Light as Known\n";
    let bridge = file(&dir, "bridge.fipe", public);
    let typed = "use bridge.Known\nuse sun.Dark\np: Known = Dark\n4\n";
    let entry = file(&dir, "entry.fipe", typed);
    let both =
        "use bridge.Known\nuse sun.Dark\np: Known = Dark\nq = Known\n4\n";
    let replies = exchange(&[
        open(&uri(&entry), typed),
        rename(1, &uri(&entry), (0, 16), "Day"),
        open(&uri(&bridge), public),
        rename(2, &uri(&bridge), (0, 21), "Day"),
        rename(3, &uri(&bridge), (1, 21), "Day"),
        change(&uri(&entry), both),
        rename(4, &uri(&bridge), (0, 21), "Day"),
        rename(5, &uri(&entry), (0, 11), "Day"),
        rename(6, &uri(&bridge), (0, 12), "Day"),
    ]);
    assert_eq!(changes(&replies, 1), changes(&replies, 2));
    assert_eq!(edited(&replies, 1, &entry), typed.replace("Known", "Day"));
    assert_eq!(
        edited(&replies, 1, &bridge),
        public.replacen("Known", "Day", 1)
    );
    assert_eq!(changes(&replies, 3).as_object().unwrap().len(), 1);
    assert_eq!(
        edited(&replies, 3, &bridge),
        public.replace("sky.Light as Known", "sky.Light as Day")
    );
    for id in [4, 5] {
        refusal(&replies, id, &cli::LSP_RENAME_IMPORT);
        assert_eq!(message(&replies, id)["error"]["code"], -32803);
        assert_eq!(
            message(&replies, id)["error"]["message"],
            "error[CLI156] cli.lsp.rename-import: one import needs the \
             name `Known` for both a type and a constructor"
        );
        assert!(message(&replies, id).get("result").is_none());
    }
    assert_eq!(changes(&replies, 6).as_object().unwrap().len(), 2);
    assert_eq!(edited(&replies, 6, &sun), SUN.replace("Light", "Day"));
    assert_eq!(
        edited(&replies, 6, &bridge),
        public.replace("sun.Light", "sun.Day")
    );
}

#[test]
fn unused_imports_follow_the_spelling_of_the_public_name() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("unused-role");
    let lib = file(&dir, "lib.fipe", LIGHT);
    let bridge = file(&dir, "bridge.fipe", "pub use lib.Light\n");
    let idle = file(&dir, "idle.fipe", "use bridge.Light\n4\n");
    let direct = file(&dir, "direct.fipe", "use lib.Light\n4\n");
    file(
        &dir,
        "typed.fipe",
        "use bridge.Light\nuse lib.Dark\np: Light = Dark\n4\n",
    );
    let replies = exchange(&[
        open(&uri(&lib), LIGHT),
        rename(1, &uri(&lib), (0, 9), "Day"),
        rename(2, &uri(&lib), (0, 17), "Day"),
    ]);
    assert_eq!(edited(&replies, 1, &idle), "use bridge.Day\n4\n");
    assert_eq!(edited(&replies, 2, &idle), "use bridge.Light\n4\n");
    assert_eq!(edited(&replies, 2, &bridge), "pub use lib.Light\n");
    for id in [1, 2] {
        assert_eq!(edited(&replies, id, &direct), "use lib.Day\n4\n");
    }
}
