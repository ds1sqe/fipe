//! Editor inspection of values without host calls.

use super::*;

#[test]
fn editor_inspects_values_without_calling_the_host() {
    let dir = directory("inspect-values");
    inspection::controls(&dir);
    let path = dir.join("controls.fipe");
    let source = fs::read_to_string(&path).unwrap();
    let partial = "use probe\nheld = probe.sample\nheld.";
    let refused = "use probe\nCompile ((probe.provider ()) + 2)";
    let declarations = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../adaptor/host/host/decl");
    // Match the evaluator's working directory as well as its source and declarations.
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_fipe-lsp"))
        .current_dir(&dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = server.stdin.take().unwrap();
    let edit = |version: u32, text: &str| {
        let mut message = changed(&path, text);
        message["params"]["textDocument"]["version"] = json!(version);
        message
    };
    for message in [
        initialize(0, &json!({"host":declarations})),
        open(&path, &source),
        at(1, "textDocument/hover", &path, 1, 8),
        changed(&path, partial),
        at(2, "textDocument/completion", &path, 2, 5),
        edit(3, refused),
        at(3, "textDocument/hover", &path, 1, 18),
        edit(4, "use probe\nprobe.provider ()"),
        at(4, "textDocument/hover", &path, 1, 8),
        json!({"jsonrpc":"2.0","id":5,"method":"shutdown"}),
        json!({"jsonrpc":"2.0","method":"exit"}),
    ] {
        transport::write(&mut input, &message).unwrap();
    }
    drop(input);
    let output = server.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies = decode(output.stdout);
    for id in [1, 2, 4] {
        assert_eq!(diagnostics_before(&replies, id, &path), &json!([]));
    }
    assert_eq!(
        response(&replies, 1)["result"]["contents"]["value"],
        "```fipe\nprobe.sample.observed: Integer\n```"
    );
    let members = response(&replies, 2)["result"].as_array().unwrap();
    for label in ["value", "observed", "show", "default"] {
        assert!(
            members.iter().any(|item| item["label"] == label),
            "{members:?}"
        );
    }
    let diagnostic = &diagnostics_before(&replies, 3, &path)[0];
    assert_eq!(
        diagnostic["message"],
        "timing requires compile; input `probe.provider` is not pure"
    );
    assert_eq!(
        diagnostic["range"]["start"],
        json!({"line":1,"character":10})
    );
    assert_eq!(
        response(&replies, 4)["result"]["contents"]["value"],
        "```fipe\nprobe.provider: () -> Integer\n```"
    );
    assert_eq!(fs::read(dir.join("calls")).unwrap(), b"");
}
