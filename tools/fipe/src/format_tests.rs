#[test]
fn stale_original_keeps_current_file_and_removes_temporary() {
    let dir = std::env::temp_dir()
        .join(format!("fipe-fmt-stale-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("input.fipe");
    std::fs::write(&path, "current bytes").unwrap();
    let permissions = std::fs::metadata(&path).unwrap().permissions();
    let error =
        super::replace(&path, "stale bytes", "formatted bytes", permissions, 0)
            .unwrap_err();
    assert!(error.contains("changed while formatting"));
    assert_eq!(std::fs::read(&path).unwrap(), b"current bytes");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}
