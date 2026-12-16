//! The server through the wire: framed requests in, framed replies and
//! notifications out, over the examples and the conformance host.

mod common;

use common::{change, find, open, result as reply, root, uri};
use std::io::Cursor;
use std::path::Path;

use fipe_lsp::{serve, transport, Options};
use serde_json::{json, Value};

/// Every message the server writes for `messages`, after an
/// `initialize` offering `encodings`, with the conformance host.
fn exchange(encodings: &[&str], messages: &[Value]) -> Vec<Value> {
    let mut input = Vec::new();
    let initialize = json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {
            "capabilities": {"general": {"positionEncodings": encodings}},
            "initializationOptions": {
                "host": root().join("tests/fixtures/host"),
            },
        },
    });
    let initialized =
        json!({"jsonrpc": "2.0", "method": "initialized", "params": {}});
    let tail = [
        json!({"jsonrpc": "2.0", "id": 999, "method": "shutdown"}),
        json!({"jsonrpc": "2.0", "method": "exit"}),
    ];
    for message in [initialize, initialized]
        .iter()
        .chain(messages)
        .chain(&tail)
    {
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

fn at(id: u64, method: &str, uri: &str, line: u32, character: u32) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": method,
        "params": {
            "textDocument": {"uri": uri},
            "position": {"line": line, "character": character},
            "context": {"includeDeclaration": true},
        },
    })
}

fn published(replies: &[Value]) -> Vec<&Value> {
    replies
        .iter()
        .filter(|message| {
            message["method"] == "textDocument/publishDiagnostics"
        })
        .map(|message| &message["params"]["diagnostics"])
        .collect()
}

#[test]
fn initialize_takes_utf8_when_offered_and_utf16_otherwise() {
    let replies = exchange(&["utf-8", "utf-16"], &[]);
    let capabilities = &reply(&replies, 0)["capabilities"];
    assert_eq!(capabilities["positionEncoding"], "utf-8");
    assert_eq!(capabilities["definitionProvider"], true);
    let replies = exchange(&[], &[]);
    assert_eq!(
        reply(&replies, 0)["capabilities"]["positionEncoding"],
        "utf-16"
    );
}

#[test]
fn definition_navigates_unicode_documentation_links_but_not_code_examples() {
    let document = uri(&root().join("scratch/doc-links.fipe"));
    let text = "## Module.\r\n\r\n## 한 [`f`].\r\n## ```fipe\r\n## [`f`]\r\n## ```\r\nf = x => x\r\nf 1\r\n";
    let offset = text.find("[`f`]").unwrap() + 2;
    let start = text[..offset].rfind('\n').map_or(0, |at| at + 1);
    let character =
        u32::try_from(text[start..offset].encode_utf16().count()).unwrap();
    let replies = exchange(
        &[],
        &[
            open(&document, text),
            at(1, "textDocument/definition", &document, 2, character),
            at(2, "textDocument/definition", &document, 4, 5),
            at(3, "textDocument/references", &document, 6, 0),
        ],
    );
    assert_eq!(reply(&replies, 1)[0]["uri"], document);
    assert_eq!(reply(&replies, 1)[0]["range"]["start"]["line"], 6);
    assert!(reply(&replies, 2).is_null());
    let references = reply(&replies, 3).as_array().unwrap();
    assert_eq!(references.len(), 3, "{references:?}");
    assert!(references
        .iter()
        .any(|reference| reference["range"]["start"]["line"] == 2));
    assert!(!references
        .iter()
        .any(|reference| reference["range"]["start"]["line"] == 4));
}

