mod common;

use common::host::header as host;
use fipe::{
    admit::{Bound, CheckedDeclarations, Error, Limits},
    decl::Declarations,
    lex::lex,
    parse::parse,
    types::{Type, Var},
};
fn minimum_work(declarations: &Declarations) -> u64 {
    let mut low = 0;
    let mut high = Limits::default().work;
    while low < high {
        let middle = low + (high - low) / 2;
        match CheckedDeclarations::check(
            declarations,
            &[],
            Limits {
                work: middle,
                ..Limits::default()
            },
        ) {
            Ok(_) => high = middle,
            Err(Error::LimitExceeded { bound: Bound::Work }) => {
                low = middle + 1;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    low
}
fn checked_declarations(text: &str) -> CheckedDeclarations {
    CheckedDeclarations::check(&host(text), &[], Limits::default())
        .unwrap_or_else(|error| panic!("{text}: {error:?}"))
}
fn index(checked_declarations: &CheckedDeclarations, name: &str) -> usize {
    checked_declarations
        .members()
        .iter()
        .position(|s| s.member.name == name)
        .unwrap()
}
fn matches(a: &str, b: &str, name: &str) {
    let a = checked_declarations(a);
    let b = checked_declarations(b);
    b.compatible(&a, &[index(&a, name)], Limits::default())
        .unwrap();
}
fn refuses(a: &str, b: &str, name: &str) {
    let a = checked_declarations(a);
    let b = checked_declarations(b);
    assert!(matches!(
        b.compatible(&a, &[index(&a, name)], Limits::default()),
        Err(Error::IncompatibleInterface { .. } | Error::MissingMember { .. })
    ));
}
#[test]
fn generic_catalog_is_original_and_subset_ignores_extra() {
    let a = checked_declarations("pub echo: a -> a");
    let b =
        checked_declarations("## shifted\npub extra: Bool\npub echo: b -> b");
    let echo = &a.members()[index(&a, "echo")];
    assert_eq!(echo.scheme.variables, [Var(0)]);
    assert_eq!(
        echo.scheme.ty,
        Type::function(Type::Var(Var(0)), Type::Var(Var(0)))
    );
    b.compatible(&a, &[index(&a, "echo")], Limits::default())
        .unwrap();
    refuses("pub echo: a -> a", "pub echo: a -> String", "echo");
    refuses("pub echo: a -> a", "pub echo: Show a => a -> a", "echo");
}
#[test]
fn labels_defaults_receiver_and_lazy_invalid_defaults() {
    matches(
        "pub f: (value: Integer = 10) -> Integer",
        "## shifted\npub other: String\npub f: (value: Integer = 10) -> Integer",
        "f",
    );
    refuses(
        "pub f: (value: Integer = 10) -> Integer",
        "pub f: (value: Integer = 11) -> Integer",
        "f",
    );
    refuses(
        "pub f: (value: Integer) -> Integer",
        "pub f: (other: Integer) -> Integer",
        "f",
    );
    matches(
        "pub f: (value: Integer = (nonexistent ())) -> Integer",
        "pub f: (value: Integer = (nonexistent ())) -> Integer",
        "f",
    );
}
#[test]
fn named_limits_layout_resource_and_parameters() {
    matches(
        "pub type Small: Integer where self < 10\npub take: Small -> Integer",
        "## shifted\npub type Small: Integer where self < 10\npub take: Small -> Integer",
        "take",
    );
    refuses(
        "pub type Small: Integer where self < 10\npub take: Small -> Integer",
        "pub type Small: Integer where self < 11\npub take: Small -> Integer",
        "take",
    );
    refuses(
        "pub type R {pub x: Integer}\npub take: R -> Integer",
        "pub type R {pub x: String}\npub take: R -> Integer",
        "take",
    );
    refuses(
        "pub type R\npub take: R -> Integer",
        "pub type resource R\npub take: R -> Integer",
        "take",
    );
}
#[test]
fn helper_bodies_are_rooted_and_local_binders_are_canonical() {
    matches("helper = x => (local = x + 1\n local)\nother = x => x + 2\npub f: (value: Integer = (helper 3)) -> Integer","## shift\nhelper = x => (renamed = x + 1\n renamed)\nother = x => x + 900\npub f: (value: Integer = (helper 3)) -> Integer","f");
    refuses(
        "helper = x => x + 1\npub f: (value: Integer = (helper 3)) -> Integer",
        "helper = x => x + 2\npub f: (value: Integer = (helper 3)) -> Integer",
        "f",
    );
    matches(
        "pub f: Integer -> Integer = x => x + 1",
        "pub f: Integer -> Integer = x => x + 2",
        "f",
    );
}
#[test]
fn checked_catalog_owns_snapshots_and_refuses_indices_and_bounds() {
    let mut d = host("pub f: Integer -> Integer");
    let a = CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
    d.modules.clear();
    let b = checked_declarations("pub f: Integer -> Integer");
    b.compatible(&a, &[index(&a, "f")], Limits::default())
        .unwrap();
    assert_eq!(
        b.compatible(&a, &[usize::MAX], Limits::default()),
        Err(Error::InvalidMember {
            required: usize::MAX
        })
    );
    for (limits, bound) in [
        (
            Limits {
                modules: 0,
                ..Limits::default()
            },
            Bound::Modules,
        ),
        (
            Limits {
                members: 0,
                ..Limits::default()
            },
            Bound::Members,
        ),
        (
            Limits {
                nodes: 0,
                ..Limits::default()
            },
            Bound::Nodes,
        ),
        (
            Limits {
                work: 0,
                ..Limits::default()
            },
            Bound::Work,
        ),
    ] {
        assert!(
            matches!(CheckedDeclarations::check(&host("pub f: Integer -> Integer"),&[],limits),Err(Error::LimitExceeded{bound:actual}) if actual==bound)
        );
    }
    let files = vec![("helper".into(), parse(lex("pub value = 3")).unwrap())];
    assert!(CheckedDeclarations::check(
        &host("pub f: Integer -> Integer"),
        &files,
        Limits::default()
    )
    .is_ok());
}
#[test]
fn supplied_owners_defaults_and_annotation_limits_are_original() {
    let a="pub type Probe where self.inspect: Integer\npub type resource Rd<T>\nimpl Rd<a>: Probe {inspect: (self: Self) -> Integer}";
    let b="pub type Probe where self.inspect: Integer\npub type resource Rd<U>\nimpl Rd<b>: Probe {inspect: (self: Self) -> Integer}";
    matches(a, b, "inspect");
    let i = checked_declarations(a);
    let c = &i.members()[index(&i, "inspect")];
    assert!(
        matches!(&c.member.owner,Some(Type::Named{arguments,..}) if arguments==&[Type::Var(Var(0))])
    );
    refuses(a,"pub type Probe where self.inspect: String\npub type resource Rd<T>\nimpl Rd<a>: Probe {inspect: (self: Self) -> String}","inspect");
    refuses(
        "pub type Mark where self.mark: Integer\npub f: Mark a => a -> a",
        "pub type Mark where self.mark: String\npub f: Mark a => a -> a",
        "f",
    );
    matches(
        "pub type R<T = Integer> {pub value: T}\npub f: R<a> -> a",
        "pub type R<U = Integer> {pub value: U}\npub f: R<b> -> b",
        "f",
    );
    refuses(
        "pub type R<T = Integer> {pub value: T}\npub f: R<a> -> a",
        "pub type R<T = String> {pub value: T}\npub f: R<a> -> a",
        "f",
    );
}
#[test]
fn method_code_defaults_follow_actual_selected_helpers() {
    let a="pub type R {pub n: Integer}\nimpl R {pub pick: (self: Self) -> Integer = self => self.n + 1}\npub f: (seed: R) -> (copy: Integer = seed.pick) -> Integer";
    let b="pub type R {pub n: Integer}\nimpl R {pub pick: (self: Self) -> Integer = self => self.n + 2}\npub f: (seed: R) -> (copy: Integer = seed.pick) -> Integer";
    refuses(a, b, "f");
    matches(
        a,
        &format!("{a}\npub unrelated: R -> Integer = seed => f seed"),
        "f",
    );
}
#[test]
fn recursive_code_and_aliases_use_original_identity() {
    let a="helper: Integer -> Integer = n => if n == 0 { 0 } else { helper (n - 1) }\npub f: (value: Integer = (helper 2)) -> Integer";
    matches(a, a, "f");
    let mut a = Declarations::new();
    a.module("source", "pub helper: Integer -> Integer = n => n + 1")
        .unwrap();
    a.module(
        "host",
        "use source.helper as first\npub f: (value: Integer = (first 3)) -> Integer",
    )
    .unwrap();
    let mut b = Declarations::new();
    b.module(
        "source",
        "## shifted\npub helper: Integer -> Integer = n => n + 1",
    )
    .unwrap();
    b.module(
        "host",
        "use source.helper as second\npub f: (value: Integer = (second 3)) -> Integer",
    )
    .unwrap();
    let a = CheckedDeclarations::check(&a, &[], Limits::default()).unwrap();
    let b = CheckedDeclarations::check(&b, &[], Limits::default()).unwrap();
    b.compatible(&a, &[index(&a, "f")], Limits::default())
        .unwrap();
}
#[test]
fn provided_files_participate_in_default_helper_contracts() {
    let declarations = host(
        "use helper\npub f: (value: Integer = (helper.value 3)) -> Integer",
    );
    let a = vec![(
        "helper".into(),
        parse(lex("pub value: Integer -> Integer = n => n + 1")).unwrap(),
    )];
    let b = vec![(
        "helper".into(),
        parse(lex(
            "## shifted\npub unrelated = 90\npub value: Integer -> Integer = n => n + 1",
        ))
        .unwrap(),
    )];
    let changed = vec![(
        "helper".into(),
        parse(lex("pub value: Integer -> Integer = n => n + 2")).unwrap(),
    )];
    let a = CheckedDeclarations::check(&declarations, &a, Limits::default())
        .unwrap();
    let b = CheckedDeclarations::check(&declarations, &b, Limits::default())
        .unwrap();
    let changed =
        CheckedDeclarations::check(&declarations, &changed, Limits::default())
            .unwrap();
    b.compatible(&a, &[index(&a, "f")], Limits::default())
        .unwrap();
    assert!(matches!(
        changed.compatible(&a, &[index(&a, "f")], Limits::default()),
        Err(Error::IncompatibleInterface { .. })
    ));
}
#[test]
fn field_defaults_constructors_bounds_and_returned_heads() {
    refuses(
        "pub type R {pub n: Integer = 10}\npub f: R -> Integer",
        "pub type R {pub n: Integer = 11}\npub f: R -> Integer",
        "f",
    );
    refuses(
        "pub type R {A(n: Integer), B}\npub f: R -> Integer",
        "pub type R {A(n: String), B}\npub f: R -> Integer",
        "f",
    );
    refuses(
        "pub type R<T: Eq> {pub n: T}\npub f: R<a> -> a",
        "pub type R<T: Eq & Show> {pub n: T}\npub f: R<a> -> a",
        "f",
    );
    refuses(
        "pub f: Integer -> Integer -> Integer = x => (y => x + y)",
        "pub f: Integer -> Integer -> Integer = x y => x + y",
        "f",
    );
    matches("pub answer = 1", "## shifted\npub answer = 1", "answer");
    refuses("pub answer = 1", "pub answer = \"one\"", "answer");
}
#[test]
fn malformed_catalogs_and_missing_members_are_typed_refusals() {
    let a = checked_declarations("pub f: Integer -> Integer");
    let b = checked_declarations("pub other: Integer -> Integer");
    assert_eq!(
        b.compatible(&a, &[index(&a, "f")], Limits::default()),
        Err(Error::MissingMember { required: 0 })
    );
    let mut d = host("pub f: Integer -> Integer");
    d.modules[0].module.entries.clear();
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], Limits::default()),
        Err(Error::InvalidContract { .. })
    ));
    let mut d = host("pub f: Integer -> Integer");
    d.modules.push(d.modules[0].clone());
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], Limits::default()),
        Err(Error::InvalidContract { .. })
    ));
    assert!(matches!(
        CheckedDeclarations::check(
            &host("pub f: Unknown -> Integer"),
            &[],
            Limits::default()
        ),
        Err(Error::InvalidContract { .. })
    ));
}
#[test]
fn inclusive_logical_node_and_work_limits() {
    let d = host("pub f: Integer -> Integer");
    for nodes in [true, false] {
        let mut low = 0;
        let mut high = if nodes {
            Limits::default().nodes as u64
        } else {
            Limits::default().work
        };
        while low < high {
            let middle = low + (high - low) / 2;
            let limits = if nodes {
                Limits {
                    nodes: usize::try_from(middle).unwrap(),
                    ..Limits::default()
                }
            } else {
                Limits {
                    work: middle,
                    ..Limits::default()
                }
            };
            match CheckedDeclarations::check(&d, &[], limits) {
                Ok(_) => high = middle,
                Err(Error::LimitExceeded { bound })
                    if bound
                        == if nodes { Bound::Nodes } else { Bound::Work } =>
                {
                    low = middle + 1;
                }
                Err(error) => panic!("unexpected bound refusal {error:?}"),
            }
        }
        let exact = if nodes {
            Limits {
                nodes: usize::try_from(low).unwrap(),
                ..Limits::default()
            }
        } else {
            Limits {
                work: low,
                ..Limits::default()
            }
        };
        assert!(CheckedDeclarations::check(&d, &[], exact).is_ok());
        assert!(low > 0);
        let short = if nodes {
            Limits {
                nodes: usize::try_from(low - 1).unwrap(),
                ..Limits::default()
            }
        } else {
            Limits {
                work: low - 1,
                ..Limits::default()
            }
        };
        assert!(matches!(
            CheckedDeclarations::check(&d, &[], short),
            Err(Error::LimitExceeded { .. })
        ));
    }
    assert!(CheckedDeclarations::check(
        &d,
        &[],
        Limits {
            modules: 1,
            ..Limits::default()
        }
    )
    .is_ok());
}

