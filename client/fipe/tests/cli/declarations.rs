//! Exporting host declarations and protecting existing destinations.

use super::*;

/// Export paths stay OS strings, as formatting paths do.
fn export_declarations(arguments: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fipe"))
        .arg("host-declarations")
        .args(arguments)
        .output()
        .unwrap()
}
fn assert_exported(directory: &Path) {
    let mut names: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "cli.fipe",
            "commands.fipe",
            "fs.fipe",
            "sys.fipe",
            "text.fipe",
            "time_effects.fipe",
            "time_types.fipe"
        ]
        .map(std::ffi::OsString::from)
    );
    for (namespace, source) in fipe_host::sources() {
        assert_eq!(
            fs::read(directory.join(format!("{namespace}.fipe"))).unwrap(),
            source.as_bytes()
        );
    }
}
#[test]
fn host_declarations_exports_exact_sources_and_preserves_existing_destination()
{
    let root = scratch("host-declarations-exact");
    let directory = root.join("standard");
    let output = export_declarations(&[directory.as_os_str()]);
    assert_eq!(shown(&output), (String::new(), String::new(), 0));
    assert_exported(&directory);
    fs::write(directory.join("sentinel"), b"keep").unwrap();
    let output = export_declarations(&[directory.as_os_str()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains(directory.display().to_string().as_str()));
    assert_eq!(fs::read(directory.join("sentinel")).unwrap(), b"keep");
    for (namespace, source) in fipe_host::sources() {
        assert_eq!(
            fs::read(directory.join(format!("{namespace}.fipe"))).unwrap(),
            source.as_bytes()
        );
    }
}
#[test]
fn host_declarations_refuses_bad_arity_and_invalid_parents_without_success() {
    let root = scratch("host-declarations-errors");
    for arguments in [vec![], vec![root.as_os_str(), root.as_os_str()]] {
        let output = export_declarations(&arguments);
        let n = arguments.len();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(shown(&output).1, format!("error[CLI014] cli.declarations-directory: expected one directory, got {n}\nusage: fipe host-declarations DIR\n"));
    }
    for option in ["--help", "--bad"] {
        let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
            .current_dir(&root)
            .args(["host-declarations", option])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(shown(&output).1, format!("error[CLI015] cli.declarations-option: unexpected option {option}\nusage: fipe host-declarations DIR\n"));
        assert!(output.stdout.is_empty());
        assert!(!root.join(option).exists());
    }
    let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .current_dir(&root)
        .args(["host-declarations", "./-name"])
        .output()
        .unwrap();
    assert_eq!(shown(&output), (String::new(), String::new(), 0));
    assert_exported(&root.join("-name"));
    let file = root.join("file");
    fs::write(&file, b"unchanged").unwrap();
    for path in [file.clone(), file.join("child"), root.join("missing/child")] {
        let output = export_declarations(&[path.as_os_str()]);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("fipe host-declarations:"));
        assert!(error.contains("error[CLI016] cli.declarations-create:"));
        assert!(error.contains(path.display().to_string().as_str()));
    }
    assert_eq!(fs::read(file).unwrap(), b"unchanged");
    assert!(!root.join("missing").exists());
}
#[cfg(unix)]
#[test]
fn host_declarations_preserves_non_utf8_paths_and_refuses_symlink_destination()
{
    use std::os::unix::{ffi::OsStringExt, fs::symlink};
    let root = scratch("host-declarations-os-path");
    let directory =
        root.join(std::ffi::OsString::from_vec(b"standard-\xff".to_vec()));
    let output = export_declarations(&[directory.as_os_str()]);
    assert_eq!(shown(&output), (String::new(), String::new(), 0));
    assert_exported(&directory);
    let link = root.join("link");
    symlink(&directory, &link).unwrap();
    let output = export_declarations(&[link.as_os_str()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_exported(&directory);
}

#[cfg(target_os = "linux")]
#[test]
fn a_declaration_file_write_names_the_incomplete_directory() {
    let root = scratch("host-declarations-long-path");
    // The directory fits Linux's 4096-byte path limit. Appending even
    // the shortest declaration file name puts the path past the end.
    let name = format!("{}decl", "./".repeat(2044));
    let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .current_dir(&root)
        .args(["host-declarations", &name])
        .output()
        .unwrap();
    let (stdout, stderr, status) = shown(&output);
    assert_eq!(status, 2);
    assert!(stdout.is_empty());
    assert!(stderr.contains("error[CLI017] cli.declarations-write: "));
    assert!(stderr
        .ends_with(&format!("incomplete destination {name} left in place\n")));
    assert_eq!(fs::read_dir(root.join("decl")).unwrap().count(), 0);
}
