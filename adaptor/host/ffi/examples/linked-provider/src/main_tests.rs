use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn calls(language: Language) -> usize {
    match language {
        // One serial test owns every C invocation in this executable.
        Language::C => unsafe { linked_c_calls() },
        Language::Rust => rust_provider::calls(),
    }
}

#[test]
fn linked_pairing_controls_and_actual_calls() {
    let saved = include_bytes!("../api.fipi");
    for language in [Language::C, Language::Rust] {
        let descriptor = language.descriptor();
        let before = calls(language);
        assert!(paired(&descriptor, "wrong.module", saved).is_err());
        let changed = [saved.as_slice(), b"## stale snapshot\n"].concat();
        assert!(paired(&descriptor, MODULE, &changed).is_err());
        assert!(paired(&descriptor, MODULE, b"\xff").is_err());
        let mut invalid = language.descriptor();
        invalid.version = 1;
        assert!(paired(&invalid, MODULE, saved).is_err());
        invalid = language.descriptor();
        invalid.size -= 1;
        assert!(paired(&invalid, MODULE, saved).is_err());
        assert_eq!(calls(language), before);

        let provider = paired(&descriptor, MODULE, saved).unwrap();
        let source = "use proof.ops\nops.integer 42";
        // An unbound member is refused before any callback.
        let denied = execute(&provider, source, &["text", "fail"]).unwrap_err();
        assert!(denied.contains("refused: MissingMember"), "{denied}");
        assert_eq!(calls(language), before);
        assert!(execute(&provider, source, &["bool"]).is_err());
        assert_eq!(calls(language), before);
        assert_eq!(
            execute(&provider, source, &MEMBERS).unwrap(),
            Value::Int(42)
        );
        assert_eq!(
            execute(&provider, "use proof.ops\nops.text \"한\\0글\"", &MEMBERS)
                .unwrap(),
            Value::text("한\0글")
        );
        assert_eq!(calls(language), before + 2);
        let failed = execute(&provider, "use proof.ops\nops.fail ()", &MEMBERS)
            .unwrap_err();
        assert!(failed.contains("fault in main at 14..25"), "{failed}");
        assert!(failed.contains("provider refused"), "{failed}");
        assert_eq!(calls(language), before + 3);
    }
    let before_files = (calls(Language::C), calls(Language::Rust));
    let dir = env::temp_dir().join(format!(
        "fipe-linked-provider-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("api.fipi");
    assert!(snapshot(&path).is_err());
    fs::write(&path, b"\xff").unwrap();
    assert!(snapshot(&path).is_err());
    fs::write(&path, saved).unwrap();
    assert_eq!(snapshot(&path).unwrap(), saved);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!((calls(Language::C), calls(Language::Rust)), before_files);
}
