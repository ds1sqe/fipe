//! Resolution and checking in the declaring owner.

use super::*;

#[test]
fn nested_file_references_share_checking() {
    use fipe::{
        ast::Entry, infer::infer, lex::lex, parse::parse, resolve::resolve,
    };
    let declarations = Declarations::new();
    let mut files =
        vec![("m0".to_string(), parse(lex("pub id = x => x")).unwrap())];
    for depth in 1..=18 {
        let previous = depth - 1;
        let source = format!(
            "use m{previous}\npub id = x => m{previous}.id (m{previous}.id x)"
        );
        files.push((format!("m{depth}"), parse(lex(&source)).unwrap()));
    }
    let module = parse(lex("use m18\nm18.id 3")).unwrap();
    let resolved = resolve(&module, &declarations, &files).unwrap();
    let typed = infer(&module, &resolved, &declarations, &files).unwrap();
    let Some(Entry::Line(id)) = module.entries.last() else {
        panic!()
    };
    assert_eq!(typed.expr(*id).unwrap().to_string(), "Integer");
}

#[test]
fn host_written_values_are_typed_once_in_their_home_module() {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "config",
            "pub base = True\npub f: (n: Integer = base) -> Integer",
        )
        .unwrap();
    let (_, _, errors) = check("use config\nconfig.f", &declarations);
    assert!(
        errors.iter().any(
            |e| matches!(&e.reason, Reason::Default { name, .. } if name == "n")
        ),
        "{errors:?}"
    );
    let source = "use config\nconfig.base";
    let (module, typed, errors) = check(source, &declarations);
    assert!(errors.is_empty(), "{errors:?}");
    let Some(fipe::ast::Entry::Line(id)) = module.entries.last() else {
        panic!()
    };
    assert_eq!(typed.expr(*id).unwrap().to_string(), "Bool");
    declarations.module("config", "pub bad = 1 + True").unwrap();
    let (_, _, errors) =
        check("use config\nconfig.bad\nconfig.bad", &declarations);
    assert_eq!(errors.iter().filter(|e| matches!(&e.reason, Reason::DeclarationValue { name, .. } if name == "bad")).count(), 1, "{errors:?}");
    declarations
        .module(
            "config",
            "pub base = 32\npub f: (n: Integer = base) -> Integer",
        )
        .unwrap();
    assert_eq!(check("use config\nconfig.f", &declarations).2, []);
}

#[test]
fn supplied_values_keep_their_definition_references() {
    let mut declarations = Declarations::new();
    declarations.commands("answer = 42").unwrap();
    let (_, typed, errors) = super::check("answer\nanswer", &declarations);
    assert_eq!(errors, []);
    let first = &typed.selected[&(0, 6)];
    assert!(matches!(
        first,
        fipe::typed::Selected::Value {
            origin: fipe::resolve::Origin::Commands,
            ..
        }
    ));
    assert_eq!(first, &typed.selected[&(7, 13)]);
    assert_eq!(typed.declared.len(), 1);
}

#[test]
fn owner_parameters_follow_body_use_without_forcing_phantom_hidden() {
    let mut declarations = Declarations::new();
    declarations.module("csv", "pub get: () -> a").unwrap();
    for (source,witnesses) in [
        ("use csv\ntype W<T> { value: T }\nimpl W<a> { probe: () -> Integer = _ => { x: a = csv.get ()\n1 }, call: Self -> Integer = self => Self.probe () }\nx: W<Integer> = W 1\nx.call",1),
        ("type Phantom<T> { value: Integer }\nimpl Phantom<a> { probe: () -> Integer = _ => 1, call: Self -> Integer = self => Self.probe () }\nx: Phantom<String> = Phantom 1\nx.call",0),
    ] {
        let (_,typed,errors)=super::check(source,&declarations);
        assert_eq!(errors,[],"{source}");
        for name in ["probe","call"] {
            let start=source.find(name).unwrap();let site=(start,start+name.len());
            assert_eq!(typed.schemes[&site].variables.len(),1,"owner quantified once: {name}");
            assert_eq!(typed.body_parameters[&site].len(),1);
            assert_eq!(typed.hidden[&site].len(),witnesses,"actual use: {name}");
        }
    }
}

#[test]
fn owner_deferred_member_keeps_the_later_owner_and_literal_context() {
    let mut declarations = Declarations::new();
    declarations.module("csv", "pub get: () -> a").unwrap();
    let source="use csv\ntype W<T> { value: T }\nearly: W<Integer> -> Integer = self => self.call\nlate=1\nimpl W<a> { probe: () -> Integer = _ => { x: a = csv.get ()\nlate }, call: Self -> Integer = self => Self.probe () }\nx: W<Integer> = W 1\nearly x";
    let (_, typed, errors) = super::check(source, &declarations);
    assert_eq!(errors, []);
    let probe = source.find("probe").unwrap();
    assert_eq!(typed.hidden[&(probe, probe + 5)].len(), 1);
}

#[test]
fn owner_invalid_declared_body_reports_diagnostics_without_completion_panic() {
    let mut declarations = Declarations::new();
    declarations.module("config","pub type W<T> { pub value: T }\nimpl W<a> { bad: () -> Integer = _ => (1, 2), call: Self -> Integer = self => Self.bad () }\npub bad = (W 1).call").unwrap();
    let (_, _, errors) = super::check("use config\nconfig.bad", &declarations);
    assert!(errors.iter().any(|e|matches!(&e.reason,fipe::infer::Reason::DeclarationValue{name,..}if name=="bad")),"{errors:?}");
}
