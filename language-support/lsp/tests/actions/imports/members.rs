use std::path::Path;

use fipe_base::error::cli;

use super::{
    change, changes, close, edited, exchange, exchange_with_encoding, file,
    open, refusal, rename, shared_import, uri,
};

const LIB: &str =
    "pub type Light { Light, Dark }\nimpl Light { pub answer = 4 }\n";

#[test]
fn a_qualified_type_member_uses_the_type_even_beside_a_constructor() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("member-uses");
    let lib = file(&dir, "lib.fipe", LIB);
    let script = "use lib as source\np = source.Light\nsource.Light.answer\n";
    let entry = file(&dir, "entry.fipe", script);
    let text = "use lib\n## See [`lib.Light.answer`].\nx = 4\nx\n";
    let docs = file(&dir, "docs.fipe", text);
    let replies = exchange(&[
        open(&uri(&lib), LIB),
        open(&uri(&entry), script),
        open(&uri(&docs), text),
        rename(1, &uri(&lib), (0, 9), "Day"),
        rename(2, &uri(&entry), (2, 7), "Day"),
        rename(3, &uri(&entry), (2, 12), "Day"),
        rename(4, &uri(&docs), (1, 18), "Day"),
        rename(5, &uri(&lib), (0, 17), "Day"),
        rename(6, &uri(&entry), (1, 16), "Day"),
        rename(7, &uri(&entry), (2, 13), "other"),
    ]);
    for id in [2, 3, 4] {
        assert_eq!(changes(&replies, 1), changes(&replies, id));
    }
    assert_eq!(
        edited(&replies, 1, &lib),
        LIB.replace("type Light", "type Day")
            .replace("impl Light", "impl Day")
    );
    assert_eq!(
        edited(&replies, 1, &entry),
        script.replace("Light.answer", "Day.answer")
    );
    assert_eq!(edited(&replies, 1, &docs), text.replace("Light", "Day"));
    assert_eq!(changes(&replies, 5), changes(&replies, 6));
    assert_eq!(edited(&replies, 5, &lib), LIB.replace("{ Light,", "{ Day,"));
    assert_eq!(
        edited(&replies, 5, &entry),
        script.replacen("Light", "Day", 1)
    );
    assert_eq!(edited(&replies, 5, &docs), text);
    refusal(&replies, 7, &cli::LSP_RENAME_MEMBER);
}

#[test]
fn the_type_can_have_no_value_at_its_name_and_a_field_after_its_member() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("member-field");
    let library = "pub type Light { Pale, Dark }\npub type Value { pub n: Integer }\nimpl Light { pub answer = Value { n: 4 } }\n";
    let part = file(&dir, "kit/part.fipe", library);
    file(&dir, "kit.fipe", "pub use self.part as source\n");
    let text = "use kit\nkit.source.Light.answer.n\n";
    let entry = file(&dir, "entry.fipe", text);
    let replies = exchange(&[
        open(&uri(&part), library),
        open(&uri(&entry), text),
        rename(1, &uri(&entry), (1, 11), "Day #"),
        rename(2, &uri(&entry), (1, 11), "Day"),
        rename(3, &uri(&entry), (1, 16), "Day"),
        rename(4, &uri(&part), (2, 5), "Day"),
        rename(5, &uri(&entry), (1, 17), "item"),
        rename(6, &uri(&entry), (1, 25), "item"),
    ]);
    refusal(&replies, 1, &cli::LSP_RENAME_NAME);
    assert_eq!(changes(&replies, 2), changes(&replies, 3));
    assert_eq!(changes(&replies, 2), changes(&replies, 4));
    assert_eq!(edited(&replies, 2, &entry), text.replace("Light", "Day"));
    assert_eq!(edited(&replies, 2, &part), library.replace("Light", "Day"));
    for id in [5, 6] {
        refusal(&replies, id, &cli::LSP_RENAME_MEMBER);
    }
}

