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

#[test]
fn a_public_type_alias_is_selected_at_both_ends_of_its_member_use() {
    let host = Host::default();
    let entry = std::env::temp_dir().join("entry.fipe");
    let script = "use bridge\nbridge.Known.answer\n";
    let public = "pub use sun.Spark as Known\npub use sky.Dusk as Known\n";
    let analysis = Analysis::new(script, Some(&entry), &host, &|path| {
        let text = match path.file_name()?.to_str()? {
            "bridge.fipe" => public,
            "sun.fipe" => {
                "pub type Spark { Dark, Pale }\nimpl Spark { pub answer = 4 }\n"
            }
            "sky.fipe" => "pub type Sky { Dusk, Cloud }\n",
            _ => return None,
        };
        Some(text.to_owned())
    });
    let start = script.find("Known").unwrap();
    for offset in [start, start + 5] {
        let (name, old) = selected(&analysis, offset).unwrap();
        assert_eq!(old, "Known");
        let Symbol::Alias(alias) = name else {
            panic!("expected the alias declared in bridge");
        };
        assert_eq!(alias.origin, Origin::File("bridge".into()));
        assert_eq!(alias.site.start, public.find("Known").unwrap());
        assert_eq!(alias.site.end, alias.site.start + 5);
    }
    assert!(selected(&analysis, script.find("answer").unwrap()).is_err());
}

#[test]
fn selecting_the_alias_of_a_host_type_before_a_member_needs_the_host() {
    let dir = std::env::temp_dir().join("host-type");
    let input = crate::loader::DeclarationFile {
        module: "sun".into(),
        path: dir.join("api.fipi"),
    };
    let ty = "pub type Spark { Dark, Pale }\nimpl Spark { pub answer = 4 }\n";
    let host = Host::default()
        .with_declaration_files_open(&[input], &|_| Some(ty.into()))
        .unwrap();
    let script = "use bridge\nbridge.Known.answer\n";
    for public in [
        "pub use sun.Spark as Known\n",
        "pub use sun.Spark as Known\npub use sky.Dusk as Known\n",
    ] {
        let entry = dir.join("entry.fipe");
        let analysis = Analysis::new(script, Some(&entry), &host, &|path| {
            let text = match path.file_name()?.to_str()? {
                "bridge.fipe" => public,
                "sky.fipe" => "pub type Sky { Dusk, Cloud }\n",
                _ => return None,
            };
            Some(text.to_owned())
        });
        for offset in [18, 23] {
            assert!(selected(&analysis, offset).is_err());
            let reference = reference_at(&analysis, offset, Some(&host));
            let (symbol, spelling) =
                selected_with_entry(&analysis, offset, reference.as_deref())
                    .unwrap();
            assert_eq!(spelling, "Known");
            let Symbol::Alias(alias) = symbol else {
                panic!("expected the type alias in bridge");
            };
            assert_eq!(alias.origin, Origin::File("bridge".into()));
            assert_eq!(alias.site, Span { start: 21, end: 26 });
        }
    }
}

#[test]
fn field_labels_come_from_the_parsed_fields() {
    let text = "Pair { p: Point { answer }, n: 1 } = Pair { # answer\n    \
                p: Point { answer: answer }, n }\n";
    let module = parse::parse_partial(lex(text));
    let labels: Vec<_> = field_labels(&module)
        .map(|(span, label)| (&text[span.start..span.end], label))
        .collect();
    let (separate, shared) = (FieldLabel::Separate, FieldLabel::Shared);
    // Expressions first, then patterns; the comment names nothing.
    assert_eq!(labels.len(), 6);
    assert_eq!(
        labels.iter().filter(|(_, label)| *label == shared).count(),
        2
    );
    assert!(labels.contains(&("answer", separate)));
    assert!(labels.contains(&("n", shared)));
    assert!(labels.contains(&("n", separate)));
}

#[test]
fn a_set_of_edits_is_checked_against_the_shared_names_of_its_file() {
    let text = "f = answer => Point { answer }\ng = Point { answer: 1 }\n";
    let shorthand = text.rfind("{ answer }").unwrap() + 2;
    let separate = text.rfind("answer: 1").unwrap();
    let span = |start: usize| (start, start + 6);
    let spans = |starts: &[usize]| starts.iter().map(|s| span(*s)).collect();
    assert_eq!(shared_field(text, &spans(&[0, shorthand])), Some(shorthand));
    assert_eq!(shared_field(text, &spans(&[5, separate])), None);
}
