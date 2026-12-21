//! `main` is an ordinary module name: a host module and a file module
//! of that name load, run and fault as one named `other` does.

use super::*;

const MODULE: &str =
    "pub n = 8\npub boom: Integer -> Integer = n => fault \"in module\"\n";

/// The text a session writes for the same lines with the module named
/// `name`: loaded as a host declaration by a Rust caller, or as a file.
fn session(name: &str, as_file: bool) -> Vec<String> {
    let mut repl = Repl::new();
    let mut out = Vec::new();
    if as_file {
        let outs = test_feed(&mut repl, format!("use {name}\n\n").as_bytes());
        let path = format!("{name}.fipe");
        let id = file_request(&outs, &path);
        out.push(written(
            test_file(&mut repl, &id, &path, Some(MODULE)).unwrap(),
        ));
    } else {
        let sources = [(name, MODULE)];
        out.push(written(
            test_host_sources(&mut repl, "dir", &sources).unwrap(),
        ));
        out.push(written(test_feed(
            &mut repl,
            format!("use {name}\n\n").as_bytes(),
        )));
    }
    for line in [
        format!("{name}.n"),
        format!("{name}.boom 3"),
        "fault \"in line\"".into(),
    ] {
        out.push(written(test_feed(
            &mut repl,
            format!("{line}\n\n").as_bytes(),
        )));
    }
    out
}

fn assert_like_other(as_file: bool) -> Vec<String> {
    let main = session("main", as_file);
    let other = session("other", as_file);
    let renamed: Vec<String> = other
        .iter()
        .map(|text| text.replace("other", "main"))
        .collect();
    assert_eq!(renamed, main);
    main
}

#[test]
fn a_host_module_named_main_loads_runs_and_faults_in_its_own_text() {
    let main = assert_like_other(false);
    assert_eq!(main[0], "host: dir\nfipe> ");
    assert_eq!(main[2], "8\nfipe> ");
    // The fault is in the module's text, at the module's own file name.
    assert!(
        main[3].starts_with("fault at dir/main.fipe:2:37: error[RUN009] run.message: in module\n"),
        "{}",
        main[3]
    );
    assert!(
        main[3].contains("pub boom: Integer -> Integer = n => fault"),
        "{}",
        main[3]
    );
    // The line's own fault is in the line, not in the module.
    assert!(!main[4].contains("main.fipe"), "{}", main[4]);
    assert!(main[4].contains("in line"), "{}", main[4]);
}

#[test]
fn a_file_module_named_main_loads_runs_and_faults_in_its_own_text() {
    let main = assert_like_other(true);
    assert_eq!(main[1], "8\nfipe> ");
    assert!(
        main[2].starts_with(
            "fault at main.fipe:2:37: error[RUN009] run.message: in module\n"
        ),
        "{}",
        main[2]
    );
    assert!(!main[3].contains("main.fipe"), "{}", main[3]);
    assert!(main[3].contains("in line"), "{}", main[3]);
}

#[test]
fn a_host_replacement_with_a_module_named_main_keeps_the_session() {
    let mut repl = Repl::new();
    written(
        test_host_sources(&mut repl, "old", &[("helper", "pub n = 7")])
            .unwrap(),
    );
    let replaced = written(
        test_host_sources(&mut repl, "new", &[("main", "pub n = 8")]).unwrap(),
    );
    assert_eq!(replaced, "host: new\nfipe> ");
    let result = written(test_feed(&mut repl, b"use main\nmain.n\n\n"));
    assert!(result.ends_with("8\nfipe> "), "{result}");
}

#[test]
fn the_host_directory_command_asks_for_its_six_files_and_never_for_main() {
    let mut repl = Repl::new();
    let mut outs = test_feed(&mut repl, b":host dir\n");
    let mut asked = Vec::new();
    for (_, text) in &HOST {
        let [Out::File { id, path }] = outs.as_slice() else {
            panic!("expected a file request: {outs:?}")
        };
        asked.push(path.clone());
        let (id, path) = (id.clone(), path.clone());
        outs = test_file(&mut repl, &id, &path, Some(text)).unwrap();
    }
    let names = ["commands", "fs", "sys", "cli", "text", "config"];
    assert_eq!(asked, names.map(|name| format!("dir/{name}.fipe")));
    assert_eq!(written(outs), "host: dir\nfipe> ");
}
