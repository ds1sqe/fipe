//! Completion, rename and formatting through the wire, over the
//! examples, the conformance host and files written for the test.

mod common;
#[path = "actions/fields.rs"]
mod fields;
#[path = "actions/imports.rs"]
mod imports;
#[path = "actions/replacement.rs"]
mod replacement;

use common::{at, find, message, open, references, rename, root, uri};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use fipe_base::error::{cli, Entry};
use fipe_format::format;
use fipe_lex::lex;
use fipe_lsp::{serve, transport, Options};
use fipe_parse::parse;
use serde_json::{json, Value};

fn examples() -> PathBuf {
    root().join("Documentation/examples")
}

fn refusal(replies: &[Value], id: u64, entry: &Entry) {
    let text = message(replies, id)["error"]["message"].as_str().unwrap();
    assert!(text.starts_with(&format!("{}: ", entry.label())), "{text}");
    assert!(!text.chars().any(fipe_base::error::needs_field_escape));
}

/// Every message the server writes for `messages`, after an
/// `initialize` offering UTF-8, with the conformance host.
fn exchange(messages: &[Value]) -> Vec<Value> {
    exchange_with_formatting(messages, &json!({}))
}

fn exchange_with_formatting(
    messages: &[Value],
    formatting: &Value,
) -> Vec<Value> {
    exchange_with_encoding(messages, formatting, "utf-8")
}

