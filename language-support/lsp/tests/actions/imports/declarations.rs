use std::{fs, os::unix::fs::symlink, path::Path};

use fipe_base::error::cli;
use serde_json::json;

use super::{
    change, changes, close, exchange_with, file, open, refusal, rename, score,
    uri,
};

#[test]
fn a_selected_declaration_stays_out_of_script_rename_under_both_names() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("selected-paths");
    let library = "pub total = 4\n";
    let script = "use lib.total\ntotal\n";
    let lib = uri(&file(&dir, "lib.fipe", library));
    let entry = uri(&file(&dir, "entry.fipe", script));
    let peer = uri(&file(&dir, "other.fipe", script));
    let current = "use lib.total\npub score: Integer\n";
    let source = file(&dir, "service.fipe", current);
    let selected = dir.join("api.fipi");
    if !selected.exists() {
        symlink(&source, &selected).unwrap();
    }
    let options =
        json!({"declarations":[{"module":"service","path":selected}]});
    for doc in [
        uri(&selected),
        uri(&source).replacen("file:///", "file://localhost/", 1),
        uri(&source).replace("service.fipe", "%73ervice.fipe"),
    ] {
        let replies = exchange_with(
            &options,
            &[
                open(&lib, library),
                open(&entry, script),
                rename(1, &lib, (0, 4), "score"),
                open(&doc, current),
                rename(2, &doc, (0, 8), "score"),
                rename(3, &entry, (0, 8), "score"),
                change(&doc, "use lib.total\nscore = 7\ntotal\n"),
                rename(4, &lib, (0, 4), "score"),
                rename(5, &doc, (0, 8), "score"),
                change(&doc, "use lib.total\npub score: Bool\n"),
                rename(6, &entry, (0, 8), "score"),
                close(&doc),
                rename(7, &entry, (0, 8), "score"),
            ],
        );
        for id in [2, 5] {
            refusal(&replies, id, &cli::LSP_DOCUMENT);
        }
        for id in [1, 3, 4, 6, 7] {
            assert_eq!(
                changes(&replies, id),
                &json!({
                    &lib:[score(0, 4)], &entry:[score(0, 8),score(1, 0)],
                    &peer:[score(0, 8),score(1, 0)]
                })
            );
        }
    }
    assert_eq!(fs::read_to_string(source).unwrap(), current);
}

#[test]
fn an_import_of_the_selected_path_keeps_its_client_alias() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("selected-import");
    let library =
        "pub type Light { Light, Dark }\nimpl Light { pub answer = 4 }\n";
    let lib = file(&dir, "lib.fipe", library);
    let current = "pub use lib.Light\n";
    let source = file(&dir, "service.fipe", current);
    let selected = dir.join("api.fipi");
    if !selected.exists() {
        symlink(&source, &selected).unwrap();
    }
    let options =
        json!({"declarations":[{"module":"external","path":selected}]});
    let script =
        "use service.Light as Other\nuse lib\np = Other\nlib.Light.answer\n";
    let entry = file(&dir, "entry.fipe", script);
    let peer = "use service.Light\nuse lib\np = Light\nlib.Light.answer\n";
    let client = file(&dir, "other.fipe", peer);
    let replies = exchange_with(
        &options,
        &[
            open(&uri(&lib), library),
            open(&uri(&entry), script),
            open(&uri(&client), peer),
            open(&uri(&source), current),
            rename(1, &uri(&entry), (0, 12), "Day"),
            rename(2, &uri(&entry), (0, 21), "Local"),
            rename(3, &uri(&lib), (0, 17), "Day"),
            rename(4, &uri(&entry), (3, 4), "Day"),
            change(&uri(&source), "p = 4\n4\n"),
            rename(5, &uri(&entry), (2, 4), "Local"),
            rename(6, &uri(&lib), (0, 9), "Day"),
            change(&uri(&source), current),
            rename(7, &uri(&client), (2, 4), "Day"),
            rename(8, &uri(&client), (3, 4), "Day"),
        ],
    );
    for id in [1, 7] {
        refusal(&replies, id, &cli::LSP_RENAME_EXTERNAL);
    }
    assert_eq!(changes(&replies, 2), changes(&replies, 5));
    assert_eq!(changes(&replies, 2).as_object().unwrap().len(), 1);
    assert_eq!(
        super::edited(&replies, 2, &entry),
        script.replace("Other", "Local")
    );
    refusal(&replies, 3, &cli::LSP_RENAME_EXTERNAL);
    for id in [6, 8] {
        assert_eq!(changes(&replies, 4), changes(&replies, id));
    }
    assert_eq!(changes(&replies, 4).as_object().unwrap().len(), 3);
    for (path, body) in [(&entry, script), (&client, peer)] {
        assert_eq!(
            super::edited(&replies, 4, path),
            body.replace("lib.Light", "lib.Day")
        );
    }
}