#[test]
fn typed_doc_navigation_and_markdown_keep_utf16_crlf_source_ranges() {
    let document = uri(&root().join("scratch/typed-doc-links.fipe"));
    let text = "## Module.\r\n\r\ntype Leaf {\r\n## Field prose.\r\nvalue: I64\r\n}\r\ntype Box<T> { child: T }\r\nx = Box (Leaf 1)\r\n## 한 😀 [`x.child.value`] [`x.child.missing`].\r\nf = y => y\r\nf 1\r\n";
    let offset = text.find("value`]").unwrap();
    let start = text[..offset].rfind('\n').unwrap() + 1;
    let character =
        u32::try_from(text[start..offset].encode_utf16().count()).unwrap();
    let missing = text.find("missing`]").unwrap();
    let missing_character =
        u32::try_from(text[start..missing].encode_utf16().count()).unwrap();
    let replies = exchange(
        &[],
        &[
            open(&document, text),
            at(1, "textDocument/definition", &document, 8, character),
            at(2, "textDocument/hover", &document, 8, character),
            at(3, "textDocument/hover", &document, 10, 0),
            at(
                4,
                "textDocument/definition",
                &document,
                8,
                missing_character,
            ),
        ],
    );
    let location = &reply(&replies, 1)[0];
    assert_eq!(location["uri"], document);
    assert_eq!(
        location["range"],
        json!({"start":{"line":4,"character":0},"end":{"line":4,"character":5}})
    );
    assert!(reply(&replies, 2)["contents"]["value"]
        .as_str()
        .unwrap()
        .contains("Field prose."));
    let card = reply(&replies, 3)["contents"]["value"].as_str().unwrap();
    assert!(
        card.contains(&format!("[`x.child.value`](<{document}#L5,1>)")),
        "{card}"
    );
    assert!(card.contains("[`x.child.missing`]"), "{card}");
    assert!(!card.contains("[`x.child.missing`]("), "{card}");
    assert!(reply(&replies, 4).is_null());
}

#[test]
fn a_check_error_is_published_at_its_span_and_cleared_when_fixed() {
    let path = root().join("scratch/guard.fipe");
    let uri = uri(&path);
    let replies = exchange(
        &["utf-8"],
        &[
            open(&uri, "find x | cat\n"),
            change(&uri, "find x |: cat\n"),
        ],
    );
    let published = published(&replies);
    assert_eq!(published.len(), 2, "{replies:?}");
    let first = published[0].as_array().unwrap();
    assert_eq!(first.len(), 1, "{first:?}");
    // The crate reports the outcome guard at the piped input, which is
    // where the server places it.
    let range = &first[0]["range"];
    assert_eq!(range["start"], json!({"line": 0, "character": 0}));
    assert_eq!(range["end"], json!({"line": 0, "character": 6}));
    assert_eq!(first[0]["message"], "expected Entry, found Maybe<Entry>");
    assert_eq!(published[1], &json!([]));
}

#[test]
fn a_malformed_line_is_reported_and_the_rest_still_answers() {
    let path = root().join("scratch/partial.fipe");
    let uri = uri(&path);
    let text = "a = 1\nb = )\nc = a + 1\n";
    let replies = exchange(
        &["utf-8"],
        &[
            open(&uri, text),
            at(1, "textDocument/definition", &uri, 2, 4),
        ],
    );
    let diagnostics = published(&replies)[0].as_array().unwrap().clone();
    assert!(
        diagnostics.iter().any(|d| d["range"]["start"]["line"] == 1),
        "{diagnostics:?}"
    );
    let definition = reply(&replies, 1).as_array().unwrap();
    assert_eq!(
        definition[0]["range"]["start"],
        json!({"line": 0, "character": 0})
    );
}

#[test]
fn definition_of_a_used_name_answers_the_other_files_span() {
    let path = root().join("Documentation/examples/05-modules.fipe");
    let text = std::fs::read_to_string(&path).unwrap();
    let uri = uri(&path);
    let (line, character) = find(&text, "p: Point");
    let replies = exchange(
        &["utf-8"],
        &[
            open(&uri, &text),
            at(1, "textDocument/definition", &uri, line, character + 3),
        ],
    );
    let locations = reply(&replies, 1).as_array().unwrap();
    assert_eq!(locations.len(), 1, "{replies:?}");
    let geometry = root().join("Documentation/examples/geometry.fipe");
    assert_eq!(locations[0]["uri"], uri_of_str(&geometry));
    let geometry_text = std::fs::read_to_string(&geometry).unwrap();
    let (line, character) = find(&geometry_text, "Point:");
    assert_eq!(
        locations[0]["range"]["start"],
        json!({"line": line, "character": character})
    );
}

fn uri_of_str(path: &Path) -> Value {
    Value::String(uri(path))
}