fn exchange_with_encoding(
    messages: &[Value],
    formatting: &Value,
    encoding: &str,
) -> Vec<Value> {
    let mut input = Vec::new();
    let initialize = json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {
            "capabilities": {"general": {"positionEncodings": [encoding]}},
            "initializationOptions": {
                "host": root().join("tests/fixtures/host"),
                "formatting": formatting,
            },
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

fn labels(path: &Path, text: &str) -> Vec<String> {
    common::labels(exchange, path, text)
}

/// The text each edit of a rename replaces, by file name.
fn renamed(replies: &[Value], id: u64) -> Vec<(String, String)> {
    let changes = message(replies, id)["result"]["changes"]
        .as_object()
        .unwrap_or_else(|| panic!("{replies:?}"));
    let mut replaced = Vec::new();
    for (uri, edits) in changes {
        let path = fipe_lsp::uri::path(&uri.parse().unwrap()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        for edit in edits.as_array().unwrap() {
            let offset = |position: &Value| {
                let line = usize::try_from(position["line"].as_u64().unwrap())
                    .unwrap();
                let character =
                    usize::try_from(position["character"].as_u64().unwrap())
                        .unwrap();
                let start: usize =
                    text.split('\n').take(line).map(|l| l.len() + 1).sum();
                start + character
            };
            let range = &edit["range"];
            let old = &text[offset(&range["start"])..offset(&range["end"])];
            replaced.push((name.clone(), old.to_string()));
        }
    }
    replaced.sort();
    replaced
}

#[test]
fn a_command_completes_its_labeled_spots_as_flags() {
    let path = root().join("scratch/flags.fipe");
    let offered = labels(&path, "ls -");
    for flag in ["-path", "-long", "-recursive", "-depth", "-depth=", "-name"] {
        assert!(offered.contains(&flag.to_string()), "{flag}: {offered:?}");
    }
    // A Bool spot is a bare flag: no `-long=`.
    assert!(!offered.contains(&"-long=".to_string()), "{offered:?}");
    assert_eq!(labels(&path, "x = ls -de"), ["-depth", "-depth="]);
    // `cat` has no labeled spot, so it has no flag.
    assert_eq!(labels(&path, "cat -"), Vec::<String>::new());
    // After a pipe, the stage's own command counts.
    let offered = labels(&path, "ls | sort -");
    assert!(offered.contains(&"-by".to_string()), "{offered:?}");
}

#[test]
fn names_in_scope_complete_with_locals_inside_an_arm() {
    let path = root().join("scratch/names.fipe");
    let offered = labels(&path, "count = 3\nf = number => number + co");
    assert!(offered.contains(&"count".to_string()), "{offered:?}");
    assert!(!offered.contains(&"number".to_string()), "{offered:?}");
    let offered = labels(&path, "count = 3\nf = number => number + nu");
    assert_eq!(offered, ["number"]);
    // Prelude and host names are in scope too.
    let offered = labels(&path, "x = ma");
    assert!(offered.contains(&"map".to_string()), "{offered:?}");
}

#[test]
fn use_completes_the_host_modules_and_the_files_beside_the_document() {
    let path = examples().join("scratch.fipe");
    let offered = labels(&path, "use ge");
    assert_eq!(offered, ["geometry"]);
    let offered = labels(&path, "use f");
    assert!(offered.contains(&"fs".to_string()), "{offered:?}");
}

#[test]
fn a_dot_completes_module_members_and_a_values_fields() {
    let path = examples().join("scratch.fipe");
    let offered = labels(&path, "use fs\nfs.");
    assert!(offered.contains(&"list".to_string()), "{offered:?}");
    let offered = labels(&path, "use geometry.Point\np = Point 3 4\nx = p.");
    for member in ["x", "y", "show", "read"] {
        assert!(
            offered.contains(&member.to_string()),
            "{member}: {offered:?}"
        );
    }
    let offered = labels(&path, "use geometry\nx = geometry.Po");
    assert_eq!(offered, ["Point", "Polar"]);
}

#[test]
fn renaming_a_pub_type_rewrites_its_uses_in_the_importing_example() {
    let path = examples().join("geometry.fipe");
    let text = std::fs::read_to_string(&path).unwrap();
    let uri = uri(&path);
    let replies = exchange(&[
        open(&uri, &text),
        rename(1, &uri, find(&text, "Polar:"), "Radial"),
    ]);
    let replaced = renamed(&replies, 1);
    // `use geometry.Point geometry.Polar` and `Polar.from`.
    let in_example = replaced
        .iter()
        .filter(|(file, _)| file == "05-modules.fipe")
        .count();
    assert_eq!(in_example, 2, "{replaced:?}");
    assert!(
        replaced.iter().all(|(_, old)| old == "Polar"),
        "{replaced:?}"
    );
    assert!(
        replaced
            .iter()
            .filter(|(file, _)| file == "geometry.fipe")
            .count()
            >= 3,
        "{replaced:?}"
    );
}

/// A library and the file that imports from it, written for a test.
fn library() -> (PathBuf, PathBuf) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rename é # %");
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("lib.fipe");
    let main = dir.join("main.fipe");
    std::fs::write(&lib, "pub inc = n => n + 1\n").unwrap();
    std::fs::write(&main, "use lib.inc\nx = inc 2\ny = inc x\n").unwrap();
    (lib, main)
}

#[test]
fn renaming_a_pub_binding_rewrites_it_in_the_file_that_imports_it() {
    let (lib, main) = library();
    let text = std::fs::read_to_string(&lib).unwrap();
    let replies = exchange(&[
        open(&uri(&lib), &text),
        rename(1, &uri(&lib), find(&text, "inc"), "step"),
    ]);
    let replaced = renamed(&replies, 1);
    let expected: Vec<(String, String)> = [
        ("lib.fipe", "inc"),
        ("main.fipe", "inc"),
        ("main.fipe", "inc"),
        ("main.fipe", "inc"),
    ]
    .iter()
    .map(|(file, old)| (file.to_string(), old.to_string()))
    .collect();
    assert_eq!(replaced, expected);
    // From the importing file, the definition and the `use` move too.
    let text = std::fs::read_to_string(&main).unwrap();
    let replies = exchange(&[
        open(&uri(&main), &text),
        rename(2, &uri(&main), find(&text, "inc 2"), "step"),
    ]);
    assert_eq!(renamed(&replies, 2), expected);
    // Definition of the imported value answers its binding in the
    // library.
    let replies = exchange(&[
        open(&uri(&main), &text),
        at(
            3,
            "textDocument/definition",
            &uri(&main),
            find(&text, "inc 2"),
        ),
    ]);
    let found = &message(&replies, 3)["result"][0];
    assert_eq!(found["uri"], uri(&lib).as_str(), "{replies:?}");
    assert_eq!(found["range"]["start"]["character"], 4);
}

#[test]
fn a_local_renames_within_its_arm_and_a_prelude_name_is_refused() {
    let path = root().join("scratch/local.fipe");
    let text = "f = n => n + n\nn = 1\n";
    let uri = uri(&path);
    let replies = exchange(&[
        open(&uri, text),
        rename(1, &uri, (0, 9), "m"),
        rename(2, &uri, (0, 4), "Big"),
        open(&uri, "x = len [1]\n"),
        rename(3, &uri, (0, 5), "size"),
    ]);
    let edits = &message(&replies, 1)["result"]["changes"][&uri];
    // The parameter and its two uses; the later top-level `n` stays.
    assert_eq!(edits.as_array().unwrap().len(), 3, "{replies:?}");
    assert_eq!(message(&replies, 2)["error"]["code"], -32602);
    assert_eq!(message(&replies, 3)["error"]["code"], -32803);
    refusal(&replies, 2, &cli::LSP_RENAME_NAME);
    refusal(&replies, 3, &cli::LSP_RENAME_EXTERNAL);
}

fn formatting(id: u64, uri: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "textDocument/formatting",
        "params": {
            "textDocument": {"uri": uri},
            "options": {"tabSize": 4, "insertSpaces": true},
        },
    })
}

