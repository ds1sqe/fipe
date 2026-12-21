//! An entry `app.fipe` beside a file module named `main` or `other`: the
//! module's name is ordinary, so both run and fault alike.

use super::*;

const MODULE: &str =
    "pub n = 8\npub boom: Integer -> Integer = n => fault \"in module\"\n";

/// `fipe run app.fipe` for `entry` using the module `name`, and what
/// `fipe check` says of it.
fn beside(tag: &str, name: &str, entry: &str) -> [(String, String, i32); 2] {
    let dir = scratch(&format!("entry-names-{tag}-{name}"));
    fs::write(dir.join(format!("{name}.fipe")), MODULE).unwrap();
    fs::write(dir.join("app.fipe"), entry.replace("MODULE", name)).unwrap();
    ["run", "check"]
        .map(|command| shown(&fipe(&dir, &[command, "app.fipe"], b"")))
}

/// The results for `main` and `other` agree apart from the name; those
/// of `main` are returned.
fn paired(tag: &str, entry: &str) -> [(String, String, i32); 2] {
    let main = beside(tag, "main", entry);
    let other = beside(tag, "other", entry);
    for (main, other) in main.iter().zip(&other) {
        assert_eq!(other.0.replace("other", "main"), main.0);
        assert_eq!(other.1.replace("other", "main"), main.1);
        assert_eq!(other.2, main.2);
    }
    main
}

#[test]
fn an_entry_runs_a_file_module_named_main() {
    let [run, check] = paired("runs", "use MODULE\nMODULE.n\n");
    assert_eq!(run, ("8\n".into(), String::new(), 0));
    assert_eq!(check.2, 0);
}

#[test]
fn a_fault_in_a_file_module_named_main_is_in_its_text() {
    let [run, _] = paired("module", "use MODULE\nMODULE.boom 3\n");
    assert_eq!(
        run,
        (
            String::new(),
            "fault in main at 2:37: error[RUN009] run.message: in module\n"
                .into(),
            1
        )
    );
}

#[test]
fn an_entrys_own_fault_is_in_the_entry_beside_a_file_module_named_main() {
    let [run, _] = paired("entry", "use MODULE\nfault \"in entry\"\n");
    assert_eq!(
        run,
        (
            String::new(),
            "fault in main at 2:1: error[RUN009] run.message: in entry\n"
                .into(),
            1
        )
    );
}