#[test]
fn defaults_and_initializers_request_no_execution() {
    let source = "pub effect: () -> Integer\npub initializer: Integer = (effect ())\npub f: (value: Integer = (effect ())) -> Integer\npub fault: (value: Integer = (1 / 0)) -> Integer";
    let a = checked_declarations(source);
    let b = checked_declarations(source);
    b.compatible(&a, &[index(&a, "f"), index(&a, "fault")], Limits::default())
        .unwrap();
    assert!(
        a.members()
            .iter()
            .find(|s| s.member.name == "effect")
            .unwrap()
            .member
            .provider
    );
}

#[test]
fn non_callable_source_cycles_remain_invalid() {
    let declarations = host("pub bad: Integer = bad");
    assert!(matches!(
        CheckedDeclarations::check(&declarations, &[], Limits::default()),
        Err(Error::InvalidContract { .. })
    ));
}

#[test]
fn public_source_visibility_and_owned_string_budgets() {
    refuses("pub f: Integer -> Integer", "f: Integer -> Integer", "f");
    refuses(
        "pub type R {pub n: Integer}\npub f: R -> Integer",
        "type R {pub n: Integer}\npub f: R -> Integer",
        "f",
    );
    let mut d = host("pub f: Integer -> Integer");
    let limits = Limits {
        work: minimum_work(&d),
        ..Limits::default()
    };
    assert!(CheckedDeclarations::check(&d, &[], limits).is_ok());
    d.modules[0].module.span.end = 0;
    d.modules[0].module.doc = Some(fipe::documentation::Text {
        text: "x".repeat(1_000_000),
        lines: vec![],
    });
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], limits),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
}

