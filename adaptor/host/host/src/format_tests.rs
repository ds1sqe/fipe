use super::*;
use fipe_ast::documentation;

#[test]
fn schema_uses_shared_styles_and_rejects_invalid_documents() {
    let mut options = Options::default();
    configure(
        "width: 72\ndocs: entries\nsignature: aligned\n",
        &mut options,
    )
    .unwrap();
    assert_eq!(options.width, 72);
    assert_eq!(options.docs, Some(documentation::ParameterStyle::Entries));
    for text in [
        "width: 0",
        "width: -1",
        "width: '80'",
        "width: 1.5",
        "width: 2\nwidth: 3",
        "unknown: x",
        "body: unknown",
        "[width, 80]",
        "---\n{}\n---\n{}",
        "docs: [entries]",
        "width: [",
    ] {
        assert!(configure(text, &mut Options::default()).is_err(), "{text}");
    }
}

#[test]
fn nearest_configuration_replaces_ancestors_and_is_read_fresh() {
    let root = std::env::temp_dir().join(alloc_name());
    let child = root.join("child");
    fs::create_dir_all(&child).unwrap();
    fs::write(root.join("fipefmt.yaml"), "width: 72\nbody: compact\n").unwrap();
    assert_eq!(options(&child.join("input.fipe")).unwrap().width, 72);
    fs::write(child.join("fipefmt.yaml"), "fields: preserve\n").unwrap();
    let selected = options(&child.join("input.fipe")).unwrap();
    assert_eq!(selected.width, Options::default().width);
    assert_eq!(selected.body, Options::default().body);
    fs::write(child.join("fipefmt.yaml"), "width: 0\n").unwrap();
    assert!(options(&child.join("input.fipe")).is_err());
    fs::remove_dir_all(root).unwrap();
}

fn alloc_name() -> String {
    format!(
        "fipe-format-config-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    )
}
