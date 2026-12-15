//! Instantiation of inherited predicates and entry arguments.

use super::*;

#[test]
fn inherited_predicate_arguments_keep_callers_nominal_home() {
    const HOST: &str = "pub type Box { pub tag: String }\npub type Base<T>: Vec<T> where self.len > 0\npub type Derived<T>: Base<T> where self.len < 3\npub items: a -> Vec<a>\npub after: Vec<a> -> Integer\n";
    const SOURCE: &str = "use host\ntype Box { n: Integer }\nother = host.Box \"host\"\nxs: host.Derived<Box> = host.items (Box 7)\nhost.after xs\n";
    let mut declarations = Declarations::new();
    declarations
        .module("host", HOST)
        .expect("inherited Host limits");
    let module = parse(lex(SOURCE)).expect("caller nominal");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("actual checked inheritance");
    let tables = unit.tables();
    let host = tables
        .namespaces
        .iter()
        .position(|name| name == "host")
        .unwrap();
    let main = tables
        .namespaces
        .iter()
        .position(|name| name == "main")
        .unwrap();
    let local_box = tables
        .meanings
        .iter()
        .position(|meaning| meaning.namespace == main && meaning.label == "Box")
        .expect("main Box");
    let host_box = tables
        .meanings
        .iter()
        .position(|meaning| meaning.namespace == host && meaning.label == "Box")
        .expect("distinct Host Box retained");
    assert_ne!(local_box, host_box);
    let test = |text: &str| {
        tables
            .tests
            .iter()
            .position(|test| {
                test.namespace == host
                    && HOST.get(test.span.start..test.span.end) == Some(text)
            })
            .expect("actual checked test body")
    };
    let base = test("self.len > 0");
    let derived = test("self.len < 3");
    assert_ne!(base, derived);
    let expected = vec![hir::Type::Meaning {
        index: local_box,
        arguments: vec![],
    }];
    let mut actual = Vec::new();
    let mut combined = false;
    for entry in &unit.plan {
        let mut pending = vec![&entry.predicate];
        let mut relevant = Vec::new();
        while let Some(predicate) = pending.pop() {
            match predicate {
                hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                    pending.extend(parts.iter().rev());
                }
                hir::Predicate::Not(inner) => pending.push(inner),
                hir::Predicate::Test { index, meanings }
                    if *index == base || *index == derived =>
                {
                    assert_eq!(
                        meanings, &expected,
                        "EVERY inherited/own entry must retain caller Box"
                    );
                    assert_ne!(entry.phase, hir::Phase::Compile);
                    relevant.push(*index);
                    actual.push(*index);
                }
                _ => (),
            }
        }
        combined |= relevant == [base, derived];
    }
    assert!(actual.contains(&base) && actual.contains(&derived));
    assert!(
        combined,
        "inherited test precedes own test in combined entry"
    );
    drop(tables);
    let program = check::program(&unit);
    assert!(program.tests[base].is_some() && program.tests[derived].is_some());
}

#[test]
fn inherited_entry_arguments_are_instantiated_per_use_and_alias() {
    const HOST: &str = "pub type Base<T>: Vec<T> where self.len > 0\npub type Derived<T>: Base<T> where self.len < 3\npub items: a -> Vec<a>\n";
    for expressions in [
        "ints: Alias<Integer> = host.items 7\ntexts: Alias<String> = host.items \"x\"\n(ints, texts)",
        "texts: Alias<String> = host.items \"x\"\nints: Alias<Integer> = host.items 7\n(texts, ints)",
    ] {
        let mut declarations = Declarations::new();
        declarations.module("host", HOST).expect("generic limits");
        let source = format!("use host\ntype Alias<T>: host.Derived<T> where self.len < 4\n{expressions}\n");
        let module = parse(lex(&source)).expect("local inherited alias");
        let unit = check::check(&module, &declarations, &[], check::Options::default())
            .expect("both actual instantiations");
        let tables = unit.tables();
        let host = tables.namespaces.iter().position(|n| n == "host").unwrap();
        let main = tables.namespaces.iter().position(|name| name == "main").unwrap();
        assert_eq!(tables.tests.iter().filter(|test| test.namespace == main && source.get(test.span.start..test.span.end) == Some("self.len < 4")).count(), 1, "repeated instantiations must not duplicate the local predicate");
        let mut seen = Vec::new();
        for entry in &unit.plan {
            let mut pending = vec![&entry.predicate];
            while let Some(predicate) = pending.pop() {
                match predicate {
                    hir::Predicate::All(parts) | hir::Predicate::Any(parts) => pending.extend(parts),
                    hir::Predicate::Not(inner) => pending.push(inner),
                    hir::Predicate::Test { index, meanings } if tables.tests[*index].namespace == host => {
                        assert_eq!(meanings.len(), 1);
                        let hir::Type::Meaning { index, arguments } = &meanings[0] else { panic!("concrete caller argument") };
                        assert!(arguments.is_empty());
                        let meaning = &tables.meanings[*index];
                        assert_eq!(tables.namespaces[meaning.namespace], "prelude");
                        assert!(matches!(meaning.label.as_str(), "Integer" | "String"));
                        seen.push(meaning.label.as_str());
                    }
                    _ => (),
                }
            }
        }
        assert!(seen.contains(&"Integer") && seen.contains(&"String"));
    }
}