#[test]
fn generic_helper_actual_equality_and_builtin_walkers_follow_written_code() {
    let required = "pub type R: Eq {pub n: Integer}\nimpl R: Eq {eq: Self -> (self: Self) -> Bool = other self => True}\nhelper: Eq a => a -> Bool = value => value == value\npub f: (value: Bool = (helper (R 1))) -> Bool";
    matches(required, required, "f");
    refuses(required, &required.replace("=> True", "=> False"), "f");
    let show = "pub type R: Show {pub n: Integer}\nimpl R: Show {show: (self: Self) -> String = self => \"before\"}\nhelper: Show a => a -> String = value => show value\npub f: (value: String = (helper (R 1))) -> String";
    matches(show, show, "f");
    refuses(show, &show.replace("\"before\"", "\"after\""), "f");
    matches(
        show,
        &format!("{show}\nunrelated: Integer -> Integer = n => n + 500"),
        "f",
    );
}
#[test]
fn derived_helper_walk_and_code_only_layout_are_checked() {
    let source = "pub type S: Eq {pub n: Integer}\nimpl S: Eq {eq: Self -> (self: Self) -> Bool = other self => True}\npub type R: Eq {pub s: S}\nhelper: Eq a => a -> Bool = value => value == value\npub f: (value: Bool = (helper (R (S 1)))) -> Bool";
    matches(source, source, "f");
    refuses(source, &source.replace("=> True", "=> False"), "f");
    let record = "pub type R {pub n: Integer}\npub f: (value: Integer = ((R {n: 1}).n)) -> Integer";
    matches(record, record, "f");
    refuses(record, &record.replace("pub n:", "n:"), "f");
}