#[test]
fn formatting_lays_out_a_file_and_refuses_one_with_errors() {
    let path = root().join("scratch/format.fipe");
    let uri = uri(&path);
    let messy = "x  =   1   \nf = n => {\nm = n + x\n        m\n}\n\n\n";
    let replies = exchange(&[
        open(&uri, messy),
        formatting(1, &uri),
        open(&uri, "x = = 1\n"),
        formatting(2, &uri),
    ]);
    let edits = message(&replies, 1)["result"].as_array().unwrap();
    assert_eq!(edits.len(), 1, "{replies:?}");
    assert_eq!(
        edits[0]["newText"],
        "x = 1\nf = n => {\n    m = n + x\n    m\n}\n"
    );
    assert_eq!(message(&replies, 2)["error"]["code"], -32803);
}

/// Change layout without changing the input's first-line newline convention.
fn dirty(text: &str) -> String {
    let newline =
        if text.find('\n').is_some_and(|at| text[..at].ends_with('\r')) {
            "\r\n"
        } else {
            "\n"
        };
    text.lines()
        .map(|line| {
            let line = line.trim_start();
            if line.starts_with("##") {
                format!("{line}{newline}")
            } else {
                format!("{line}  {newline}")
            }
        })
        .collect()
}

#[test]
fn dirty_layout_retains_lf_and_crlf_fixed_points() {
    let uri = uri(&root().join("scratch/format-endings.fipe"));
    for newline in ["\n", "\r\n"] {
        let text = ["x = 1", "f = n => {", "    n + x", "}", ""].join(newline);
        let messy = dirty(&text);
        assert_ne!(messy, text);
        let again = fipe_lsp::format::format(&messy).unwrap();
        assert_eq!(again, text);
        assert_eq!(
            parse::parse(lex::lex(&again)),
            parse::parse(lex::lex(&text))
        );
        let replies = exchange(&[open(&uri, &text), formatting(1, &uri)]);
        assert_eq!(message(&replies, 1)["result"], json!([]));
    }
}

#[test]
fn the_examples_converge_to_the_selected_default_and_stay_there() {
    for entry in std::fs::read_dir(examples()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "fipe") {
            continue;
        }
        let authored = std::fs::read_to_string(&path).unwrap();
        let text = fipe_lsp::format::format(&authored).unwrap();
        assert_eq!(
            fipe_lsp::format::format(&text).unwrap(),
            text,
            "{}",
            path.display()
        );
        // Flattened indentation and spread gaps come back to the same
        // text, which therefore parses to the same tree.
        // A doc's trailing spaces are its own (a Markdown line break).
        let messy = dirty(&text);
        let again = fipe_lsp::format::format(&messy).unwrap();
        assert_eq!(again, text, "{}", path.display());
        assert_eq!(
            parse::parse(lex::lex(&again)),
            parse::parse(lex::lex(&text))
        );
        // Over the wire, an example formats to no edit.
        let uri = uri(&path);
        let replies = exchange(&[open(&uri, &text), formatting(1, &uri)]);
        assert_eq!(
            message(&replies, 1)["result"],
            json!([]),
            "{}",
            path.display()
        );
    }
}

#[test]
fn formatting_is_syntax_based_even_with_unknown_names() {
    let uri = uri(&root().join("scratch/format-semantic.fipe"));
    let text = "unknown  =   missing\n";
    let replies = exchange(&[open(&uri, text), formatting(1, &uri)]);
    let edits = message(&replies, 1)["result"].as_array().unwrap();
    assert_eq!(edits[0]["newText"], format::format(text).unwrap());
}