#[test]
fn inherited_entry_formals_do_not_capture_qualified_nominal_names() {
    const HOST: &str =
        "pub type Base<T>: Vec<T> where self.len > 0\npub items: a -> Vec<a>\n";
    let mut declarations = Declarations::new();
    declarations
        .module("other", "pub type T { pub n: Integer }\n")
        .expect("external T");
    declarations
        .module("host", HOST)
        .expect("inherited predicate");
    let source = "use other\nuse host\ntype Alias<T>: host.Base<other.T> where self.len < 3\nxs: Alias<Integer> = host.items (other.T 7)\nxs\n";
    let module =
        parse(lex(source)).expect("qualified type and same-spelled formal");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("qualified name keeps its own identity");
    let tables = unit.tables();
    let host = tables
        .namespaces
        .iter()
        .position(|name| name == "host")
        .unwrap();
    let other = tables
        .namespaces
        .iter()
        .position(|name| name == "other")
        .unwrap();
    let external_t = tables
        .meanings
        .iter()
        .position(|meaning| meaning.namespace == other && meaning.label == "T")
        .unwrap();
    let base = tables
        .tests
        .iter()
        .position(|test| {
            test.namespace == host
                && HOST.get(test.span.start..test.span.end)
                    == Some("self.len > 0")
        })
        .expect("real inherited Base test");
    let expected = vec![hir::Type::Meaning {
        index: external_t,
        arguments: vec![],
    }];
    let mut found = 0;
    for entry in &unit.plan {
        let mut pending = vec![&entry.predicate];
        while let Some(predicate) = pending.pop() {
            match predicate {
                hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                    pending.extend(parts);
                }
                hir::Predicate::Not(inner) => pending.push(inner),
                hir::Predicate::Test { index, meanings } if *index == base => {
                    assert_eq!(meanings, &expected, "inherited Base uses qualified other.T, never formal Integer");
                    assert_ne!(
                        entry.phase,
                        hir::Phase::Compile,
                        "Host result keeps predicate live"
                    );
                    found += 1;
                }
                _ => (),
            }
        }
    }
    assert!(found > 0, "actual inherited predicate leaves are required");
}

#[test]
fn inherited_entry_instantiates_a_formal_only_base() {
    const HOST: &str =
        "pub type Base<T>: Vec<T> where self.len > 0\npub items: a -> Vec<a>\n";
    let mut declarations = Declarations::new();
    declarations
        .module("host", HOST)
        .expect("generic tested base");
    let source = "use host\ntype Identity<T>: T where True\nxs: Identity<host.Base<Integer>> = host.items 7\nxs\n";
    let module = parse(lex(source)).expect("formal-only alias base");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("actual formal base is instantiated");
    let tables = unit.tables();
    let host = tables
        .namespaces
        .iter()
        .position(|name| name == "host")
        .unwrap();
    let prelude = tables
        .namespaces
        .iter()
        .position(|name| name == "prelude")
        .unwrap();
    let integer = tables
        .meanings
        .iter()
        .position(|meaning| {
            meaning.namespace == prelude && meaning.label == "Integer"
        })
        .unwrap();
    let base = tables
        .tests
        .iter()
        .position(|test| {
            test.namespace == host
                && HOST.get(test.span.start..test.span.end)
                    == Some("self.len > 0")
        })
        .expect("formal actual retains Base predicate");
    let expected = vec![hir::Type::Meaning {
        index: integer,
        arguments: vec![],
    }];
    let mut found = 0;
    for entry in &unit.plan {
        let mut pending = vec![&entry.predicate];
        while let Some(predicate) = pending.pop() {
            match predicate {
                hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                    pending.extend(parts);
                }
                hir::Predicate::Not(inner) => pending.push(inner),
                hir::Predicate::Test { index, meanings } if *index == base => {
                    assert_eq!(meanings, &expected);
                    assert_ne!(entry.phase, hir::Phase::Compile);
                    found += 1;
                }
                _ => (),
            }
        }
    }
    assert!(
        found > 0,
        "formal-only base must contribute actual inherited checks"
    );
}