#[test]
fn generic_supplied_resource_and_container_helper_code_is_selected() {
    let resource = "pub type resource Rd<T>\npub get: Rd<Integer>\nimpl Rd<a>: Show {show: (self: Self) -> String = self => \"before\"}\nhelper: Show a => a -> String = value => show value\npub f: (value: String = (helper get)) -> String";
    matches(resource, resource, "f");
    refuses(resource, &resource.replace("\"before\"", "\"after\""), "f");
    let container = "pub type R: Show {pub n: Integer}\nimpl R: Show {show: (self: Self) -> String = self => \"before\"}\nhelper: Show a => a -> String = value => show value\npub f: (value: String = (helper [R 1])) -> String";
    matches(container, container, "f");
    refuses(
        container,
        &container.replace("\"before\"", "\"after\""),
        "f",
    );
}

#[test]
fn inclusive_module_member_limits_and_symbolic_omitted_owner() {
    let declarations = host("pub ping: () -> ()");
    let exact = Limits {
        modules: 1,
        members: 1,
        ..Limits::default()
    };
    let required =
        CheckedDeclarations::check(&declarations, &[], exact).unwrap();
    let target = CheckedDeclarations::check(&declarations, &[], exact).unwrap();
    target.compatible(&required, &[0], exact).unwrap();
    for limits in [
        Limits {
            modules: 0,
            ..exact
        },
        Limits {
            members: 0,
            ..exact
        },
    ] {
        assert!(matches!(
            CheckedDeclarations::check(&declarations, &[], limits),
            Err(Error::LimitExceeded { .. })
        ));
        assert!(matches!(
            target.compatible(&required, &[0], limits),
            Err(Error::LimitExceeded { .. })
        ));
    }
    let bare =
        "pub type resource Rd<T>\nimpl Rd {inspect: (self: Rd<a>) -> Integer}";
    let original = checked_declarations(bare);
    let owner = &original.members()[index(&original, "inspect")].member.owner;
    assert!(
        matches!(owner, Some(Type::Named { arguments, .. }) if arguments == &[Type::Var(Var(0))])
    );
    matches(bare, &bare.replace("Rd<T>", "Rd<U>"), "inspect");
}
#[test]
fn overloaded_members_require_original_claim_and_shape() {
    let required = checked_declarations(
        "pub type resource R\nimpl R: From<Integer> {from: Integer -> Self}",
    );
    let target = checked_declarations("pub type resource R\nimpl R: From<String> {from: String -> Self}\nimpl R: From<Integer> {from: Integer -> Self}");
    target
        .compatible(&required, &[index(&required, "from")], Limits::default())
        .unwrap();
    let wrong = checked_declarations(
        "pub type resource R\nimpl R: From<String> {from: String -> Self}",
    );
    assert!(matches!(
        wrong.compatible(
            &required,
            &[index(&required, "from")],
            Limits::default()
        ),
        Err(Error::MissingMember { .. })
    ));
}