/// Apply UTF-8 wire edits to a fixture, so assertions distinguish same-spelled sites.
fn edited(replies: &[Value], id: u64, path: &Path) -> String {
    let mut text = std::fs::read_to_string(path).unwrap();
    let Some(edits) =
        message(replies, id)["result"]["changes"][uri(path)].as_array()
    else {
        return text;
    };
    let offset = |position: &Value| {
        let line = usize::try_from(position["line"].as_u64().unwrap()).unwrap();
        let character =
            usize::try_from(position["character"].as_u64().unwrap()).unwrap();
        text.split('\n')
            .take(line)
            .map(|line| line.len() + 1)
            .sum::<usize>()
            + character
    };
    let mut replacements: Vec<_> = edits
        .iter()
        .map(|edit| {
            (
                offset(&edit["range"]["start"]),
                offset(&edit["range"]["end"]),
                edit["newText"].as_str().unwrap(),
            )
        })
        .collect();
    replacements.sort_unstable_by_key(|edit| edit.0);
    for (start, end, new) in replacements.into_iter().rev() {
        text.replace_range(start..end, new);
    }
    text
}

#[test]
fn a_module_keeps_its_source_when_its_local_alias_changes() {
    use std::fs;

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("module-names");
    let host = dir.join("host");
    fs::create_dir_all(&host).unwrap();
    let file = dir.join("math.fipe");
    let declaration = host.join("math.fipe");
    let declaration_file = dir.join("decl.fipi");
    fs::write(&file, "pub n = 4\n").unwrap();
    fs::write(&declaration, "pub n: Integer\n").unwrap();
    fs::write(&declaration_file, "pub n: Integer\n").unwrap();
    let entry = dir.join("entry.fipe");
    let document = uri(&entry);
    for (module, source, options) in [
        ("math", &file, json!({})),
        ("math", &declaration, json!({"host":host})),
        (
            "demo.math",
            &declaration_file,
            json!({"declarations":[{"module":"demo.math","path":declaration_file}]}),
        ),
    ] {
        let direct = format!("use {module}\nmath.n\n");
        let alias = format!("use {module} as tools\ntools.n\n");
        fs::write(&entry, &alias).unwrap();
        let replies = common::exchange_with(
            &options,
            &[
                open(&document, &direct),
                rename(1, &document, (0, 4), "tools"),
                rename(2, &document, (1, 0), "tools"),
                at(3, "textDocument/definition", &document, (1, 5)),
                common::change(&document, &alias),
                rename(4, &document, (1, 0), "steps"),
                at(5, "textDocument/definition", &document, (1, 6)),
            ],
        );
        for id in [1, 2] {
            let error = &message(&replies, id)["error"];
            assert_eq!(error["code"], -32803);
            assert_eq!(
                error["message"],
                "error[CLI149] cli.lsp.rename-module: a module cannot be renamed directly"
            );
        }
        for id in [3, 5] {
            assert_eq!(message(&replies, id)["result"][0]["uri"], uri(source));
        }
        let changes = &message(&replies, 4)["result"]["changes"];
        assert_eq!(changes.as_object().unwrap().len(), 1);
        assert_eq!(
            edited(&replies, 4, &entry),
            alias.replace("tools", "steps")
        );
    }
}