#[test]
fn references_list_every_use_and_the_declaration() {
    let path = root().join("scratch/refs.fipe");
    let uri = uri(&path);
    let text = "inc = n => n + 1\na = inc 1\nb = inc (inc 2)\n";
    let replies = exchange(
        &["utf-8"],
        &[
            open(&uri, text),
            at(1, "textDocument/references", &uri, 1, 4),
        ],
    );
    let locations = reply(&replies, 1).as_array().unwrap();
    let mut starts: Vec<(u64, u64)> = locations
        .iter()
        .map(|l| {
            let start = &l["range"]["start"];
            (
                start["line"].as_u64().unwrap(),
                start["character"].as_u64().unwrap(),
            )
        })
        .collect();
    starts.sort_unstable();
    assert_eq!(starts, [(0, 0), (1, 4), (2, 4), (2, 9)], "{locations:?}");
}

#[test]
fn hover_shows_a_bindings_inferred_scheme() {
    let path = root().join("scratch/hover.fipe");
    let uri = uri(&path);
    let replies = exchange(
        &["utf-8"],
        &[
            open(&uri, "add = a b => a + b\nadd 1 2\n"),
            at(1, "textDocument/hover", &uri, 0, 1),
            at(2, "textDocument/hover", &uri, 1, 1),
        ],
    );
    let scheme = reply(&replies, 1)["contents"]["value"].as_str().unwrap();
    assert!(scheme.contains("add: "), "{scheme}");
    assert!(scheme.contains("->"), "{scheme}");
    let used = reply(&replies, 2)["contents"]["value"].as_str().unwrap();
    assert!(used.contains("add: "), "{used}");
}

#[test]
fn hover_on_a_command_shows_its_declaration_and_doc() {
    let path = root().join("scratch/command.fipe");
    let uri = uri(&path);
    let replies = exchange(
        &["utf-8"],
        &[
            open(&uri, "cat ./notes\n"),
            at(1, "textDocument/hover", &uri, 0, 1),
        ],
    );
    let text = reply(&replies, 1)["contents"]["value"].as_str().unwrap();
    assert!(text.contains("pub cat: Entry -> String"), "{text}");
    assert!(text.contains("\n```\n\nRead an entry as text."), "{text}");
    assert!(!text.contains("## Read"), "{text}");
}

#[test]
fn hover_renders_owned_markdown_links_and_parameter_snippets() {
    let document = uri(&root().join("scratch/hover #한.fipe"));
    let text = "## Module only.\r\n\r\nhelper = n => n\r\n## *Keep* [the guide](https://example.com).\r\n## See [`helper`], [`f`] and [`missing`]; `helper` stays code.\r\n## - x: **Value** from [`helper`].\r\n##   More detail.\r\n## ```fipe\r\n## [`helper`]\r\n## ```\r\nf = x => helper x\r\nf -x=1\r\n";
    let replies = exchange(
        &[],
        &[
            open(&document, text),
            at(1, "textDocument/hover", &document, 10, 0),
            at(2, "textDocument/hover", &document, 11, 0),
            at(3, "textDocument/hover", &document, 11, 3),
        ],
    );
    let shown = |id| reply(&replies, id)["contents"]["value"].as_str().unwrap();
    for id in [1, 2] {
        let card = shown(id);
        assert!(card.starts_with("```fipe\nf: "), "{card}");
        assert!(card.contains("\n```\n\n*Keep*"), "{card}");
        assert!(
            card.contains(&format!("[`helper`](<{document}#L3,1>)")),
            "{card}"
        );
        assert!(
            card.contains(&format!("[`f`](<{document}#L11,1>)")),
            "{card}"
        );
        assert!(card.contains("[`missing`]; `helper` stays code."), "{card}");
        assert!(card.contains("[the guide](https://example.com)"), "{card}");
        assert!(card.contains("```fipe\n[`helper`]\n```"), "{card}");
        assert!(
            !card.contains("Module only") && !card.contains("## "),
            "{card}"
        );
    }
    let parameter = shown(3);
    assert!(parameter.starts_with("```fipe\nx: "), "{parameter}");
    assert!(parameter.contains("\n```\n\n- x: **Value**"), "{parameter}");
    assert!(
        parameter.contains(&format!("[`helper`](<{document}#L3,1>)")),
        "{parameter}"
    );
    assert!(parameter.contains("  More detail."), "{parameter}");
    assert!(
        !parameter.contains("*Keep*") && !parameter.contains("missing"),
        "{parameter}"
    );
}

