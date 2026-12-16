use super::temporary;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn parent(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("fipe-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    std::path::absolute(dir).unwrap()
}

fn check_file(output: &Path, extension: &str, expected: &str, parent: &Path) {
    let file = temporary(output, extension).unwrap();
    let path = file.as_ref().to_owned();
    let directory = path.parent().unwrap();
    assert_eq!(directory.parent(), Some(parent));
    assert_eq!(path.file_name().unwrap(), expected);
    fs::write(&path, b"bytes").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"bytes");
    drop(file);
    assert!(!path.try_exists().unwrap());
    assert!(!directory.try_exists().unwrap());
}

#[test]
fn dot_stems_always_name_files_in_the_new_directory() {
    let dir = parent("dots");
    fs::create_dir(dir.join("..o")).unwrap();
    fs::write(dir.join("..o/original"), b"keep").unwrap();
    for (output, extension, expected) in [
        ("..answer", "o", "..o"),
        ("..answer", "ll", "..ll"),
        ("...answer", "ll", "...ll"),
        ("..answer", "", "x"),
        ("...answer", "", "x"),
        ("..answer.run", "", "..answer"),
        (".answer", "o", ".answer.o"),
    ] {
        check_file(&dir.join(output), extension, expected, &dir);
        assert_eq!(fs::read(dir.join("..o/original")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn only_a_name_too_long_for_one_file_needs_a_short_stem() {
    let dir = parent("names");
    let long = "a".repeat(255);
    let output = dir.join(&long);
    fs::write(&output, b"keep").unwrap();
    for (extension, limit) in [("o", 253), ("ll", 252)] {
        let stem = &long[..limit];
        check_file(
            &dir.join(stem),
            extension,
            &format!("{stem}.{extension}"),
            &dir,
        );
        check_file(&output, extension, &format!("x.{extension}"), &dir);
    }
    let longest = &long[..253];
    check_file(&output, longest, &format!("x.{longest}"), &dir);
    for extension in ["a/b", "a\0b", &long] {
        let error = temporary(&output, extension).err().unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("extension"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
    assert_eq!(fs::read(output).unwrap(), b"keep");
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn absolute_paths_do_not_need_the_callers_directory() {
    use std::os::unix::fs::PermissionsExt;

    const CHILD: &str = "FIPE_TEST_OUTPUT_PARENT";
    if std::env::var_os(CHILD).is_some() {
        let dir = parent("names-child");
        let start = parent("start");
        let original = std::env::current_dir().unwrap();
        std::env::set_current_dir(&start).unwrap();
        fs::set_permissions(&start, fs::Permissions::from_mode(0o400)).unwrap();
        for (extension, limit) in [("o", 253), ("ll", 252)] {
            let stem = "a".repeat(limit);
            check_file(
                &dir.join(&stem),
                extension,
                &format!("{stem}.{extension}"),
                &dir,
            );
            check_file(
                &dir.join(format!("{stem}a")),
                extension,
                &format!("x.{extension}"),
                &dir,
            );
        }
        fs::set_permissions(&start, fs::Permissions::from_mode(0o700)).unwrap();
        std::env::set_current_dir(original).unwrap();
        fs::remove_dir(start).unwrap();
        fs::remove_dir(dir).unwrap();
        return;
    }
    let dir = parent("output");
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::absolute_paths_do_not_need_the_callers_directory",
        ])
        .env(CHILD, "1")
        .env("TMPDIR", &dir)
        .output()
        .unwrap();
    fs::remove_dir(dir).unwrap();
    assert!(child.status.success(), "{child:?}");
    assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
}

#[cfg(target_os = "linux")]
#[test]
fn long_paths_keep_the_file_name_and_still_require_an_output_parent() {
    let root = parent("paths");
    let temp = std::path::absolute(std::env::temp_dir()).unwrap();
    // At 4069 the output just fits, but adding .o takes it past the limit.
    // At 4070 the directory fits, but its 22-byte file name would not.
    // At 4087 even the directory would be too long.
    for (length, stem) in [
        (4069, "n".repeat(25)),
        (4070, "n".repeat(20)),
        (4087, "answer".into()),
    ] {
        let parent = long_path(&root, length);
        let output = parent.join(&stem);
        let missing = temporary(&output, "o").err().unwrap();
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
        fs::create_dir_all(parent.parent().unwrap()).unwrap();
        fs::write(&parent, b"file").unwrap();
        let expected = fs::metadata(&output).unwrap_err();
        let refused = temporary(&output, "o").err().unwrap();
        assert_eq!(refused.raw_os_error(), expected.raw_os_error());
        fs::remove_file(&parent).unwrap();
        fs::create_dir_all(&parent).unwrap();
        fs::write(&output, b"keep").unwrap();
        check_file(&output, "o", &format!("{stem}.o"), &temp);
        assert_eq!(fs::read(&output).unwrap(), b"keep");
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
fn long_path(root: &Path, length: usize) -> PathBuf {
    let mut path = root.to_owned();
    while path.as_os_str().len() + 240 < length {
        path.push("a".repeat(200));
    }
    path.push("d".repeat(length - path.as_os_str().len() - 1));
    path
}

#[cfg(target_os = "linux")]
#[test]
fn long_paths_keep_the_recorded_name_across_calls() {
    const CHILD: &str = "FIPE_TEST_LONG_PATH";
    if let Some(root) = std::env::var_os(CHILD) {
        // The full path fits exactly until the counter gains a digit.
        let name = "j".repeat(20);
        let extra = format!("/.fipe-{}-0/{name}.ll", std::process::id());
        let dir = long_path(Path::new(&root), 4095 - extra.len());
        fs::create_dir_all(&dir).unwrap();
        let output = dir.join(&name);
        let expected = format!("{name}.ll");
        for _ in 0..12 {
            let ir = temporary(&output, "ll").unwrap();
            let path = ir.as_ref();
            assert_eq!(path.file_name().unwrap(), expected.as_str());
            fs::write(path, b"IR").unwrap();
            drop(ir);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        }
        return;
    }
    let root = parent("two-parents");
    let long = long_path(&root.join("temporary"), 4072);
    fs::create_dir_all(&long).unwrap();
    for temp in [&long, &root.join("missing")] {
        let child =
            std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg("tests::long_paths_keep_the_recorded_name_across_calls")
                .env(CHILD, &root)
                .env("TMPDIR", temp)
                .output()
                .unwrap();
        assert!(child.status.success(), "{child:?}");
        assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
        assert_eq!(fs::read_dir(&long).unwrap().count(), 0);
    }
    fs::remove_dir_all(root).unwrap();
}