#[test]
fn explicit_aliases_with_the_original_spelling_rename_independently() {
    let directory =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("rename-same-alias");
    std::fs::create_dir_all(&directory).unwrap();
    let lib = directory.join("lib.fipe");
    let main = directory.join("main.fipe");
    std::fs::write(&lib, "pub x = 7\n").unwrap();
    let text = "use lib.[x as x]\nx\nuse lib.x as other\nother\nuse lib as module\nmodule.x\nuse module.x as selected\nselected\nf = x => x\nx = 9\nx\n";
    std::fs::write(&main, text).unwrap();
    let replies = exchange(&[
        open(&uri(&main), text),
        rename(1, &uri(&main), (0, 14), "chosen"),
        rename(2, &uri(&main), find(text, "module.x"), "library"),
        references(4, &uri(&main), (1, 0), false),
        references(5, &uri(&main), (1, 0), true),
        rename(6, &uri(&main), find(text, "module.x"), "self"),
        open(&uri(&lib), "pub x = 7\n"),
        rename(3, &uri(&lib), (0, 4), "value"),
    ]);
    assert_eq!(
        edited(&replies, 1, &main),
        text.replacen("as x]\nx", "as chosen]\nchosen", 1)
    );
    assert_eq!(edited(&replies, 1, &lib), "pub x = 7\n");
    assert_eq!(
        edited(&replies, 2, &main),
        text.replace("as module", "as library")
            .replace("module.x", "library.x")
    );
    assert_eq!(
        edited(&replies, 3, &main),
        text.replace("lib.[x as", "lib.[value as")
            .replace("lib.x as", "lib.value as")
            .replace("module.x", "module.value")
    );
    assert_eq!(edited(&replies, 3, &lib), "pub value = 7\n");
    assert_eq!(message(&replies, 6)["error"]["code"], -32602, "{replies:?}");
    refusal(&replies, 6, &cli::LSP_RENAME_SELF);
    let uses = message(&replies, 4)["result"].as_array().unwrap();
    assert_eq!(uses.len(), 1, "{replies:?}");
    assert_eq!(
        uses[0]["range"]["start"],
        json!({ "line": 1, "character": 0 })
    );
    assert_eq!(message(&replies, 5)["result"].as_array().unwrap().len(), 2);
}

#[test]
fn public_alias_rename_follows_chains_and_preserves_downstream_explicit_aliases(
) {
    let directory =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("rename-public-alias");
    std::fs::create_dir_all(&directory).unwrap();
    let lib = directory.join("lib.fipe");
    let facade = directory.join("facade.fipe");
    let bridge = directory.join("bridge.fipe");
    let main = directory.join("main.fipe");
    std::fs::write(&lib, "pub x = 7\n").unwrap();
    let public = "pub use lib.x as publicname\n";
    std::fs::write(&facade, public).unwrap();
    std::fs::write(&bridge, "pub use facade.publicname\n").unwrap();
    let text = "use bridge.publicname as local\nlocal\nuse bridge as b\nb.publicname\n";
    std::fs::write(&main, text).unwrap();
    let replies = exchange(&[
        open(&uri(&facade), public),
        rename(1, &uri(&facade), find(public, "publicname"), "answer"),
        open(&uri(&main), text),
        rename(2, &uri(&main), (3, 2), "answer"),
        references(3, &uri(&main), (3, 2), false),
    ]);
    assert_eq!(
        message(&replies, 3)["result"].as_array().unwrap().len(),
        3,
        "{replies:?}"
    );
    for id in [1, 2] {
        assert_eq!(edited(&replies, id, &lib), "pub x = 7\n");
        assert_eq!(edited(&replies, id, &facade), "pub use lib.x as answer\n");
        assert_eq!(edited(&replies, id, &bridge), "pub use facade.answer\n");
        assert_eq!(
            edited(&replies, id, &main),
            text.replace("publicname", "answer")
        );
    }
}

#[test]
fn companion_module_alias_rename_keeps_the_child_file_identity() {
    let directory =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("rename-child-alias");
    std::fs::create_dir_all(directory.join("main")).unwrap();
    let main = directory.join("main.fipe");
    let child = directory.join("main/helper.fipe");
    let client = directory.join("client.fipe");
    let public = "pub use self.helper as support\n";
    std::fs::write(&main, public).unwrap();
    std::fs::write(&child, "pub x = 7\n").unwrap();
    std::fs::write(&client, "use main\nmain.support.x\n").unwrap();
    let replies = exchange(&[
        open(&uri(&main), public),
        rename(1, &uri(&main), find(public, "support"), "kit"),
    ]);
    assert_eq!(edited(&replies, 1, &main), "pub use self.helper as kit\n");
    assert_eq!(edited(&replies, 1, &client), "use main\nmain.kit.x\n");
    assert_eq!(edited(&replies, 1, &child), "pub x = 7\n");
}

