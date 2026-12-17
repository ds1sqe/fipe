use super::*;

#[test]
fn the_entire_replacement_must_spell_one_name() {
    for new in ["inc", "step", "_", "_v", "_A", "self", "step2"] {
        assert!(valid("inc", new), "{new}");
        assert!(!valid("Point", new), "{new}");
    }
    for new in ["Point", "Pixel", "Smaller", "Point2", "Fresh"] {
        assert!(valid("Point", new), "{new}");
        assert!(!valid("inc", new), "{new}");
    }
    for new in [
        "",
        "if",
        "pub",
        "step.child",
        "step step",
        "é",
        " step",
        " Step",
        "step ",
        "step\t",
        "\nstep",
        "step\r",
        "step\r\n",
        "step\\\n",
        "step#note",
        "step # note",
        "\u{feff}step",
        "step\0",
        "st\0ep",
        "step\u{2028}",
        "Shape\u{2029}",
        "Shape\n",
        "Shape#",
    ] {
        assert!(!valid("inc", new), "{}", new.escape_default());
        assert!(!valid("Point", new), "{}", new.escape_default());
    }
}

#[test]
fn a_module_has_the_same_reason_at_the_import_and_its_use() {
    use crate::{analysis::Analysis, loader::Host};

    let mut host = Host::default();
    host.declarations
        .module("demo.math", "pub n: Integer")
        .unwrap();
    let text = "use demo.math\nmath.n\n";
    let analysis = Analysis::new(text, None, &host, &|_| None);
    let module = Target::Module(Origin::Host("demo.math".into()));
    let reason = "a module cannot be renamed directly";
    assert_eq!(renamed(&module, true), Err(reason));
    for offset in [4, text.rfind("math").unwrap()] {
        assert_eq!(selected(&analysis, offset).err(), Some(reason));
    }
}

#[test]
fn rename_targets_keep_the_public_reason_and_select_a_specific_entry() {
    let module = Target::Module(Origin::File("lib".into()));
    let member = Target::Members {
        head: Box::new(module),
        members: vec!["item".into()],
    };
    let line = Target::Value {
        origin: Origin::Line(2),
        name: "value".into(),
    };
    for (target, on_head, entry) in [
        (&member, false, &cli::LSP_RENAME_MEMBER),
        (&member, true, &cli::LSP_RENAME_MODULE),
        (&line, true, &cli::LSP_RENAME_LINE),
        (&Target::Word, false, &cli::LSP_RENAME_TARGET),
    ] {
        let (found, reason) = renamed_with_entry(target, on_head).unwrap_err();
        assert_eq!(found, entry);
        assert_eq!(renamed(target, on_head), Err(reason));
    }
}