#[test]
fn hover_on_reexports_resolves_documentation_in_the_original_file() {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("hover-original-owner");
    std::fs::create_dir_all(&dir).unwrap();
    let api = "## Module [`apply`].\r\n\r\npub type Box { pub value: I64, hidden: I64 }\r\npub item = Box 1 2\r\n## API [`apply`] [`Box.value`] [`item.value`] [`Box`] [`missing`].\r\npub apply = x => x\r\n";
    let api_path = dir.join("api.fipe");
    std::fs::write(&api_path, api).unwrap();
    std::fs::write(
        dir.join("other.fipe"),
        "pub type Box { pub value: String }",
    )
    .unwrap();
    std::fs::write(
        dir.join("facade.fipe"),
        "pub use api.apply as call\npub use api.Box\n",
    )
    .unwrap();
    let document = uri(&dir.join("client.fipe"));
    let replies = exchange(
        &[],
        &[
            open(&document, "use facade.[call,Box]\nuse other\ncall 1\n"),
            at(1, "textDocument/hover", &document, 0, 14),
            at(2, "textDocument/hover", &document, 2, 1),
        ],
    );
    let api_uri = uri(&api_path);
    let (line, column) = find(api, "value:");
    for id in [1, 2] {
        let card = reply(&replies, id)["contents"]["value"].as_str().unwrap();
        assert!(
            card.contains(&format!("[`apply`](<{api_uri}#L6,5>)")),
            "{card}"
        );
        assert!(
            card.contains(&format!(
                "[`Box.value`](<{api_uri}#L{},{}>)",
                line + 1,
                column + 1
            )),
            "{card}"
        );
        assert!(
            card.contains(&format!(
                "[`item.value`](<{api_uri}#L{},{}>)",
                line + 1,
                column + 1
            )),
            "{card}"
        );
        assert!(
            card.contains(&format!("[`Box`](<{api_uri}#L3,10>)")),
            "{card}"
        );
        assert!(card.contains("[`missing`]"), "{card}");
        assert!(
            !card.contains("other.fipe#") && !card.contains("client.fipe#"),
            "{card}"
        );
    }
}

#[test]
fn an_unknown_request_is_method_not_found() {
    let replies = exchange(
        &[],
        &[json!({"jsonrpc": "2.0", "id": 5, "method": "nope", "params": {}})],
    );
    let error = &replies.iter().find(|m| m["id"] == 5).unwrap()["error"];
    assert_eq!(error["code"], -32601);
}

/// The start of each location, as (file name, line, character).
fn starts(locations: &Value) -> Vec<(String, u64, u64)> {
    let mut found: Vec<(String, u64, u64)> = locations
        .as_array()
        .unwrap()
        .iter()
        .map(|location| {
            let uri = location["uri"].as_str().unwrap();
            let name = uri.rsplit('/').next().unwrap().to_string();
            let start = &location["range"]["start"];
            (
                name,
                start["line"].as_u64().unwrap(),
                start["character"].as_u64().unwrap(),
            )
        })
        .collect();
    found.sort();
    found
}

#[test]
fn definition_on_a_use_segment_answers_the_module_or_the_declaration() {
    let path = root().join("Documentation/examples/05-modules.fipe");
    let text = std::fs::read_to_string(&path).unwrap();
    let uri = uri(&path);
    let (line, character) = find(&text, "use geometry.Point");
    let (fs_line, fs_character) = find(&text, "use fs");
    let replies = exchange(
        &["utf-8"],
        &[
            open(&uri, &text),
            // `Point`, `geometry` and `fs` in the `use` lines.
            at(1, "textDocument/definition", &uri, line, character + 15),
            at(2, "textDocument/definition", &uri, line, character + 6),
            at(
                3,
                "textDocument/definition",
                &uri,
                fs_line,
                fs_character + 4,
            ),
        ],
    );
    let geometry = root().join("Documentation/examples/geometry.fipe");
    let geometry_text = std::fs::read_to_string(&geometry).unwrap();
    let (point_line, point_character) = find(&geometry_text, "Point:");
    let point = reply(&replies, 1);
    assert_eq!(point.as_array().unwrap().len(), 1, "{point:?}");
    assert_eq!(point[0]["uri"], uri_of_str(&geometry));
    assert_eq!(
        point[0]["range"]["start"],
        json!({"line": point_line, "character": point_character})
    );
    let module = reply(&replies, 2);
    assert_eq!(module[0]["uri"], uri_of_str(&geometry));
    assert_eq!(
        module[0]["range"]["start"],
        json!({"line": 0, "character": 0})
    );
    let fs = root().join("tests/fixtures/host/fs.fipe");
    assert_eq!(reply(&replies, 3)[0]["uri"], uri_of_str(&fs));
}