#[test]
fn a_type_alias_renames_annotations_records_and_patterns_but_not_type_parameters(
) {
    let directory =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("rename-type-alias");
    std::fs::create_dir_all(&directory).unwrap();
    let lib = directory.join("lib.fipe");
    let main = directory.join("main.fipe");
    let library = "pub type Point { pub x: Integer }\n";
    std::fs::write(&lib, library).unwrap();
    let text = "use lib.Point as Point\np: Point = Point { x: 1 }\nf = Point { x, .. } => x\ntype Wrapper<Point> { pub value: Point }\n";
    std::fs::write(&main, text).unwrap();
    let replies = exchange(&[
        open(&uri(&main), text),
        rename(1, &uri(&main), (0, 17), "Shape"),
        open(&uri(&lib), library),
        rename(2, &uri(&lib), find(library, "Point"), "Shape"),
    ]);
    assert_eq!(edited(&replies, 1, &main), "use lib.Point as Shape\np: Shape = Shape { x: 1 }\nf = Shape { x, .. } => x\ntype Wrapper<Point> { pub value: Point }\n");
    assert_eq!(edited(&replies, 1, &lib), library);
    assert_eq!(
        edited(&replies, 2, &main),
        text.replacen("lib.Point", "lib.Shape", 1)
    );
    assert_eq!(edited(&replies, 2, &lib), library.replace("Point", "Shape"));
}

#[test]
fn a_public_alias_cannot_capture_a_name_in_a_consumer() {
    let directory =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("rename-alias-capture");
    std::fs::create_dir_all(&directory).unwrap();
    let lib = directory.join("lib.fipe");
    let facade = directory.join("facade.fipe");
    let main = directory.join("main.fipe");
    std::fs::write(&lib, "pub x = 7\n").unwrap();
    let public = "pub use lib.x as value\n";
    std::fs::write(&facade, public).unwrap();
    std::fs::write(&main, "use facade.value\nanswer = 1\nvalue + answer\n")
        .unwrap();
    let replies = exchange(&[
        open(&uri(&facade), public),
        rename(1, &uri(&facade), find(public, "value"), "answer"),
    ]);
    assert_eq!(message(&replies, 1)["error"]["code"], -32602, "{replies:?}");
    refusal(&replies, 1, &cli::LSP_RENAME_CONFLICT);
}

#[test]
fn rename_uses_the_member_segment_when_a_module_and_export_share_a_name() {
    let directory =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("rename-same-segments");
    std::fs::create_dir_all(&directory).unwrap();
    let lib = directory.join("x.fipe");
    let main = directory.join("main.fipe");
    std::fs::write(&lib, "pub x = 7\n").unwrap();
    let text = "use x\nx.x\n";
    std::fs::write(&main, text).unwrap();
    let replies = exchange(&[
        open(&uri(&main), text),
        rename(1, &uri(&main), (1, 2), "answer"),
        rename(2, &uri(&main), (1, 0), "renamed"),
    ]);
    assert_eq!(edited(&replies, 1, &main), "use x\nx.answer\n");
    assert_eq!(edited(&replies, 1, &lib), "pub answer = 7\n");
    assert_eq!(message(&replies, 2)["error"]["code"], -32803, "{replies:?}");
    refusal(&replies, 2, &cli::LSP_RENAME_MODULE);
}

#[test]
fn explicit_layout_options_reach_the_same_formatter_through_lsp() {
    let path = root().join("scratch/optional-layout.fipe");
    let document = uri(&path);
    let text = "type C { short: I64, longer: String }\npub f: I64 -> I64 = x => if x == 0 { 1 } else { x }\nresult = xs | a |: b |! c || d && e\n";
    let mut options = format::Options::default();
    for (key, value) in [
        ("signature", "aligned-arrow"),
        ("fields", "value-end"),
        ("body", "expanded"),
        ("pipes", "indented"),
    ] {
        options.set(key, value).unwrap();
    }
    let expected = format::format_with(text, options).unwrap();
    let format = |id| json!({ "jsonrpc": "2.0", "id": id, "method": "textDocument/formatting", "params": { "textDocument": { "uri": document }, "options": { "tabSize": 4, "insertSpaces": true } } });
    let replies = exchange_with_formatting(
        &[
            open(&document, text),
            format(1),
            open(&document, &expected),
            format(2),
        ],
        &json!({ "signature": "aligned-arrow", "fields": "value-end", "body": "expanded", "pipes": "indented", "width": 100 }),
    );
    assert_eq!(
        message(&replies, 1)["result"][0]["newText"],
        expected,
        "{replies:?}"
    );
    assert_eq!(message(&replies, 2)["result"], json!([]), "{replies:?}");
}