#[test]
fn the_exporting_module_identifies_the_alias_of_the_type() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("member-alias");
    let sun = "pub type Spark { Dark, Pale }\nimpl Spark { pub answer = n => n + 1 }\n";
    let source = file(&dir, "sun.fipe", sun);
    file(&dir, "sky.fipe", "pub type Sky { Dusk, Cloud }\n");
    let public =
        "pub use sun.[Spark as Known, Dark]\npub use sky.Dusk as Known\n";
    let bridge = file(&dir, "bridge.fipe", public);
    let more = file(&dir, "more.fipe", "pub use bridge.Known\n");
    let text = "use more\nmore.Known.answer 3\n";
    let entry = file(&dir, "entry.fipe", text);
    let replies = exchange(&[
        open(&uri(&bridge), public),
        open(&uri(&entry), text),
        rename(1, &uri(&entry), (1, 5), "Day"),
        rename(2, &uri(&entry), (1, 10), "Day"),
        rename(3, &uri(&bridge), (0, 22), "Day"),
        rename(4, &uri(&bridge), (1, 20), "Day"),
        rename(5, &uri(&bridge), (0, 13), "Day"),
    ]);
    assert_eq!(changes(&replies, 1), changes(&replies, 2));
    assert_eq!(changes(&replies, 1), changes(&replies, 3));
    assert_eq!(
        edited(&replies, 1, &bridge),
        public.replacen("Known", "Day", 1)
    );
    assert_eq!(edited(&replies, 1, &more), "pub use bridge.Day\n");
    assert_eq!(edited(&replies, 1, &entry), text.replace("Known", "Day"));
    assert_eq!(changes(&replies, 4).as_object().unwrap().len(), 1);
    assert_eq!(
        edited(&replies, 4, &bridge),
        public.replace("Dusk as Known", "Dusk as Day")
    );
    assert_eq!(changes(&replies, 5).as_object().unwrap().len(), 2);
    assert_eq!(edited(&replies, 5, &source), sun.replace("Spark", "Day"));
    assert_eq!(edited(&replies, 5, &bridge), public.replace("Spark", "Day"));
}

#[test]
fn both_clients_can_need_one_public_import_after_an_editor_change() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("member-clients");
    let lib = file(&dir, "lib.fipe", LIB);
    let public = "pub use lib.[Light, Dark]\n";
    let bridge = file(&dir, "bridge.fipe", public);
    let typed = "use bridge\nbridge.Light.answer\n";
    let entry = file(&dir, "entry.fipe", typed);
    let peer = uri(&dir.join("peer.fipe")).replace("peer.fipe", "%70eer.fipe");
    for enc in ["utf-8", "utf-16"] {
        let replies = exchange_with_encoding(
            &[
                open(&uri(&bridge), public),
                open(&uri(&entry), typed),
                open(&uri(&lib), LIB),
                rename(1, &uri(&bridge), (0, 13), "Day"),
                rename(2, &uri(&entry), (1, 12), "Day"),
                open(&peer, "use bridge\n4\n"),
                change(&peer, "use bridge\r\np = bridge.Light\r\n4\r\n"),
                rename(3, &uri(&entry), (1, 7), "Day"),
                rename(4, &uri(&lib), (0, 17), "Day"),
                rename(5, &uri(&bridge), (0, 18), "Day"),
                close(&peer),
                rename(6, &uri(&lib), (0, 9), "Day"),
            ],
            &serde_json::json!({}),
            enc,
        );
        for id in [2, 6] {
            assert_eq!(changes(&replies, 1), changes(&replies, id));
        }
        assert_eq!(
            edited(&replies, 1, &bridge),
            public.replace("Light", "Day")
        );
        assert_eq!(edited(&replies, 1, &entry), typed.replace("Light", "Day"));
        for id in [3, 4, 5] {
            shared_import(&replies, id);
        }
    }
}

#[test]
fn a_member_of_a_constructor_value_still_uses_the_constructor() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("constructor-member");
    let library =
        "pub type Sky { Light, Dark }\nimpl Sky { pub answer = self => 4 }\n";
    let lib = file(&dir, "lib.fipe", library);
    let script = "use lib\nlib.Light.answer\n";
    let entry = file(&dir, "entry.fipe", script);
    let replies = exchange(&[
        open(&uri(&lib), library),
        open(&uri(&entry), script),
        rename(1, &uri(&lib), (0, 15), "Day"),
        rename(2, &uri(&entry), (1, 9), "Day"),
        rename(3, &uri(&entry), (1, 10), "item"),
    ]);
    assert_eq!(changes(&replies, 1), changes(&replies, 2));
    assert_eq!(edited(&replies, 1, &lib), library.replace("Light", "Day"));
    assert_eq!(edited(&replies, 1, &entry), script.replace("Light", "Day"));
    refusal(&replies, 3, &cli::LSP_RENAME_MEMBER);
}