#[test]
fn a_client_use_can_require_a_selected_public_value_import() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("selected-value");
    let library = "pub total = 4\n";
    let lib = uri(&file(&dir, "lib.fipe", library));
    let current = "pub use lib.total as known\n";
    let source = file(&dir, "service.fipe", current);
    let selected = dir.join("api.fipi");
    if !selected.exists() {
        symlink(&source, &selected).unwrap();
    }
    let options =
        json!({"declarations":[{"module":"external","path":selected}]});
    let peer = uri(&dir.join("peer.fipe"));
    let text = "use service.known as local\nlocal\n";
    let replies = exchange_with(
        &options,
        &[
            open(&lib, library),
            open(&uri(&source), current),
            rename(1, &lib, (0, 4), "score"),
            open(&peer, text),
            rename(2, &lib, (0, 4), "score"),
            rename(3, &peer, (0, 12), "score"),
            rename(4, &peer, (1, 0), "score"),
            close(&peer),
            rename(5, &lib, (0, 4), "score"),
        ],
    );
    for id in [1, 5] {
        assert_eq!(changes(&replies, id), &json!({&lib:[score(0, 4)]}));
    }
    for id in [2, 3] {
        refusal(&replies, id, &cli::LSP_RENAME_EXTERNAL);
    }
    assert_eq!(
        changes(&replies, 4),
        &json!({&peer:[score(0, 21), score(1, 0)]})
    );
}

#[test]
fn the_independent_constructor_can_change_beside_a_selected_type() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("selected-type");
    let library = "pub type Light { Light, Dark }\n";
    let lib = file(&dir, "lib.fipe", library);
    let source = file(&dir, "service.fipe", "pub use lib.Light as Known\n");
    let selected = dir.join("api.fipi");
    if !selected.exists() {
        symlink(&source, &selected).unwrap();
    }
    let options =
        json!({"declarations":[{"module":"external","path":selected}]});
    let bridge = file(&dir, "bridge.fipe", "pub use service.Known\n");
    let script =
        "use bridge.Known as Other\nuse lib\np: Other = lib.Light\n4\n";
    let entry = file(&dir, "entry.fipe", script);
    let replies = exchange_with(
        &options,
        &[
            open(&uri(&lib), library),
            open(&uri(&entry), script),
            rename(1, &uri(&lib), (0, 9), "Day"),
            rename(2, &uri(&lib), (0, 17), "Day"),
            rename(3, &uri(&entry), (0, 11), "Day"),
            rename(4, &uri(&entry), (2, 20), "Day"),
            rename(5, &uri(&entry), (2, 3), "Local"),
        ],
    );
    for id in [1, 3] {
        refusal(&replies, id, &cli::LSP_RENAME_EXTERNAL);
        assert_eq!(super::message(&replies, id)["error"]["code"], -32803);
        assert!(super::message(&replies, id).get("result").is_none());
    }
    assert_eq!(changes(&replies, 2), changes(&replies, 4));
    assert_eq!(changes(&replies, 2).as_object().unwrap().len(), 2);
    assert_eq!(
        super::edited(&replies, 2, &lib),
        library.replace("{ Light,", "{ Day,")
    );
    assert_eq!(
        super::edited(&replies, 2, &entry),
        script.replace("lib.Light", "lib.Day")
    );
    assert_eq!(changes(&replies, 5).as_object().unwrap().len(), 1);
    assert_eq!(
        super::edited(&replies, 5, &entry),
        script.replace("Other", "Local")
    );
    assert_eq!(
        fs::read_to_string(bridge).unwrap(),
        "pub use service.Known\n"
    );
}

fn select(dir: &Path, text: &str) -> serde_json::Value {
    let source = file(dir, "service.fipe", text);
    let selected = dir.join("api.fipi");
    if !selected.exists() {
        symlink(source, &selected).unwrap();
    }
    json!({"declarations":[{"module":"external","path":selected}]})
}

fn requires_declaration(replies: &[serde_json::Value], id: u64) {
    refusal(replies, id, &cli::LSP_RENAME_EXTERNAL);
    let reply = super::message(replies, id);
    assert_eq!(reply["error"]["code"], -32803);
    assert!(reply.get("result").is_none());
}

#[test]
fn a_script_needs_its_modules_private_uses_and_unused_imports_to_resolve() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("selected-uses");
    let library = "pub total = 4\npub type Light { Light, Dark }\nimpl Light { pub answer = 4 }\n";
    let lib = uri(&file(&dir, "lib.fipe", library));
    let entry = uri(&dir.join("entry.fipe"));
    let source = uri(&dir.join("api.fipi"));
    let options = select(&dir, "pub score = 4\n");
    let current = "use lib.total\nuse lib\npub score = lib.Light.answer\n";
    let replies = exchange_with(
        &options,
        &[
            open(&lib, library),
            open(&source, current),
            rename(1, &lib, (0, 4), "score"),
            open(&entry, "use service\n4\n"),
            rename(2, &lib, (0, 4), "score"),
            rename(3, &lib, (1, 9), "Day"),
            rename(4, &lib, (1, 17), "Day"),
            change(&source, "x = 4\n4\n"),
            rename(5, &lib, (0, 4), "score"),
            rename(6, &lib, (1, 9), "Day"),
            close(&entry),
            rename(7, &lib, (0, 4), "score"),
        ],
    );
    for id in [1, 7] {
        assert_eq!(changes(&replies, id), &json!({&lib: [score(0, 4)]}));
    }
    for id in [2, 3, 5, 6] {
        requires_declaration(&replies, id);
    }
    assert_eq!(changes(&replies, 4).as_object().unwrap().len(), 1);
}