#[test]
fn invalid_formatting_options_are_rejected_during_initialization() {
    for (formatting, entry) in [
        (json!({"body":"wide"}), &cli::FORMAT_BODY),
        (json!({"fields":"bad"}), &cli::FORMAT_FIELDS),
        (json!({"width":0}), &cli::FORMAT_WIDTH),
        (json!({"width":"80"}), &cli::LSP_WIDTH_TYPE),
        (json!({"signature":true}), &cli::LSP_STYLE_TYPE),
        (json!({"docs":"unknown"}), &cli::FORMAT_DOCS),
        (json!({"docs":true}), &cli::LSP_STYLE_TYPE),
        (json!([]), &cli::LSP_FORMATTING),
        (json!({"signature":"é\nstyle"}), &cli::FORMAT_SIGNATURE),
        (json!({"pipes":"bad"}), &cli::FORMAT_PIPES),
        (json!({"key\u{2028}word":"value"}), &cli::FORMAT_SETTING),
    ] {
        let replies = exchange_with_formatting(&[], &formatting);
        refusal(&replies, 0, entry);
        assert_eq!(
            message(&replies, 0)["error"]["code"],
            -32602,
            "{replies:?}"
        );
    }
}

#[test]
fn documentation_styles_format_and_navigate_with_utf8_and_utf16_crlf() {
    let path = root().join("scratch/doc-layout.fipe");
    let document = uri(&path);
    let source = "## Module.\n\n## - x: Résumé 😀 [`f`]  \n##   \\ \n##   \\ | Input | Meaning |\n##   \\ |---|---|\npub f: I64 -> I64 = x => x + 1\nf 2\n".replace('\n', "\r\n");
    for style in ["entries", "staircase-named", "staircase", "beside"] {
        let mut options = format::Options::default();
        options.set("docs", style).unwrap();
        options.set("signature", "aligned-arrow").unwrap();
        options.set("body", "expanded").unwrap();
        let expected = format::format_with(&source, options).unwrap();
        for encoding in ["utf-8", "utf-16"] {
            let position = |offset| {
                let prefix = &expected[..offset];
                let line = u32::try_from(prefix.matches('\n').count()).unwrap();
                let row = prefix.rsplit('\n').next().unwrap();
                let character = if encoding == "utf-16" {
                    row.encode_utf16().count()
                } else {
                    row.len()
                };
                (line, u32::try_from(character).unwrap())
            };
            let link = position(expected.find("[`f`]").unwrap() + 2);
            let declaration = position(expected.find("pub f:").unwrap() + 4);
            let format = |id| json!({ "jsonrpc": "2.0", "id": id, "method": "textDocument/formatting", "params": { "textDocument": { "uri": document }, "options": { "tabSize": 4, "insertSpaces": true } } });
            let replies = exchange_with_encoding(
                &[
                    open(&document, &source),
                    format(1),
                    open(&document, &expected),
                    format(2),
                    at(3, "textDocument/definition", &document, link),
                    references(4, &document, declaration, true),
                    at(5, "textDocument/hover", &document, declaration),
                ],
                &json!({"docs":style, "signature":"aligned-arrow", "body":"expanded"}),
                encoding,
            );
            assert_eq!(message(&replies, 1)["result"][0]["newText"], expected);
            assert_eq!(message(&replies, 2)["result"], json!([]));
            assert_eq!(
                message(&replies, 3)["result"][0]["uri"],
                document,
                "{replies:?}"
            );
            assert_eq!(
                message(&replies, 3)["result"][0]["range"]["start"],
                json!({"line": declaration.0, "character": declaration.1}),
                "{replies:?}"
            );
            assert_eq!(
                message(&replies, 4)["result"].as_array().unwrap().len(),
                3,
                "{replies:?}"
            );
            assert!(
                message(&replies, 5)["result"]["contents"]["value"]
                    .as_str()
                    .unwrap()
                    .contains("Résumé"),
                "{replies:?}"
            );
        }
    }
}

