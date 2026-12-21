use super::*;
use crate::{lex::lex, parse::parse, resolve::Origin, types::TypeName};

fn files(texts: &[(&str, &str)]) -> Vec<(String, ast::Module)> {
    texts
        .iter()
        .map(|(name, text)| (String::from(*name), parse(lex(text)).unwrap()))
        .collect()
}

fn type_name(origin: Origin, name: &str) -> TypeName {
    TypeName {
        origin,
        name: String::from(name),
    }
}

/// The span of `word` in `text`, which names it where it is declared.
fn at(text: &str, word: &str) -> Span {
    let start = text.find(word).unwrap();
    Span {
        start,
        end: start + word.len(),
    }
}

#[test]
fn a_host_member_names_the_nominal_types_of_its_scheme() {
    let mut declarations = Declarations::new();
    let text = "pub f: String -> Result<Integer, String>\n";
    declarations.module("h", text).unwrap();
    let mut reach =
        Reach::new(&declarations, SourceContext::raw(&[]), Limits::default())
            .unwrap();
    let host = Origin::Host("h".into());
    let reached = reach
        .reached(Subject::Member {
            origin: &host,
            site: at(text, "f"),
        })
        .unwrap();
    let named = |origin: Origin, name: &str| {
        reached.types.contains(&type_name(origin, name))
    };
    assert!(named(Origin::Prelude, "Result"));
    assert!(named(Origin::Prelude, "String"));
    assert!(named(Origin::Prelude, "Integer"));
    assert!(!reached.types.contains(&type_name(host.clone(), "f")));
    // What a schema's own code calls comes from the prelude, not the host.
    assert!(reached
        .sites
        .iter()
        .all(|(origin, _)| *origin == Origin::Prelude));
}

#[test]
fn a_file_type_reaches_the_helper_its_default_calls() {
    let text = "helper = 7\npub type R { pub n: Integer = helper }\n";
    let files = files(&[("lib", text)]);
    let declarations = Declarations::new();
    let mut reach = Reach::new(
        &declarations,
        SourceContext::raw(&files),
        Limits::default(),
    )
    .unwrap();
    let origin = Origin::File("lib".into());
    let reached = reach
        .reached(Subject::Type(&type_name(origin.clone(), "R")))
        .unwrap();
    assert!(reached
        .sites
        .contains(&(origin.clone(), at(text, "helper"))));
    assert!(!reached.sites.contains(&(origin, at(text, "R"))));
}

#[test]
fn a_file_value_reaches_the_types_it_names_and_not_itself() {
    let text = "pub type T { pub n: Integer }\n\
                pub make: Integer -> T = n => T { n: n }\n";
    let files = files(&[("lib", text)]);
    let declarations = Declarations::new();
    let mut reach = Reach::new(
        &declarations,
        SourceContext::raw(&files),
        Limits::default(),
    )
    .unwrap();
    let origin = Origin::File("lib".into());
    let reached = reach
        .reached(Subject::Member {
            origin: &origin,
            site: at(text, "make"),
        })
        .unwrap();
    assert!(reached.types.contains(&type_name(origin.clone(), "T")));
    assert!(!reached.sites.contains(&(origin.clone(), at(text, "make"))));
    let own = reach
        .reached(Subject::Type(&type_name(origin.clone(), "T")))
        .unwrap();
    // The fields of `T` name `Integer` and nothing of the file.
    assert_eq!(own.types, [type_name(Origin::Prelude, "Integer")]);
}

#[test]
fn one_query_meter_bounds_every_question() {
    let mut declarations = Declarations::new();
    let text = "pub f: String -> String\n";
    declarations.module("h", text).unwrap();
    let limits = Limits {
        work: 100_000_000,
        ..Limits::default()
    };
    let mut reach =
        Reach::new(&declarations, SourceContext::raw(&[]), limits).unwrap();
    let host = Origin::Host("h".into());
    let subject = Subject::Member {
        origin: &host,
        site: at(text, "f"),
    };
    assert_eq!(
        reach.reached(subject).unwrap(),
        reach.reached(subject).unwrap()
    );
    let tiny = Limits {
        modules: 0,
        ..Limits::default()
    };
    assert!(Reach::new(&declarations, SourceContext::raw(&[]), tiny).is_err());
}
