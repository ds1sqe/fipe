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

#[test]
fn setting_entries_agree_with_the_shared_formatter() {
    let root = std::env::temp_dir().join(alloc_name());
    fs::create_dir_all(&root).unwrap();
    let config = fs::canonicalize(&root).unwrap().join("fipefmt.yaml");
    let input = root.join("input.fipe");
    for (key, value) in [
        ("width", "0"),
        ("width", "4097"),
        ("docs", "inline"),
        ("signature", "entries"),
        ("pipes", "beside"),
        ("fields", "wide"),
        ("body", "wide"),
        ("unknown", "aligned"),
    ] {
        fs::write(&config, format!("{key}: {value}")).unwrap();
        let (entry, path, detail) = options_with_entry(&input).unwrap_err();
        let (shared, reason) =
            Options::default().set_with_entry(key, value).unwrap_err();
        assert_eq!(entry, shared);
        assert_eq!(path.as_ref(), Some(&config));
        assert_eq!(detail, format!("{key}: {reason}"));
        assert_eq!(
            options(&input),
            Err(format!("{}: {detail}", config.display()))
        );
    }
    fs::write(&config, [255]).unwrap();
    assert_eq!(
        options_with_entry(&input).unwrap_err().0,
        &cli::FORMAT_READ_CONFIG
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn yaml_reader_keeps_its_own_detail_and_first_setting_error() {
    for (text, entry) in [
        ("width: [", &cli::FORMAT_YAML),
        ("width: 2\nwidth: 3", &cli::FORMAT_YAML),
        ("[]", &cli::FORMAT_MAPPING),
        ("---\n{}\n---\n{}", &cli::FORMAT_MAPPING),
        ("7: x", &cli::FORMAT_KEY),
        ("body: 3", &cli::FORMAT_STYLE_TYPE),
        ("width: '72'", &cli::FORMAT_WIDTH),
        ("width: 0\nbody: bad", &cli::FORMAT_WIDTH),
        ("body: bad\nwidth: 0", &cli::FORMAT_BODY),
    ] {
        let (actual, detail) =
            configure(text, &mut Options::default()).unwrap_err();
        assert_eq!(actual, entry);
        if let Err(error) = YamlLoader::load_from_str(text) {
            assert_eq!(detail, error.to_string());
            assert!(detail.contains("line 2"), "{detail}");
        }
    }
}
