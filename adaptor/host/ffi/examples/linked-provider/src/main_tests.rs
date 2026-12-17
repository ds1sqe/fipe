use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn calls(language: Language) -> usize {
    match language {
        // One serial test makes all calls to C in this executable.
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
        let module = paired(&descriptor, "wrong.module", saved).err().unwrap();
        assert_eq!(module, "error[NAT068] native.snapshot-module: selected module `wrong.module` but the provider declares `proof.ops`");
        let changed = [saved.as_slice(), b"## stale snapshot\n"].concat();
        assert!(paired(&descriptor, MODULE, &changed)
            .err()
            .unwrap()
            .starts_with("error[NAT069] native.snapshot-content:"));
        assert!(paired(&descriptor, MODULE, b"\xff")
            .err()
            .unwrap()
            .starts_with("error[NAT067] native.snapshot-utf8:"));
        let mut invalid = language.descriptor();
        invalid.version = 1;
        assert!(paired(&invalid, MODULE, saved)
            .err()
            .unwrap()
            .starts_with("error[NAT038] native.abi-version:"));
        invalid = language.descriptor();
        invalid.size -= 1;
        assert!(paired(&invalid, MODULE, saved)
            .err()
            .unwrap()
            .starts_with("error[NAT039] native.descriptor-size:"));
        assert_eq!(calls(language), before);

        let provider = paired(&descriptor, MODULE, saved).unwrap();
        let source = "use proof.ops\nops.integer 42";
        // An unbound member is refused before any callback.
        let denied = execute(&provider, source, &["text", "fail"]).unwrap_err();
        assert!(denied.starts_with("refused: error[ADM014] admission.missing-member: the host does not implement required member "), "{denied}");
        assert_eq!(calls(language), before);
        assert_eq!(execute(&provider, source, &["bool"]).unwrap_err(),
            "error[NAT044] native.provider-member: `bool` does not select exactly one external member of `proof.ops`");
        let errors = execute(
            &provider,
            "x: Integer = True\ny: Integer = False\nx",
            &MEMBERS,
        )
        .unwrap_err();
        assert_eq!(errors,
            "check: main:1:14: error[TYP004] type.mismatch: expected Integer, found Bool\n\
             check: main:2:14: error[TYP004] type.mismatch: expected Integer, found Bool");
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
        assert_eq!(failed, "fault in main at 14..25: error[RUN008] run.host: host: provider refused");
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
    assert!(snapshot(&path)
        .unwrap_err()
        .starts_with("error[NAT066] native.snapshot-read:"));
    fs::write(&path, b"\xff").unwrap();
    assert!(snapshot(&path)
        .unwrap_err()
        .contains("error[NAT067] native.snapshot-utf8:"));
    fs::write(&path, saved).unwrap();
    assert_eq!(snapshot(&path).unwrap(), saved);
    let copy = dir.join("café name\t\n\u{2028}");
    fs::write(&copy, saved).unwrap();
    assert_eq!(snapshot(&copy).unwrap(), saved);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!((calls(Language::C), calls(Language::Rust)), before_files);
}