#[test]
fn a_script_can_rename_its_public_alias_of_a_host_type() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("member-host");
    let ty = "pub type Spark { Dark, Pale }\nimpl Spark { pub answer = 4 }\n";
    let declaration = file(&dir, "sun.fipi", ty);
    file(&dir, "host/sun.fipe", ty);
    file(&dir, "sky.fipe", "pub type Sky { Dusk, Cloud }\n");
    let public = "pub use sun.Spark as Known\npub use sky.Dusk as Known\n";
    let bridge = file(&dir, "bridge.fipe", public);
    let more = file(&dir, "more.fipe", "pub use bridge.Known\n");
    let script = "use more\nmore.Known.answer\n";
    let entry = file(&dir, "entry.fipe", script);
    for options in [
        serde_json::json!({"declarations":[{"module":"sun","path":declaration}]}),
        serde_json::json!({"host":dir.join("host")}),
    ] {
        let replies = super::exchange_with(
            &options,
            &[
                open(&uri(&bridge), public),
                open(&uri(&entry), script),
                rename(1, &uri(&bridge), (0, 21), "Day"),
                rename(2, &uri(&entry), (1, 5), "Day"),
                rename(3, &uri(&entry), (1, 10), "Day"),
                rename(4, &uri(&bridge), (1, 20), "Day"),
                rename(5, &uri(&bridge), (0, 12), "Day"),
                rename(6, &uri(&entry), (1, 11), "score"),
                change(
                    &uri(&entry),
                    "use more\np = more.Known\nmore.Known.answer\n",
                ),
                rename(7, &uri(&entry), (1, 9), "Day"),
                rename(8, &uri(&entry), (2, 5), "Day"),
            ],
        );
        assert_eq!(changes(&replies, 1), changes(&replies, 2));
        assert_eq!(changes(&replies, 1), changes(&replies, 3));
        assert_eq!(
            edited(&replies, 1, &bridge),
            public.replacen("Known", "Day", 1)
        );
        assert_eq!(edited(&replies, 1, &more), "pub use bridge.Day\n");
        assert_eq!(edited(&replies, 1, &entry), "use more\nmore.Day.answer\n");
        assert_eq!(changes(&replies, 4).as_object().unwrap().len(), 1);
        refusal(&replies, 5, &cli::LSP_RENAME_EXTERNAL);
        refusal(&replies, 6, &cli::LSP_RENAME_MEMBER);
        for id in [7, 8] {
            refusal(&replies, id, &cli::LSP_RENAME_IMPORT);
            let reply = super::message(&replies, id);
            assert_eq!(reply["error"]["code"], -32803);
            assert!(reply.get("result").is_none());
        }
    }
}

#[test]
fn one_import_can_bring_in_a_host_name_and_an_ordinary_name() {
    let ty = "pub type Light { Dark, Pale }\nimpl Light { pub answer = 4 }\n";
    let ctor = "pub type Sky { Light, Cloud }\n";
    let typed = "use more.Light\nLight.answer\n";
    let made = "use more.Light\np = Light\n4\n";
    let public = "pub use sun.Light\npub use sky.Light\n";
    for (host, source, script, body, at, external, local, use_at) in [
        ("sun", ty, "sky", ctor, 15, typed, made, 4),
        ("sky", ctor, "sun", ty, 9, made, typed, 0),
    ] {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("host-role-{host}"));
        let declaration = file(&dir, "host.fipi", source);
        let options = serde_json::json!({
            "declarations":[{"module":host,"path":declaration}]
        });
        let owner = file(&dir, &format!("{script}.fipe"), body);
        let bridge = file(&dir, "bridge.fipe", public);
        let more = file(&dir, "more.fipe", "pub use bridge.Light\n");
        let entry = uri(&dir.join("entry.fipe"));
        let replies = super::exchange_with(
            &options,
            &[
                open(&uri(&owner), body),
                open(&uri(&more), "pub use bridge.Light\n"),
                open(&entry, external),
                rename(1, &entry, (0, 9), "Day"),
                rename(2, &entry, (0, 14), "Day "),
                rename(3, &uri(&owner), (0, at), "Day"),
                rename(4, &uri(&more), (0, 15), "Day"),
                change(&entry, local),
                rename(5, &entry, (0, 9), "Day"),
                rename(6, &entry, (0, 14), "Day"),
                rename(7, &entry, (1, use_at), "Day"),
                rename(8, &uri(&owner), (0, at), "Day"),
                rename(9, &uri(&more), (0, 15), "Day"),
                change(&entry, "use more.Light\np = Light\nLight.answer\n"),
                rename(10, &entry, (0, 9), "Day"),
                rename(11, &uri(&owner), (0, at), "Day"),
                rename(12, &entry, (1, 4), "Day"),
                rename(13, &entry, (2, 0), "Day"),
            ],
        );
        for id in [1, 2, 4, if host == "sky" { 12 } else { 13 }] {
            refusal(&replies, id, &cli::LSP_RENAME_EXTERNAL);
        }
        assert_eq!(changes(&replies, 3).as_object().unwrap().len(), 2);
        assert_eq!(edited(&replies, 3, &owner), body.replace("Light", "Day"));
        assert_eq!(
            edited(&replies, 3, &bridge),
            public
                .replace(&format!("{script}.Light"), &format!("{script}.Day"))
        );
        for id in 6..=9 {
            assert_eq!(changes(&replies, 5), changes(&replies, id));
        }
        assert_eq!(changes(&replies, 5).as_object().unwrap().len(), 4);
        assert_eq!(edited(&replies, 5, &more), "pub use bridge.Day\n");
        for id in [10, 11, if host == "sky" { 13 } else { 12 }] {
            shared_import(&replies, id);
        }
    }
}
