#[test]
fn stale_original_keeps_current_file_and_removes_temporary() {
    let dir = std::env::temp_dir()
        .join(format!("fipe-fmt-stale-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("input.fipe");
    std::fs::write(&path, "current bytes").unwrap();
    let permissions = std::fs::metadata(&path).unwrap().permissions();
    let (entry, error) =
        super::replace(&path, "stale bytes", "formatted bytes", permissions, 0)
            .unwrap_err();
    assert_eq!(entry.code, "cli.format-changed");
    assert!(error.contains("changed while formatting"));
    assert_eq!(std::fs::read(&path).unwrap(), b"current bytes");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn existing_temporary_names_are_preserved_through_the_last_attempt() {
    use std::fs;

    let id = std::process::id();
    let dir = std::env::temp_dir().join(format!("fipe-fmt-existing-{id}"));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("input.fipe");
    fs::write(&path, "before").unwrap();
    let name = |i| dir.join(format!(".fipe-fmt-{id}-8-{i}.tmp"));
    for i in 0..32 {
        fs::write(name(i), "keep").unwrap();
    }
    let replace = || {
        super::replace(
            &path,
            "before",
            "after",
            fs::metadata(&path).unwrap().permissions(),
            8,
        )
    };
    assert_eq!(replace().unwrap_err().0.code, "cli.format-temp-names");
    assert_eq!(fs::read(&path).unwrap(), b"before");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 33);
    fs::remove_file(name(31)).unwrap();
    replace().unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"after");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 32);
    for i in 0..31 {
        assert_eq!(fs::read(name(i)).unwrap(), b"keep");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_missing_original_at_replacement_leaves_no_temporary() {
    use std::fs;

    let dir = std::env::temp_dir()
        .join(format!("fipe-fmt-reread-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("input.fipe");
    fs::write(&path, "before").unwrap();
    let mode = fs::metadata(&path).unwrap().permissions();
    fs::remove_file(&path).unwrap();
    let (entry, _) =
        super::replace(&path, "before", "after", mode, 0).unwrap_err();
    assert_eq!(entry.code, "cli.format-reread");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    fs::remove_dir(dir).unwrap();
}
