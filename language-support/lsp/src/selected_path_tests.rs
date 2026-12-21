use super::*;

#[test]
fn selected_paths_keep_original_and_canonical_identity_without_io() {
    let selected = SelectedDeclarationFile {
        input: DeclarationFile {
            module: "probe".into(),
            path: PathBuf::from(r"D:\missing\link.fipi"),
        },
        canonical: PathBuf::from(r"\\?\D:\missing\target.fipi"),
    };
    for text in [
        "file:///D:/missing/link.fipi",
        "file:///D:/missing/target.fipi",
    ] {
        let path = uri::path(&text.parse().unwrap()).unwrap();
        assert!(selected.matches(&path));
    }
    assert!(uri::same_path(
        Path::new(r"\\?\D:\missing\link.fipi"),
        &selected.input.path
    ));
    assert!(!uri::same_path(&selected.input.path, &selected.canonical));
    assert!(!selected.matches(Path::new(r"D:\missing\unselected.fipi")));
}