#[test]
fn selected_layout_dependencies_count_distinct_source_modules() {
    let mut declarations = Declarations::new();
    declarations
        .module("source", "pub type R {pub n: Integer}")
        .unwrap();
    declarations
        .module(
            "host",
            "pub f: source.R -> Integer\npub g: source.R -> Integer",
        )
        .unwrap();
    let required =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let target =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let selected = [index(&required, "f"), index(&required, "g")];
    target
        .compatible(
            &required,
            &selected,
            Limits {
                modules: 2,
                ..Limits::default()
            },
        )
        .unwrap();
    assert!(matches!(
        target.compatible(
            &required,
            &selected,
            Limits {
                modules: 1,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded {
            bound: Bound::Modules
        })
    ));
}

#[test]
fn lazy_constructor_defaults_see_only_their_own_earlier_fields() {
    let source =
        "n = True\npub type S {A(n: Bool), B(x: Integer = n)}\npub f: S -> ()";
    matches(source, source, "f");
    refuses(source, &source.replace("n = True", "n = False"), "f");
}

#[test]
fn written_annotation_and_head_defaults_keep_earlier_bindings() {
    let annotated = "seed = True\npub keep: (seed: Integer) -> (copy: Integer = seed) -> Integer = seed copy => copy";
    matches(
        annotated,
        &annotated.replace("seed = True", "seed = False"),
        "keep",
    );
    let signature = "pub keep: (x: Integer) -> (y: Integer) -> (z: Integer = x) -> Integer = x y z => z";
    refuses(signature, &signature.replace("= x)", "= y)"), "keep");
    let head = "seed = True\npub keep: Integer -> Integer -> Integer = seed (copy = seed) => copy";
    matches(head, &head.replace("seed = True", "seed = False"), "keep");
    let tuple = "pub keep: (Integer * Integer) -> Integer -> Integer = (x, y) (copy = x) => copy";
    matches(
        tuple,
        &tuple.replace("(x, y) (copy = x)", "(a, b) (copy = a)"),
        "keep",
    );
    refuses(tuple, &tuple.replace("copy = x", "copy = y"), "keep");
}

#[test]
fn defaulted_named_parameters_are_universal_and_query_order_independent() {
    let source = "pub type Box<T = Integer> {pub value: T}\npub get: Box";
    matches(source, &format!("pub echo: a -> a\n{source}"), "get");
    matches(
        source,
        &source
            .replace("<T = Integer>", "<U = Integer>")
            .replace("value: T", "value: U"),
        "get",
    );
    refuses(source, &source.replace("T = Integer", "T = String"), "get");
    let result = checked_declarations(source);
    let schema = &result.members()[index(&result,"get")].named.iter().find(|n| matches!(&n.shape.ty, Type::Named{name,..} if name.name == "Box")).unwrap().shape;
    assert!(
        matches!(&schema.ty, Type::Named{arguments,..} if arguments == &[Type::Var(Var(0))])
    );
    assert_eq!(schema.constructors[0].fields[0].ty, Type::Var(Var(0)));
}

#[test]
fn parsed_generic_arguments_retain_original_binder_positions() {
    let source = "pub probe: c -> Bool\npub keep: (x: a) -> (y: b) -> (z: Bool = (probe<a> ())) -> Bool";
    matches(
        source,
        &source
            .replace("x: a", "x: p")
            .replace("y: b", "y: q")
            .replace("probe<a>", "probe<p>"),
        "keep",
    );
    refuses(source, &source.replace("probe<a>", "probe<b>"), "keep");
}

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn public_namespace_metadata_must_match_its_source() {
    use fipe::decl::Kind;
    let original = host("pub x = 1\npub f: (n: Integer = x) -> Integer\npub g: String -> String\npub v: Integer\npub type R {pub x: Integer}");
    let rejected = |d: &Declarations| {
        assert!(matches!(
            CheckedDeclarations::check(d, &[], Limits::default()),
            Err(Error::InvalidContract { .. })
        ));
    };
    let donor = host(&format!("pub a: {}Integer", "Integer -> ".repeat(20)));
    let Kind::Function {
        result: foreign, ..
    } = donor.modules[0].values[0].kind
    else {
        panic!()
    };
    let mut d = original.clone();
    d.modules[0].values[0].kind = Kind::Binding {
        annotation: Some(foreign),
    };
    rejected(&d);
    // Genuine in-range IDs from a different source declaration are not coherent.
    let Kind::Function { result: wrong, .. } =
        original.modules[0].values[2].kind
    else {
        panic!()
    };
    for replacement in [
        Kind::Binding {
            annotation: Some(wrong),
        },
        Kind::Value { ty: wrong },
    ] {
        let mut d = original.clone();
        d.modules[0].values[0].kind = replacement;
        rejected(&d);
    }
    for id in [foreign, wrong] {
        let mut d = original.clone();
        d.modules[0].values[3].kind = Kind::Value { ty: id };
        rejected(&d);
    }
    let parsed = parse(lex("x = 1 + 2 + 3 + 4 + 5 + 6 + 7 + 8 + 9")).unwrap();
    let fipe::ast::Entry::Line(default) = parsed.entries[0] else {
        panic!()
    };
    for replacement in [Some(default), None] {
        let mut d = original.clone();
        let Kind::Function { spots, .. } = &mut d.modules[0].values[1].kind
        else {
            panic!()
        };
        spots[0].default = replacement;
        rejected(&d);
    }
    for mutation in 0..8 {
        let mut d = original.clone();
        let f = &mut d.modules[0].values[1];
        let Kind::Function {
            constraints,
            spots,
            result,
        } = &mut f.kind
        else {
            panic!()
        };
        match mutation {
            0 => *result = foreign,
            1 => *result = wrong,
            2 => spots[0].ty = foreign,
            3 => spots[0].ty = wrong,
            4 => spots[0].default = None,
            5 => spots[0].span.end += 1,
            6 => spots[0].name = Some("other".into()),
            _ => *constraints += 1,
        }
        rejected(&d);
    }
    for mutation in 0..9 {
        let mut d = original.clone();
        match mutation {
            0 => d.modules[0].values[0].name = "other".into(),
            1 => d.modules[0].values[0].public = false,
            2 => {
                let copy = d.modules[0].values[0].clone();
                d.modules[0].values.push(copy);
            }
            3 => {
                d.modules[0].values.pop();
            }
            _ => {
                let Kind::Type {
                    resource,
                    parameters,
                    opaque,
                    constructors,
                } = &mut d.modules[0].types[0].kind
                else {
                    panic!()
                };
                match mutation {
                    4 => *resource = true,
                    5 => *parameters += 1,
                    6 => *opaque = true,
                    7 => constructors.push("Other".into()),
                    _ => constructors[0] = "Other".into(),
                }
            }
        }
        rejected(&d);
    }
    let mut d = original.clone();
    d.prelude.values[0].name = "forged".into();
    rejected(&d);
    let mut d = original.clone();
    d.commands("pub f: Integer -> Integer").unwrap();
    d.commands.as_mut().unwrap().values[0].public = false;
    rejected(&d);
    let mut d = original;
    d.modules[0].values.reverse();
    d.modules[0].types.reverse();
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
}

#[test]
fn public_nested_edges_are_charged_before_traversal() {
    use fipe::{
        ast::{Entry, ItemKind},
        decl::Kind,
    };
    let original = host("pub type Small: Integer where self < 10");
    let low = minimum_work(&original);
    assert!(CheckedDeclarations::check(
        &original,
        &[],
        Limits {
            work: low,
            ..Limits::default()
        }
    )
    .is_ok());
    assert!(matches!(
        CheckedDeclarations::check(
            &original,
            &[],
            Limits {
                work: low - 1,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
    let mut d = original.clone();
    let Entry::Item(item) = &mut d.modules[0].module.entries[0] else {
        panic!()
    };
    let ItemKind::Type { limits, .. } = &mut item.kind else {
        panic!()
    };
    limits.resize(100_000, limits[0].clone());
    assert!(matches!(
        CheckedDeclarations::check(
            &d,
            &[],
            Limits {
                work: low,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
    let mut d = host("pub f: (n: Integer = 1) -> Integer");
    let metadata_work = minimum_work(&d);
    assert!(CheckedDeclarations::check(
        &d,
        &[],
        Limits {
            work: metadata_work,
            ..Limits::default()
        }
    )
    .is_ok());
    let Kind::Function { spots, .. } = &mut d.modules[0].values[0].kind else {
        panic!()
    };
    spots.resize(100_000, spots[0].clone());
    assert!(matches!(
        CheckedDeclarations::check(
            &d,
            &[],
            Limits {
                work: metadata_work,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
    let mut d = original;
    let Entry::Item(item) = &mut d.modules[0].module.entries[0] else {
        panic!()
    };
    let ItemKind::Type { parameters, .. } = &mut item.kind else {
        panic!()
    };
    let donor = host("pub type Box<T> {pub x: T}");
    let Entry::Item(item) = &donor.modules[0].module.entries[0] else {
        panic!()
    };
    let ItemKind::Type {
        parameters: seed, ..
    } = &item.kind
    else {
        panic!()
    };
    parameters.resize(100_000, seed[0].clone());
    assert!(matches!(
        CheckedDeclarations::check(
            &d,
            &[],
            Limits {
                work: low,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
}

#[test]
fn coherent_resource_forms_use_declaration_validation() {
    use fipe::{
        ast::{Entry, ItemKind},
        decl::{Kind, Namespace, Reason},
    };
    for ordinary in [
        "pub type R {pub x: Integer}",
        "pub type R {}",
        "pub type R { Make(value: Integer) }",
        "pub type R: Integer",
        "pub type R: Integer where self < 10",
    ] {
        let ordinary = format!("{ordinary}\npub f: R -> Integer");
        let invalid_source = ordinary.replacen("type R", "type resource R", 1);
        for name in ["host", "commands"] {
            let mut d = Declarations::new();
            if name == "commands" {
                d.commands(&ordinary).unwrap();
            } else {
                d.module(name, &ordinary).unwrap();
            }
            CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
            let errors = Namespace::parse(name, &invalid_source).unwrap_err();
            let expected_site = errors
                .iter()
                .find(|e| matches!(e.reason, Reason::ResourceForm))
                .unwrap()
                .span;
            let namespace = if name == "commands" {
                d.commands.as_mut().unwrap()
            } else {
                &mut d.modules[0]
            };
            let Entry::Item(item) = &mut namespace.module.entries[0] else {
                panic!()
            };
            let ItemKind::Type { resource, name, .. } = &mut item.kind else {
                panic!()
            };
            let site = name.span;
            assert_eq!(
                site.end - site.start,
                expected_site.end - expected_site.start
            );
            *resource = true;
            let Kind::Type { resource, .. } = &mut namespace.types[0].kind
            else {
                panic!()
            };
            *resource = true;
            assert!(matches!(
                CheckedDeclarations::check(&d, &[], Limits::default()),
                Err(Error::InvalidContract { module: 1, site: actual }) if actual == site
            ));
        }
    }
    matches(
        "pub type resource R<T>\npub f: R<a> -> a",
        "pub type resource R<U>\npub f: R<b> -> b",
        "f",
    );
    let mut d = Declarations::new();
    d.commands("pub type resource R<T>\npub f: R<a> -> a")
        .unwrap();
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
}

#[test]
fn resources_require_host_registration_in_each_source_context() {
    use fipe::{
        ast::{Entry, ItemKind},
        decl::{Kind, Namespace, Reason},
    };
    let mut d = Declarations::new();
    let donor = Namespace::parse("host", "pub type R").unwrap();
    d.prelude
        .module
        .entries
        .push(donor.module.entries[0].clone());
    d.prelude.types.push(donor.types[0].clone());
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
    assert!(Namespace::parse("prelude", "pub type resource R")
        .unwrap_err()
        .iter()
        .any(|e| matches!(e.reason, Reason::ResourceForm)));
    let Entry::Item(item) = d.prelude.module.entries.last_mut().unwrap() else {
        panic!()
    };
    let ItemKind::Type { resource, name, .. } = &mut item.kind else {
        panic!()
    };
    let site = name.span;
    *resource = true;
    let Kind::Type { resource, .. } =
        &mut d.prelude.types.last_mut().unwrap().kind
    else {
        panic!()
    };
    *resource = true;
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], Limits::default()),
        Err(Error::InvalidContract { module: 0, site: actual }) if actual == site
    ));
    let d = host("pub f: Integer -> Integer");
    let ordinary = parse(lex("pub type R")).unwrap();
    CheckedDeclarations::check(
        &d,
        &[("helper".into(), ordinary)],
        Limits::default(),
    )
    .unwrap();
    let resource = parse(lex("pub type resource R")).unwrap();
    let site = resource.span;
    assert!(matches!(
        CheckedDeclarations::check(&d, &[("helper".into(), resource)], Limits::default()),
        Err(Error::InvalidContract { module: 2, site: actual }) if actual == site
    ));
}

#[test]
fn coherent_duplicate_fields_and_signature_labels_are_invalid() {
    use fipe::{
        ast::{Entry, ItemKind, Member, TypeKind},
        decl::{Kind, Namespace, Reason, Spot},
    };
    for (source, replacement) in [
        ("pub type R {pub x: Integer, pub y: Integer}\npub f: R -> Integer", "x"),
        ("type Flag: Bool\npub type R {pub first: Flag, pub other: Flag}\npub f: R -> Integer", "further"),
    ] {
        let mut d = host(source);
        CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
        let invalid = source.replace(
            if replacement == "x" { "pub y:" } else { "pub other:" },
            &format!("pub {replacement}:"),
        );
        assert!(Namespace::parse("host", &invalid)
            .unwrap_err()
            .iter()
            .any(|e| matches!(e.reason, Reason::Spots { .. })));
        let field = d.modules[0].module.entries.iter_mut().find_map(|entry| {
            let Entry::Item(item) = entry else { return None };
            let ItemKind::Type { members: Some(members), .. } = &mut item.kind else { return None };
            match &mut members[1] {
                Member::Field(field) => Some(field),
                Member::Constructor { .. } => None,
            }
        }).unwrap();
        let site = field.name.span;
        field.name.segments[0] = replacement.into();
        assert!(matches!(
            CheckedDeclarations::check(&d, &[], Limits::default()),
            Err(Error::InvalidContract { module: 1, site: actual }) if actual == site
        ));
    }
    let source = "pub f: (x: Integer) -> (y: Integer) -> Integer";
    let mut d = host(source);
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
    let invalid = source.replace("y:", "x:");
    assert!(Namespace::parse("host", &invalid)
        .unwrap_err()
        .iter()
        .any(|e| matches!(e.reason, Reason::Spots { .. })));
    let valid_file = parse(lex(source)).unwrap();
    CheckedDeclarations::check(
        &d,
        &[("helper".into(), valid_file)],
        Limits::default(),
    )
    .unwrap();
    let module = parse(lex(&invalid)).unwrap();
    assert!(matches!(
        CheckedDeclarations::check(
            &d,
            &[("helper".into(), module.clone())],
            Limits::default()
        ),
        Err(Error::InvalidContract { module: 2, .. })
    ));
    // Build coherent public metadata using only IDs from the actual parsed input.
    let Entry::Item(item) = &module.entries[0] else {
        panic!()
    };
    let ItemKind::Declare { ty, .. } = &item.kind else {
        panic!()
    };
    let mut current = *ty;
    let mut spots = Vec::new();
    while let TypeKind::Function { parameter, result } =
        module.ty(current).unwrap().kind
    {
        let node = module.ty(parameter).unwrap();
        let TypeKind::Labeled { name, ty, default } = &node.kind else {
            panic!()
        };
        spots.push(Spot {
            name: name.segments.last().cloned(),
            ty: *ty,
            default: *default,
            span: node.span,
        });
        current = result;
    }
    d.modules[0].values[0].kind = Kind::Function {
        constraints: 0,
        spots,
        result: current,
    };
    d.modules[0].module = module;
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], Limits::default()),
        Err(Error::InvalidContract { module: 1, .. })
    ));
}

#[test]
fn bool_alias_spot_validation_has_an_inclusive_work_boundary() {
    let d = host("type First: Bool\ntype Flag: First\npub f: (first: Flag) -> (other: Flag) -> Integer");
    let low = minimum_work(&d);
    assert!(CheckedDeclarations::check(
        &d,
        &[],
        Limits {
            work: low,
            ..Limits::default()
        }
    )
    .is_ok());
    assert!(matches!(
        CheckedDeclarations::check(
            &d,
            &[],
            Limits {
                work: low - 1,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded { bound: Bound::Work })
    ));
}

#[test]
fn coherent_claim_blocks_use_shared_declaration_rules() {
    use fipe::{
        ast::{Entry, ItemKind},
        decl::Reason,
    };
    let source = "type V\nimpl V: Zero { zero: Self }\npub f: V -> V";
    for (mode, invalid) in [
        (0, "type V\nimpl V: Zero {}\npub f: V -> V"),
        (1, "type V\nimpl V: Zero {zero: Self, zero: Self}\npub f: V -> V"),
        (2, "type V\nimpl V: Zero {other: Self}\npub f: V -> V"),
        (3, "type V\nimpl V: Zero {zero: Self}\nimpl V: Zero {zero: Self}\npub f: V -> V"),
    ] {
        let mut d = host(source);
        CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
        let mut parsed = d.clone();
        assert!(parsed.module("host", invalid).unwrap_err().iter().any(|e| matches!(e.reason, Reason::ClaimBlock { .. })));
        let Entry::Item(item) = &mut d.modules[0].module.entries[1] else { panic!() };
        let ItemKind::Impl { members, .. } = &mut item.kind else { panic!() };
        match mode {
            0 => members.clear(),
            1 => members.push(members[0].clone()),
            2 => {
                let fipe::ast::ImplMember::Named { name, .. } = &mut members[0] else { panic!() };
                name.segments[0] = "other".into();
            }
            _ => {
                let block = d.modules[0].module.entries[1].clone();
                d.modules[0].module.entries.push(block);
            }
        }
        assert!(matches!(CheckedDeclarations::check(&d, &[], Limits::default()), Err(Error::InvalidContract { module: 1, .. })));
    }
    let mut d = Declarations::new();
    d.module("limits", "pub type Probe<T> where self.inspect: T")
        .unwrap();
    d.module("nested.host", "pub type R<T>\nimpl R<T>: limits.Probe<T> {inspect: (self: Self) -> T}\npub f: R<a> -> a").unwrap();
    d.commands("pub type C\nimpl C: limits.Probe<Integer> {inspect: (self: Self) -> Integer}").unwrap();
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
}

#[test]
fn coherent_namespace_names_use_registration_rules() {
    use fipe::decl::Reason;
    let source = "pub f: Integer -> Integer";
    for name in ["Upper", "prelude", "commands", "bad..path", "parent.child"] {
        let mut d = host(source);
        if name == "parent.child" {
            d.module("parent", "pub child: Integer").unwrap();
        }
        CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
        let mut actual = d.clone();
        assert!(actual.module(name, source).unwrap_err().iter().any(
            |e| matches!(
                e.reason,
                Reason::ModuleName { .. } | Reason::ModuleConflict { .. }
            )
        ));
        d.modules[0].name = name.into();
        assert!(matches!(
            CheckedDeclarations::check(&d, &[], Limits::default()),
            Err(Error::InvalidContract { module: 1, .. })
        ));
    }
    let mut d = Declarations::new();
    d.module("parent.child", source).unwrap();
    d.module("parent.sibling", "pub g: Integer -> String")
        .unwrap();
    d.module("parent", "pub extra: Integer").unwrap();
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
    let original = d.clone();
    assert!(d
        .module("parent", "pub child: Integer")
        .unwrap_err()
        .iter()
        .any(|e| matches!(e.reason, Reason::ModuleConflict { .. })));
    assert_eq!(d, original);
    let donor = host("pub child: Integer");
    let parent = d.modules.iter_mut().find(|n| n.name == "parent").unwrap();
    parent.module = donor.modules[0].module.clone();
    parent.types = donor.modules[0].types.clone();
    parent.values = donor.modules[0].values.clone();
    assert!(matches!(
        CheckedDeclarations::check(&d, &[], Limits::default()),
        Err(Error::InvalidContract { .. })
    ));
}

#[test]
fn coherent_supplied_member_types_use_the_real_declaration_checker() {
    use fipe::{
        ast::{Entry, ImplMember, ItemKind},
        decl::{Kind, Namespace, Reason},
    };
    let source =
        "type V\nimpl V: Zero { zero: Self }\npub donor: String\npub f: V -> V";
    for name in ["host", "commands"] {
        let mut d = Declarations::new();
        if name == "commands" {
            d.commands(source).unwrap();
        } else {
            d.module(name, source).unwrap();
        }
        CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
        assert!(Namespace::parse(
            name,
            &source.replace("zero: Self", "zero: String")
        )
        .unwrap_err()
        .iter()
        .any(|e| matches!(e.reason, Reason::ClaimBlock { .. })));
        let namespace = if name == "commands" {
            d.commands.as_mut().unwrap()
        } else {
            &mut d.modules[0]
        };
        let Kind::Value { ty } = namespace.value("donor").unwrap().kind else {
            panic!()
        };
        let Entry::Item(item) = &mut namespace.module.entries[1] else {
            panic!()
        };
        let site = item.span;
        let ItemKind::Impl { members, .. } = &mut item.kind else {
            panic!()
        };
        let ImplMember::Named { annotation, .. } = &mut members[0] else {
            panic!()
        };
        *annotation = Some(ty);
        assert!(
            matches!(CheckedDeclarations::check(&d, &[], Limits::default()), Err(Error::InvalidContract { module: 1, site: actual }) if actual == site)
        );
    }
}

#[test]
fn public_names_require_components_before_shared_validation() {
    use fipe::ast::{Entry, ImplMember, ItemKind, Limit, Member};
    for (source, position) in [
        ("pub f: Integer", "declaration"),
        ("type V\nimpl V: Zero {zero: Self}", "implementation"),
        ("pub type Probe where self.inspect: Integer", "limit"),
        ("pub type R<T>", "parameter"),
        ("pub type R {pub value: Integer}", "field"),
        ("pub type R {Make(value: Integer)}", "constructor"),
    ] {
        let d = host(source);
        CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
        for empty_component in [false, true] {
            let mut changed = d.clone();
            let module = &mut changed.modules[0].module;
            let name = module
                .entries
                .iter_mut()
                .find_map(|e| {
                    let Entry::Item(item) = e else { return None };
                    match &mut item.kind {
                        ItemKind::Declare { name, .. }
                            if position == "declaration" =>
                        {
                            Some(name)
                        }
                        ItemKind::Impl { members, .. }
                            if position == "implementation" =>
                        {
                            members.iter_mut().find_map(|m| match m {
                                ImplMember::Named { name, .. } => Some(name),
                                ImplMember::Constructor { .. } => None,
                            })
                        }
                        ItemKind::Type { limits, .. }
                            if position == "limit" =>
                        {
                            limits.iter_mut().find_map(|l| match l {
                                Limit::Member { name, .. } => Some(name),
                                Limit::Test(_) => None,
                            })
                        }
                        ItemKind::Type { parameters, .. }
                            if position == "parameter" =>
                        {
                            parameters.first_mut().map(|p| &mut p.name)
                        }
                        ItemKind::Type {
                            members: Some(members),
                            ..
                        } => members.iter_mut().find_map(|m| match m {
                            Member::Field(field) if position == "field" => {
                                Some(&mut field.name)
                            }
                            Member::Constructor { name, .. }
                                if position == "constructor" =>
                            {
                                Some(name)
                            }
                            _ => None,
                        }),
                        _ => None,
                    }
                })
                .unwrap();
            let site = name.span;
            name.segments.clear();
            if empty_component {
                name.segments.push(String::new());
            }
            assert!(
                matches!(CheckedDeclarations::check(&changed, &[], Limits::default()), Err(Error::InvalidContract { module: 1, site: actual }) if actual == site),
                "{position} component={empty_component}"
            );
        }
    }
    let mut d = Declarations::new();
    d.module("source", "pub helper: Integer -> Integer")
        .unwrap();
    d.module("host", "use source.helper as renamed\npub f: Integer")
        .unwrap();
    CheckedDeclarations::check(&d, &[], Limits::default()).unwrap();
    for empty_component in [false, true] {
        let mut changed = d.clone();
        let Entry::Item(item) = &mut changed.modules[1].module.entries[0]
        else {
            panic!()
        };
        let ItemKind::Use { names } = &mut item.kind else {
            panic!()
        };
        let name = names[0].alias.as_mut().unwrap();
        let site = name.span;
        name.segments.clear();
        if empty_component {
            name.segments.push(String::new());
        }
        assert!(
            matches!(CheckedDeclarations::check(&changed, &[], Limits::default()), Err(Error::InvalidContract { module: 2, site: actual }) if actual == site)
        );
    }
}

#[test]
fn name_preflight_preserves_module_indices_and_work_precedence() {
    use fipe::ast::{Entry, ItemKind};
    let mut d = host("pub host_value: Integer");
    d.commands("pub command_value: Integer").unwrap();
    let file = parse(lex("pub file_value: Integer")).unwrap();
    CheckedDeclarations::check(
        &d,
        &[("helper".into(), file.clone())],
        Limits::default(),
    )
    .unwrap();
    for index in 0..4 {
        let mut changed = d.clone();
        let mut files = vec![("helper".into(), file.clone())];
        let module = match index {
            0 => &mut changed.prelude.module,
            1 => &mut changed.commands.as_mut().unwrap().module,
            2 => &mut changed.modules[0].module,
            _ => &mut files[0].1,
        };
        let name = module
            .entries
            .iter_mut()
            .find_map(|e| match e {
                Entry::Item(item) => match &mut item.kind {
                    ItemKind::Declare { name, .. } => Some(name),
                    _ => None,
                },
                Entry::Line(_) => None,
            })
            .unwrap();
        let site = name.span;
        name.segments.clear();
        assert!(
            matches!(CheckedDeclarations::check(&changed, &files, Limits::default()),
            Err(Error::InvalidContract {module, site: actual}) if module == index && actual == site)
        );
        assert!(matches!(
            CheckedDeclarations::check(
                &changed,
                &files,
                Limits {
                    work: 0,
                    ..Limits::default()
                }
            ),
            Err(Error::LimitExceeded { bound: Bound::Work })
        ));
    }
}