#[test]
fn hover_on_a_use_segment_shows_the_module_or_the_declaration() {
    let path = root().join("Documentation/examples/05-modules.fipe");
    let text = std::fs::read_to_string(&path).unwrap();
    let uri = uri(&path);
    let (line, character) = find(&text, "use geometry.Point");
    let (fs_line, fs_character) = find(&text, "use fs");
    let replies = exchange(
        &["utf-8"],
        &[
            open(&uri, &text),
            at(1, "textDocument/hover", &uri, line, character + 15),
            at(2, "textDocument/hover", &uri, line, character + 6),
            at(3, "textDocument/hover", &uri, fs_line, fs_character + 4),
        ],
    );
    let shown = |id| {
        reply(&replies, id)["contents"]["value"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(shown(1).contains("pub type Point"), "{}", shown(1));
    assert!(
        shown(2).contains("module geometry: geometry.fipe"),
        "{}",
        shown(2)
    );
    assert!(shown(3).contains("host module fs"), "{}", shown(3));
}

#[test]
fn references_of_an_imported_name_include_its_use_segment() {
    let path = root().join("Documentation/examples/05-modules.fipe");
    let text = std::fs::read_to_string(&path).unwrap();
    let uri = uri(&path);
    let (line, character) = find(&text, "use geometry.Point");
    let (use_line, use_character) = find(&text, "p: Point");
    let replies = exchange(
        &["utf-8"],
        &[
            open(&uri, &text),
            at(1, "textDocument/references", &uri, line, character + 15),
            at(
                2,
                "textDocument/references",
                &uri,
                use_line,
                use_character + 3,
            ),
        ],
    );
    let from_segment = starts(reply(&replies, 1));
    let from_use = starts(reply(&replies, 2));
    // The segment imports the type and its constructor; the annotation
    // names the type only.
    assert!(
        from_use.iter().all(|found| from_segment.contains(found)),
        "{from_use:?} within {from_segment:?}"
    );
    let segment = (
        String::from("05-modules.fipe"),
        u64::from(line),
        u64::from(character + 13),
    );
    assert!(from_segment.contains(&segment), "{from_segment:?}");
    let annotation = (
        String::from("05-modules.fipe"),
        u64::from(use_line),
        u64::from(use_character + 3),
    );
    assert!(from_segment.contains(&annotation), "{from_segment:?}");
    assert!(
        from_segment
            .iter()
            .any(|(file, ..)| file == "geometry.fipe"),
        "the declaration: {from_segment:?}"
    );
}

#[test]
fn references_of_a_declaration_include_the_use_segments_that_import_it() {
    let dir = std::env::temp_dir()
        .join(format!("fipe-lsp-uses-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("lib.fipe");
    let main = dir.join("main.fipe");
    std::fs::write(&lib, "pub inc = n => n + 1\n").unwrap();
    std::fs::write(&main, "use lib.inc\ninc 2\n").unwrap();
    let lib_uri = uri(&lib);
    let replies = exchange(
        &["utf-8"],
        &[
            open(&lib_uri, "pub inc = n => n + 1\n"),
            at(1, "textDocument/references", &lib_uri, 0, 5),
        ],
    );
    let found = starts(reply(&replies, 1));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(
        found.contains(&(String::from("main.fipe"), 0, 8)),
        "the use segment: {found:?}"
    );
    assert!(
        found.contains(&(String::from("main.fipe"), 1, 0)),
        "the use: {found:?}"
    );
}

#[test]
fn header_documentation_links_keep_utf16_crlf_positions_and_warning_severity() {
    let document = uri(&root().join("tmp/lsp-header-doc-utf16.fipe"));
    let text = "## Module.\r\n\r\nhelper = 1\r\nf =\r\n    ## Résumé 😀 [`helper`]\r\n    ## | second\r\n    x y => x + y\r\n";
    let column = text
        .lines()
        .nth(4)
        .unwrap()
        .split("helper")
        .next()
        .unwrap()
        .encode_utf16()
        .count();
    let replies = exchange(
        &["utf-16"],
        &[
            open(&document, text),
            at(
                80,
                "textDocument/definition",
                &document,
                4,
                u32::try_from(column).unwrap(),
            ),
            at(81, "textDocument/hover", &document, 3, 0),
        ],
    );
    let definition = replies.iter().find(|reply| reply["id"] == 80).unwrap();
    assert_eq!(
        definition["result"][0]["range"]["start"],
        json!({"line": 2, "character": 0})
    );
    let hover = replies.iter().find(|reply| reply["id"] == 81).unwrap();
    assert!(hover["result"]["contents"]["value"]
        .as_str()
        .unwrap()
        .contains("Résumé 😀 [`helper`](<"));
    let invalid = "f =\n## - missing: visible\nx => x\nf 1";
    let replies = exchange(&["utf-16"], &[open(&document, invalid)]);
    let diagnostics = replies
        .iter()
        .find(|reply| reply["method"] == "textDocument/publishDiagnostics")
        .unwrap();
    assert_eq!(diagnostics["params"]["diagnostics"][0]["severity"], 2);
    assert_eq!(
        diagnostics["params"]["diagnostics"][0]["code"],
        "doc.unknown-parameter"
    );
}

#[test]
fn input_error_follows_import_read_error_without_catalogue_data() {
    let name = if cfg!(unix) {
        "input \t files"
    } else {
        "input files"
    };
    let dir = std::env::temp_dir()
        .join(format!("fipe-lsp-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The unreadable import has the current stem but a different source text.
    let file = dir.join("broken.fipe");
    std::fs::write(&file, [0xff]).unwrap();
    let error = std::fs::read_to_string(&file).unwrap_err();
    let shown = file.display().to_string().replace('\t', "\\t");
    let document = uri(&dir.join("broken.txt"));
    let replies = exchange(&[], &[open(&document, "use broken")]);
    std::fs::remove_dir_all(&dir).unwrap();

    let diagnostics = published(&replies)[0].as_array().unwrap();
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    // These two local codes originally had no catalogue data.
    assert_eq!(
        diagnostics[0],
        json!({
            "code": "host.configuration",
            "data": {"id": "HST019"},
            "message": format!("{shown}: cannot read: {error}"),
            "range": {"start":{"line":0,"character":4},"end":{"line":0,"character":10}},
            "severity": 1,
            "source": "fipe",
        })
    );
    assert_eq!(
        diagnostics[1],
        json!({
            "code": "analysis.input",
            "data": {"id": "ANA001"},
            "message": "invalid analysis source map",
            "range": {"start":{"line":0,"character":0},"end":{"line":0,"character":0}},
            "severity": 1,
            "source": "fipe",
        })
    );
}

#[test]
fn type_mismatch_publishes_the_dotted_code_and_catalogue_id() {
    let document = uri(&root().join("scratch/mismatch.fipe"));
    let replies = exchange(&[], &[open(&document, "x: Integer = True\nx\n")]);
    let diagnostic = &published(&replies)[0][0];
    assert_eq!(diagnostic["code"], "type.mismatch");
    assert_eq!(diagnostic["data"], json!({"id": "TYP004"}));
}

#[test]
fn imported_diagnostic_uses_each_documents_encoding_for_related_text() {
    let folder = if cfg!(unix) {
        "source \n files"
    } else {
        "source files"
    };
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(folder);
    std::fs::create_dir_all(dir.join("child")).unwrap();
    let source = dir.join("child/sub.fipe");
    std::fs::write(&source, "pub n: Integer = \"é🚀\"").unwrap();
    let document = uri(&dir.join("child.fipe"));
    let import = json!({"start":{"line":0,"character":4},"end":{"line":0,"character":12}});
    let detail = "the literal Faults reading Integer: the cast failed";
    let shown = source.display().to_string().replace('\n', "\\n");
    for (encoding, end) in [("utf-8", 25), ("utf-16", 22)] {
        let replies = exchange(&[encoding], &[open(&document, "use self.sub")]);
        assert_eq!(
            published(&replies)[0],
            &json!([{
                "code": "check.cast",
                "data": {"id": "CHK006"},
                "message": format!("in {shown}, line 1: {detail}"),
                "range": import,
                "severity": 1,
                "source": "fipe",
                "relatedInformation": [{
                    "location": {
                        "uri": uri(&source),
                        "range": {"start":{"line":0,"character":17},"end":{"line":0,"character":end}}
                    },
                    "message": detail
                }, {
                    "location": {"uri": document, "range": import},
                    "message": "imported here"
                }]
            }])
        );
    }
}
