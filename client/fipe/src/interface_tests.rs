use super::place;
use std::{fs, path::PathBuf};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "fipe-interface-place-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_new_output_is_linked_and_the_temporary_file_goes() {
    let dir = scratch("new");
    let (temporary, output) = (dir.join("t.tmp"), dir.join("out"));
    fs::write(&temporary, b"new").unwrap();
    place(&temporary, &output, false).unwrap();
    assert_eq!(fs::read(&output).unwrap(), b"new");
    assert_eq!(names(&dir), ["out"]);
}

#[test]
fn an_output_made_meanwhile_is_kept_whole_and_the_temporary_file_goes() {
    let dir = scratch("meanwhile");
    let (temporary, output) = (dir.join("t.tmp"), dir.join("out"));
    fs::write(&output, b"first").unwrap();
    fs::write(&temporary, b"second").unwrap();
    let (status, line) = place(&temporary, &output, false).unwrap_err();
    assert_eq!(status, 2);
    assert!(
        line.contains("error[CLI166] cli.interface-exists"),
        "{line}"
    );
    assert_eq!(fs::read(&output).unwrap(), b"first");
    assert_eq!(names(&dir), ["out"]);
}

#[test]
fn a_replacing_place_renames_over_the_output() {
    let dir = scratch("replace");
    let (temporary, output) = (dir.join("t.tmp"), dir.join("out"));
    fs::write(&output, b"old").unwrap();
    fs::write(&temporary, b"new").unwrap();
    place(&temporary, &output, true).unwrap();
    assert_eq!(fs::read(&output).unwrap(), b"new");
    assert_eq!(names(&dir), ["out"]);
}

#[test]
fn a_failed_rename_or_link_leaves_no_temporary_file() {
    for replacing in [true, false] {
        let dir = scratch(&format!("failed-{replacing}"));
        let (temporary, output) = (dir.join("t.tmp"), dir.join("out"));
        fs::create_dir(&output).unwrap();
        fs::write(&temporary, b"new").unwrap();
        let (status, line) = place(&temporary, &output, replacing).unwrap_err();
        assert_eq!(status, 2);
        let entry = if replacing { "CLI168" } else { "CLI166" };
        assert!(line.contains(&format!("error[{entry}]")), "{line}");
        assert_eq!(names(&dir), ["out"]);
    }
}