#[test]
fn an_unused_selected_import_can_keep_the_other_exported_name() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("selected-unused");
    let library = "pub type Light { Light, Dark }\n";
    let lib = file(&dir, "lib.fipe", library);
    let options = select(&dir, "pub use lib.[Light, Dark]\n");
    let peer = uri(&dir.join("peer.fipe"));
    let replies = exchange_with(
        &options,
        &[
            open(&uri(&lib), library),
            open(&peer, "use service\n4\n"),
            rename(1, &uri(&lib), (0, 9), "Day"),
            rename(2, &uri(&lib), (0, 17), "Day"),
            rename(3, &uri(&lib), (0, 24), "Night"),
            change(&peer, "use service.Light\np = Light\n4\n"),
            rename(4, &uri(&lib), (0, 17), "Day"),
            rename(5, &uri(&lib), (0, 9), "Day"),
        ],
    );
    for id in [1, 2, 5] {
        assert_eq!(changes(&replies, id).as_object().unwrap().len(), 1);
    }
    assert_eq!(changes(&replies, 1), changes(&replies, 5));
    assert_eq!(
        super::edited(&replies, 2, &lib),
        "pub type Light { Day, Dark }\n"
    );
    for id in [3, 4] {
        requires_declaration(&replies, id);
    }
}

#[test]
fn the_used_role_of_an_import_decides_if_a_selected_file_must_change() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("selected-role");
    let ty = "pub type Spark { Dark, Pale }\nimpl Spark { pub answer = 4 }\n";
    let sun = uri(&file(&dir, "sun.fipe", ty));
    file(&dir, "sky.fipe", "pub type Sky { Dusk, Clear }\n");
    let options = select(&dir, "pub use sun.Spark as Known\n");
    let public = "pub use service.Known\npub use sky.Dusk as Known\n";
    let bridge = file(&dir, "bridge.fipe", public);
    let more = file(&dir, "more.fipe", "pub use bridge.Known\n");
    let script = "use more.Known\np = Known\n4\n";
    let entry = file(&dir, "entry.fipe", script);
    let replies = exchange_with(
        &options,
        &[
            open(&sun, ty),
            open(&uri(&entry), script),
            open(&uri(&more), "pub use bridge.Known\n"),
            rename(1, &uri(&entry), (0, 9), "Day"),
            rename(2, &uri(&entry), (0, 14), "Day"),
            rename(3, &uri(&more), (0, 15), "Day"),
            rename(4, &uri(&entry), (1, 4), "Day"),
            rename(5, &sun, (0, 9), "Day"),
            change(&uri(&entry), "use more.Known\nKnown.answer\n"),
            rename(6, &uri(&entry), (0, 9), "Day"),
            rename(7, &uri(&entry), (1, 0), "Day"),
        ],
    );
    for id in [2, 3, 4] {
        assert_eq!(changes(&replies, 1), changes(&replies, id));
    }
    assert_eq!(changes(&replies, 1).as_object().unwrap().len(), 3);
    assert_eq!(
        super::edited(&replies, 1, &bridge),
        public.replace("Dusk as Known", "Dusk as Day")
    );
    assert_eq!(super::edited(&replies, 1, &more), "pub use bridge.Day\n");
    assert_eq!(
        super::edited(&replies, 1, &entry),
        script.replace("Known", "Day")
    );
    for id in [5, 6, 7] {
        requires_declaration(&replies, id);
    }
}

#[test]
fn a_selected_companion_owner_can_pass_on_a_module_or_a_name() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("selected-parent");
    let library = "pub total = 4\n";
    let part = uri(&file(&dir, "service/part.fipe", library));
    let options = select(&dir, "pub use self.part as route\n");
    let entry = uri(&dir.join("entry.fipe"));
    let source = uri(&dir.join("service.fipe"));
    let replies = exchange_with(
        &options,
        &[
            open(&part, library),
            open(&entry, "use service.route as here\nhere.total\n"),
            rename(1, &part, (0, 4), "score"),
            rename(2, &entry, (1, 5), "score"),
            open(&source, "pub use self.part.total\n"),
            change(&entry, "use service.total as here\nhere\n"),
            rename(3, &part, (0, 4), "score"),
            rename(4, &entry, (0, 12), "score"),
            rename(5, &entry, (1, 0), "there"),
        ],
    );
    assert_eq!(changes(&replies, 1), changes(&replies, 2));
    assert_eq!(
        changes(&replies, 1),
        &json!({&part: [score(0, 4)], &entry: [score(1, 5)]})
    );
    for id in [3, 4] {
        requires_declaration(&replies, id);
    }
    assert_eq!(changes(&replies, 5).as_object().unwrap().len(), 1);
}