#[test]
fn formatter_file_config_is_shared_and_explicit_editor_keys_override_it() {
    let directory = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("format-file-config");
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("fipefmt.yaml"),
        "signature: compact\nbody: compact\nwidth: 72\n",
    )
    .unwrap();
    let document = uri(&directory.join("input.fipe"));
    let source = "f: I64 -> I64 = x => if x == 0 { 1 } else { x }\n";
    let mut configured = format::Options {
        width: 72,
        ..format::Options::default()
    };
    configured.set("signature", "compact").unwrap();
    configured.set("body", "compact").unwrap();
    let expected = format::format_with(source, configured).unwrap();
    let replies =
        exchange(&[open(&document, source), formatting(1, &document)]);
    assert_eq!(
        message(&replies, 1)["result"][0]["newText"],
        expected,
        "{replies:?}"
    );
    configured.set("signature", "shared").unwrap();
    configured.set("body", "expanded").unwrap();
    let expected = format::format_with(source, configured).unwrap();
    let replies = exchange_with_formatting(
        &[open(&document, source), formatting(1, &document)],
        &json!({"signature":"shared", "body":"expanded"}),
    );
    assert_eq!(
        message(&replies, 1)["result"][0]["newText"],
        expected,
        "{replies:?}"
    );
    std::fs::write(directory.join("fipefmt.yaml"), "width: 0\n").unwrap();
    let replies =
        exchange(&[open(&document, source), formatting(1, &document)]);
    assert_eq!(message(&replies, 1)["error"]["code"], -32803, "{replies:?}");
    assert!(message(&replies, 1)["error"]["message"]
        .as_str()
        .unwrap()
        .contains("fipefmt.yaml: error[CLI046] cli.format-width:"));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn formatting_preserves_open_text_locations_and_diagnostics() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("open text");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a é.fipe");
    let document = uri(&path);
    let disk = "disk=1\n";
    std::fs::write(&path, disk).unwrap();
    let name = fipe_host::display_path(&path);
    let text = "u = \"ñ 🌱\" + )\r\nq: =\r\n";
    for (encoding, character) in [("utf-8", 16), ("utf-16", 13)] {
        let replies = exchange_with_encoding(
            &[
                formatting(1, &document),
                open(&document, text),
                formatting(2, &document),
                common::change(&document, "x   =  1\r\n"),
                formatting(3, &document),
            ],
            &json!({}),
            encoding,
        );
        refusal(&replies, 1, &cli::LSP_DOCUMENT);
        assert_eq!(
            message(&replies, 2)["error"],
            json!({
                "code":-32803,
                "message":format!(
                    "{name}:1:13: error[SYN002] syntax.expected: expected an expression; \
                     {name}:2:4: error[SYN002] syntax.expected: expected a type"
                ),
            })
        );
        let first = &replies[2]["params"]["diagnostics"][0];
        assert_eq!(first["range"]["start"]["character"], character);
        assert_eq!(first["data"]["id"], "SYN002");
        assert_eq!(first["message"], "expected an expression");
        assert_eq!(message(&replies, 3)["result"][0]["newText"], "x = 1\r\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), disk);
    }
}

#[test]
fn invalid_replacement_keeps_later_edits_and_published_line_endings() {
    let document = uri(&root().join("scratch/lines.fipe"));
    let text =
        "n: Integer = Compile (fault \"left\\n\u{2028}\u{2029}\\tright\")\nn\n";
    for encoding in ["utf-8", "utf-16"] {
        let replies = exchange_with_encoding(
            &[
                open(&document, text),
                rename(1, &document, (0, 0), "x\n\u{2028}\u{2029}\té"),
                rename(2, &document, (0, 0), "count"),
            ],
            &json!({}),
            encoding,
        );
        let published = &replies[1]["params"]["diagnostics"][0];
        assert_eq!(published["code"], "check.message");
        assert_eq!(published["data"]["id"], "CHK009");
        assert_eq!(published["message"], "the value demanded at compile time Faults: left\n\u{2028}\u{2029}\tright");
        refusal(&replies, 1, &cli::LSP_RENAME_NAME);
        let text = message(&replies, 1)["error"]["message"].as_str().unwrap();
        assert!(text.contains(r"x\n\u{2028}\u{2029}\té"));
        assert!(text.contains("one name with the same initial case"));
        let edits = message(&replies, 2)["result"]["changes"][&document]
            .as_array()
            .unwrap();
        assert_eq!(edits.len(), 2);
        assert!(edits.iter().all(|edit| edit["newText"] == "count"));
    }
}
