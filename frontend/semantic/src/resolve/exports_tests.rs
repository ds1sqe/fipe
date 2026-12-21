use super::*;
use crate::{lex::lex, parse::parse};

fn files(texts: &[(&str, &str)]) -> Vec<(String, Module)> {
    texts
        .iter()
        .map(|(name, text)| (String::from(*name), parse(lex(text)).unwrap()))
        .collect()
}

fn file(name: &str) -> Origin {
    Origin::File(String::from(name))
}

#[test]
fn a_public_use_reaches_the_original_member() {
    let files = files(&[
        ("lib", "pub twice: Integer -> Integer = x => x + x\npub type T { pub n: Integer }\n"),
        ("facade", "pub use lib.twice\npub use lib.T\n"),
        ("chain", "pub use facade.twice\n"),
    ]);
    let declarations = Declarations::new();
    let context = sources::SourceContext::raw(&files);
    let value = |origin: &Origin, name| {
        exported(&declarations, context, origin, name, false)
    };
    let original = Target::Value {
        origin: file("lib"),
        name: "twice".into(),
    };
    assert_eq!(value(&file("lib"), "twice"), Some(original.clone()));
    assert_eq!(value(&file("facade"), "twice"), Some(original.clone()));
    assert_eq!(value(&file("chain"), "twice"), Some(original));
    assert_eq!(
        exported(&declarations, context, &file("facade"), "T", true),
        Some(Target::Type {
            origin: file("lib"),
            name: "T".into()
        })
    );
    assert_eq!(value(&file("facade"), "missing"), None);
}

#[test]
fn a_private_name_and_a_module_name_of_the_prelude_are_not_exported() {
    let files = files(&[("lib", "hidden = 1\npub shown = 2\n")]);
    let declarations = Declarations::new();
    let context = sources::SourceContext::raw(&files);
    let value = |origin: &Origin, name| {
        exported(&declarations, context, origin, name, false)
    };
    assert_eq!(value(&file("lib"), "hidden"), None);
    assert!(value(&file("lib"), "shown").is_some());
    assert_eq!(value(&Origin::Prelude, "len"), None);
    assert_eq!(value(&file("nowhere"), "shown"), None);
}

#[test]
fn host_and_commands_names_follow_their_own_public_flags() {
    let mut declarations = Declarations::new();
    declarations
        .module("h", "pub f: () -> ()\ng: () -> ()\n")
        .unwrap();
    declarations.module("alias", "pub use h.f\n").unwrap();
    declarations
        .commands("pub run: () -> ()\nquiet: () -> ()\n")
        .unwrap();
    let context = sources::SourceContext::raw(&[]);
    let value = |origin: &Origin, name| {
        exported(&declarations, context, origin, name, false)
    };
    let host = Origin::Host("h".into());
    let original = Target::Value {
        origin: host.clone(),
        name: "f".into(),
    };
    assert_eq!(value(&host, "f"), Some(original.clone()));
    assert_eq!(value(&host, "g"), None);
    assert_eq!(value(&Origin::Host("alias".into()), "f"), Some(original));
    assert!(value(&Origin::Commands, "run").is_some());
    assert_eq!(value(&Origin::Commands, "quiet"), None);
}

#[test]
fn a_public_impl_member_is_found_by_its_type() {
    let text = "pub type R { pub n: Integer }\n\
                impl R {\n    pub made: R -> Integer = r => r.n\n}\n\
                impl R {\n    kept: R -> Integer = r => r.n\n}\n";
    let module = parse(lex(text)).unwrap();
    assert!(public_impl_member(&module, "R", "made"));
    assert!(!public_impl_member(&module, "R", "kept"));
    assert!(!public_impl_member(&module, "R", "absent"));
    assert!(!public_impl_member(&module, "Other", "made"));
}
