use super::*;

#[test]
fn a_parsed_namespace_keeps_its_text_byte_for_byte() {
    for text in [
        "pub f: Integer -> Integer",
        "# caf\u{e9} \u{2014} \u{3042}\r\npub f: Integer -> Integer\r\n",
        "pub f: Integer -> Integer\r\n\r\n# no final newline",
        "\n\n  pub g: Integer -> Integer  \n",
    ] {
        let namespace = Namespace::parse("x", text).unwrap();
        assert_eq!(namespace.text(), text);
    }
}

#[test]
fn commands_and_modules_keep_the_text_they_were_given() {
    let commands = "# caf\u{e9}\r\npub run: Integer -> Integer";
    let module = "pub area: Integer -> Integer\r\n";
    let mut declarations = Declarations::new();
    declarations.commands(commands).unwrap();
    declarations.module("geo.shape", module).unwrap();
    assert_eq!(declarations.prelude.text(), PRELUDE);
    assert_eq!(declarations.commands.as_ref().unwrap().text(), commands);
    assert_eq!(declarations.get_module("geo.shape").unwrap().text(), module);
    // A replacement keeps its own text, not the earlier one.
    declarations
        .module("geo.shape", "pub side: Integer -> Integer")
        .unwrap();
    assert_eq!(
        declarations.get_module("geo.shape").unwrap().text(),
        "pub side: Integer -> Integer"
    );
}

#[test]
fn a_parent_namespace_holds_no_text() {
    let mut declarations = Declarations::new();
    declarations
        .module("a.b.c", "pub f: Integer -> Integer\n")
        .unwrap();
    assert_eq!(declarations.get_module("a").unwrap().text(), "");
    assert_eq!(declarations.get_module("a.b").unwrap().text(), "");
    assert_eq!(
        declarations.get_module("a.b.c").unwrap().text(),
        "pub f: Integer -> Integer\n"
    );
}

#[test]
fn declarations_that_differ_only_in_a_comment_are_not_equal() {
    let build = |text| {
        let mut declarations = Declarations::new();
        declarations.module("io", text).unwrap();
        declarations
    };
    let plain = build("# aaa\npub f: Integer -> Integer");
    let other = build("# bbb\npub f: Integer -> Integer");
    assert_ne!(plain, other);
    assert_ne!(alloc::format!("{plain:?}"), alloc::format!("{other:?}"));
    assert_eq!(plain, build("# aaa\npub f: Integer -> Integer"));
}
