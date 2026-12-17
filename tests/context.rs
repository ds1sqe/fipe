//! Contextual fragments preserve canonical modules instead of copying them as main.
mod common;

use common::pipeline::module;
use fipe::{
    ast::Module,
    check::{self, Context, ContextError, ContextUnit, Options},
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    resolve::Origin,
    value::{Prelude, Value},
    vm::Machine,
};

fn files(sources: &[(&str, &str)]) -> Vec<(String, Module)> {
    sources
        .iter()
        .map(|(stem, source)| ((*stem).into(), module(source)))
        .collect()
}

fn contextual(
    stem: &str,
    source: &str,
    files: &[(String, Module)],
) -> ContextUnit {
    check::check_context(
        Context::File {
            stem,
            fragment: &module(source),
        },
        &Declarations::new(),
        files,
        Options::default(),
    )
    .unwrap_or_else(|errors| panic!("{stem}: {source}: {errors:?}"))
}

fn assert_true(context: &ContextUnit) {
    let program = check::program(&context.unit);
    let mut machine = Machine::new(Some(1 << 20));
    let Outcome::Done(Ok(value)) = machine.run(&program) else {
        panic!("expected pure successful context")
    };
    assert!(
        Prelude::new(&program.tables.borrow()).is_true(&value),
        "{value:?}"
    );
}

#[test]
fn private_owner_calls_and_imported_signatures_share_the_original_nominal_type()
{
    let files = files(&[
        ("foo", "pub type T { pub x: Integer }\nmake: Integer -> T = x => T { x: x }"),
        ("bar", "use foo\npub accept: foo.T -> Bool = t => t.x == 7"),
    ]);
    for source in [
        "use bar\nbar.accept (make 7)",
        "use bar as helper\nhelper.accept (make 7)",
        "use foo as canonical\nuse bar\nbar.accept (canonical.T { x: 7 })",
    ] {
        let context = contextual("foo", source, &files);
        assert_true(&context);
        assert!(context.origins.contains(&Origin::File("foo".into())));
        assert!(context.origins.contains(&Origin::File("bar".into())));
        let tables = context.unit.tables();
        let meanings: Vec<_> = tables
            .meanings
            .iter()
            .filter(|meaning| meaning.label == "T")
            .collect();
        assert_eq!(meanings.len(), 1);
        assert_eq!(tables.namespaces[meanings[0].namespace], "foo");
    }
    let fragment = module("use foo\nfoo.make 7");
    assert!(check::check_context(
        Context::File {
            stem: "bar",
            fragment: &fragment
        },
        &Declarations::new(),
        &files,
        Options::default()
    )
    .is_err());
}

#[test]
fn private_destructured_values_and_final_shadowing_are_real_owner_bindings() {
    let files = files(&[("foo", "(first, second) = (3, 4)\nfirst = 9")]);
    assert_true(&contextual("foo", "first == 9 && second == 4", &files));
    assert_true(&contextual(
        "foo",
        "first = 7\nfirst == 7 && second == 4",
        &files,
    ));
}

#[test]
fn owner_private_fields_and_members_do_not_escape_to_helpers() {
    let owner = "pub type T { x: Integer }\nmake = x => T { x: x }\nimpl T { read = self => self.x }";
    let files = files(&[
        ("foo", owner),
        ("bar", "use foo\npub bad = t => foo.T.read t"),
    ]);
    for source in [
        "(make 7).x == 7",
        "(T.read (make 7)) == 7",
        "(T { x: 7 }).read == 7",
    ] {
        assert_true(&contextual("foo", source, &files[..1]));
    }
    let fragment = module("use bar\nTrue");
    let Err(ContextError::Diagnostics(errors)) = check::check_context(
        Context::File {
            stem: "foo",
            fragment: &fragment,
        },
        &Declarations::new(),
        &files,
        Options::default(),
    ) else {
        panic!("foreign helper must not gain owner privacy")
    };
    assert!(errors.iter().any(|error| matches!(error,
        check::Error::FileResolve { stem, error }
            if stem == "bar" && matches!(error.reason,
                fipe::resolve::Reason::PrivateMember { .. }))));
    let foreign = vec![
        ("foo".into(), module(owner)),
        ("bar".into(), module("pub value = 0")),
    ];
    let fragment = module("use foo\nfoo.T { x: 7 }");
    let Err(ContextError::Diagnostics(errors)) = check::check_context(
        Context::File {
            stem: "bar",
            fragment: &fragment,
        },
        &Declarations::new(),
        &foreign,
        Options::default(),
    ) else {
        panic!("another owner must not gain private field access")
    };
    assert!(errors.iter().any(|error| matches!(error,
        check::Error::Resolve(error)
            if matches!(error.reason, fipe::resolve::Reason::PrivateField { .. }))));
}

#[test]
fn fragment_types_and_explicit_children_keep_separate_identities() {
    let files = files(&[
        (
            "foo",
            "pub type T { pub x: Integer }\nuse self.child as helper",
        ),
        ("foo.child", "pub value = 7"),
        ("child", "pub value = 99"),
    ]);
    assert_true(&contextual("foo", "use helper.value as x\nx == 7", &files));
    assert_true(&contextual(
        "foo",
        "use self.child\nchild.value == 7",
        &files,
    ));
    assert_true(&contextual(
        "foo",
        "type U { x: Integer }\n(U { x: 7 }).x == 7",
        &files,
    ));
    let source = "use foo\ntype U { x: Integer }\nx: foo.T = U { x: 7 }\nTrue";
    let Err(ContextError::Diagnostics(errors)) = check::check_context(
        Context::File {
            stem: "foo",
            fragment: &module(source),
        },
        &Declarations::new(),
        &files,
        Options::default(),
    ) else {
        panic!("fragment-local type must remain distinct")
    };
    assert!(errors.iter().any(|error| matches!(error,
        check::Error::Type(fipe::infer::Error { reason: fipe::infer::Reason::Mismatch {
            expected: fipe::types::Type::Named { name: expected, .. },
            actual: fipe::types::Type::Named { name: actual, .. }, .. }, .. })
        if expected.origin == Origin::File("foo".into()) && actual.origin == Origin::This)));
}

#[test]
fn entry_context_keeps_bindings_but_does_not_run_earlier_main_expressions() {
    let mut declarations = Declarations::new();
    declarations
        .module("effect", "##\n\n## Observe setup.\npub ping: Integer -> ()")
        .unwrap();
    let original = "use effect\neffect.ping 99\nseed = 7\n";
    let source = format!("{original}\nseed == 7\n");
    let context = check::check_context(
        Context::Entry {
            module: &module(&source),
            fragment_start: original.len() + 1,
            home: Some("entry"),
        },
        &declarations,
        &[],
        Options::default(),
    )
    .unwrap();
    assert_true(&context);
    let ordinary =
        check::check(&module(original), &declarations, &[], Options::default())
            .unwrap();
    let program = check::program(&ordinary);
    assert!(matches!(
        Machine::new(Some(1 << 20)).run(&program),
        Outcome::Request(Request::Call { .. })
    ));
}

#[test]
fn owner_initializes_once_even_for_constant_fragments_and_two_aliases() {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "effect",
            "##\n\n## Count module setup.\npub ping: Integer -> Integer",
        )
        .unwrap();
    let files = files(&[("foo", "use effect\npub seed = effect.ping 7")]);
    for source in ["True", "use foo as a\nuse foo as b\na.seed == b.seed"] {
        let context = check::check_context(
            Context::File {
                stem: "foo",
                fragment: &module(source),
            },
            &declarations,
            &files,
            Options::default(),
        )
        .unwrap();
        let program = check::program(&context.unit);
        let mut machine = Machine::new(Some(1 << 20));
        let Outcome::Request(Request::Call { arguments, .. }) =
            machine.run(&program)
        else {
            panic!("owner setup must run")
        };
        assert_eq!(arguments, [Value::Int(7)]);
        let Outcome::Done(Ok(value)) =
            machine.reply(&program, Reply::Value(Ok(Value::Int(7))))
        else {
            panic!("setup must run only once")
        };
        assert!(Prelude::new(&program.tables.borrow()).is_true(&value));
    }
}

#[test]
fn missing_owners_and_crossed_entry_boundaries_are_context_errors() {
    let fragment = module("True");
    assert!(
        matches!(check::check_context(Context::File { stem: "missing", fragment: &fragment },
        &Declarations::new(), &[], Options::default()), Err(ContextError::MissingOwner(stem)) if stem == "missing")
    );
    assert!(matches!(
        check::check_context(
            Context::Entry {
                module: &module("x = 1\nx == 1"),
                fragment_start: 2,
                home: None
            },
            &Declarations::new(),
            &[],
            Options::default()
        ),
        Err(ContextError::Boundary)
    ));
}

#[test]
fn context_errors_name_the_request_or_the_first_source_reason() {
    use fipe::error::{chk, res, Kind};
    let declarations = Declarations::new();
    let fragment = module("a = missing\nb = absent\nTrue");
    let files = files(&[("owner", "pub n = 1")]);
    let entry = module("n = 1\n\nTrue");
    for (context, expected) in [
        (
            Context::File {
                stem: "absent",
                fragment: &fragment,
            },
            &chk::MISSING_OWNER,
        ),
        (
            Context::Entry {
                module: &entry,
                fragment_start: 2,
                home: None,
            },
            &chk::FRAGMENT_BOUNDARY,
        ),
        (
            Context::File {
                stem: "owner",
                fragment: &fragment,
            },
            &res::UNKNOWN_NAME,
        ),
        (
            Context::Entry {
                module: &fragment,
                fragment_start: 0,
                home: None,
            },
            &res::UNKNOWN_NAME,
        ),
    ] {
        let error = check::check_context(
            context,
            &declarations,
            &files,
            Options::default(),
        )
        .unwrap_err();
        assert_eq!(error.entry(), Some(expected));
        assert_eq!(error.kind(), Some(expected.kind));
        if let ContextError::Diagnostics(errors) = error {
            assert_eq!(errors.len(), 2);
            assert!(errors
                .iter()
                .all(|error| error.entry() == &res::UNKNOWN_NAME));
        }
    }
    assert_eq!(ContextError::Boundary.kind(), Some(Kind::Usage));
    let empty = ContextError::Diagnostics(Vec::new());
    assert_eq!((empty.entry(), empty.kind()), (None, None));
}

#[test]
fn helper_runtime_and_compile_faults_keep_actual_foreign_source_spans() {
    let bar =
        "use foo\npub accept: foo.T -> Bool = t => t.x / (t.x - 7) == 0\n";
    let files = files(&[
        (
            "foo",
            "pub type T { pub x: Integer }\nmake = x => T { x: x }",
        ),
        ("bar", bar),
    ]);
    let context = contextual("foo", "use bar\nbar.accept (make 7)", &files);
    let program = check::program(&context.unit);
    let Outcome::Done(Err(fault)) = Machine::new(Some(1 << 20)).run(&program)
    else {
        panic!("expected foreign helper fault")
    };
    assert_eq!(context.origins[fault.namespace], Origin::File("bar".into()));
    assert_eq!(&bar[fault.span.start..fault.span.end], "(t.x - 7)");
    let source = "use bar\nCompile (bar.accept (make 7))";
    let Err(ContextError::Diagnostics(errors)) = check::check_context(
        Context::File {
            stem: "foo",
            fragment: &module(source),
        },
        &Declarations::new(),
        &files,
        Options::default(),
    ) else {
        panic!("expected foreign compile fault")
    };
    let [check::Error::Compile {
        origin,
        span,
        what,
        reason,
    }] = errors.as_slice()
    else {
        panic!("{errors:?}")
    };
    assert_eq!(*origin, Origin::File("bar".into()));
    assert_eq!(&bar[span.start..span.end], "(t.x - 7)");
    assert_eq!(*what, check::Evaluated::Demand);
    assert_eq!(*reason, fipe::value::Reason::DivideByZero);
}

#[test]
fn file_named_main_and_fragment_namespace_are_not_display_label_aliases() {
    let files = files(&[
        ("foo", "pub value = 7"),
        ("main", "pub fail: Integer -> Integer = n => n / (n - n)"),
    ]);
    let context = contextual("foo", "use main\nmain.fail 7", &files);
    let program = check::program(&context.unit);
    let Outcome::Done(Err(fault)) = Machine::new(Some(1 << 20)).run(&program)
    else {
        panic!("expected file fault")
    };
    assert_eq!(
        context.origins[fault.namespace],
        Origin::File("main".into())
    );
    let this = context
        .origins
        .iter()
        .position(|origin| *origin == Origin::This)
        .unwrap();
    assert_ne!(this, fault.namespace);
    let tables = context.unit.tables();
    assert_eq!(tables.namespaces[this], "main");
    assert_eq!(tables.namespaces[fault.namespace], "main");
}

#[test]
fn identical_owner_and_fragment_binding_spans_have_distinct_selected_origins() {
    let files = files(&[("foo", "pub value = 4")]);
    assert_true(&contextual(
        "foo",
        "pub value = 7\nuse foo as owner\nvalue == 7 && owner.value == 4",
        &files,
    ));
}

#[test]
fn entry_compile_spans_keep_original_utf8_and_crlf_offsets() {
    for newline in ["\n", "\r\n"] {
        let original =
            "label = \"λ😀\"\nzero = n => n - n\n".replace('\n', newline);
        let source =
            format!("{original}{newline}Compile (7 / (zero 7)){newline}");
        let Err(ContextError::Diagnostics(errors)) = check::check_context(
            Context::Entry {
                module: &module(&source),
                fragment_start: original.len() + newline.len(),
                home: None,
            },
            &Declarations::new(),
            &[],
            Options::default(),
        ) else {
            panic!("expected explicit compile demand fault")
        };
        let [check::Error::Compile { origin, span, .. }] = errors.as_slice()
        else {
            panic!("{errors:?}")
        };
        assert_eq!(*origin, Origin::This);
        assert_eq!(&source[span.start..span.end], "(zero 7)");
        assert_eq!(span.start, source.find("(zero 7)").unwrap());
    }
}

#[test]
fn file_prelude_keeps_native_execution_and_bool_identity_in_both_orders() {
    for stem in ["prelude", "foo"] {
        let files = files(&[(stem, "pub type Bool { True, False }")]);
        for native_first in [true, false] {
            let tuple = if native_first {
                "(1 == 1, p.True)"
            } else {
                "(p.True, 1 == 1)"
            };
            let context =
                contextual(stem, &format!("use {stem} as p\n{tuple}"), &files);
            let tables = context.unit.tables();
            let native_namespace = context
                .origins
                .iter()
                .position(|origin| *origin == Origin::Prelude)
                .unwrap();
            assert_eq!(tables.prelude_namespace, Some(native_namespace));
            let native = tables
                .meanings
                .iter()
                .position(|meaning| {
                    meaning.namespace == native_namespace
                        && meaning.label == "Bool"
                })
                .unwrap();
            let own = tables
                .meanings
                .iter()
                .position(|meaning| {
                    context.origins[meaning.namespace]
                        == Origin::File(stem.into())
                        && meaning.label == "Bool"
                })
                .unwrap();
            assert_ne!(native, own);
            drop(tables);
            let program = check::program(&context.unit);
            let Outcome::Done(Ok(Value::Tuple(values))) =
                Machine::new(Some(1 << 20)).run(&program)
            else {
                panic!("pure native computation must complete")
            };
            let [Value::Record(first), Value::Record(second)] =
                values.as_slice()
            else {
                panic!("two bool records")
            };
            let (real, user) = if native_first {
                (first, second)
            } else {
                (second, first)
            };
            assert_eq!((real.meaning, real.constructor), (native, 0));
            assert_eq!((user.meaning, user.constructor), (own, 0));
            let prelude = Prelude::new(&program.tables.borrow());
            assert!(prelude.is_true(&Value::Record(real.clone())));
            assert!(!prelude.is_true(&Value::Record(user.clone())));
        }
        for source in [
            "fake = True\nif 1 == 1 { fake } else { False }",
            "fake = True\nCompile (1 + 2)",
        ] {
            let context = contextual(stem, source, &files);
            assert!(matches!(
                Machine::new(Some(1 << 20)).run(&check::program(&context.unit)),
                Outcome::Done(Ok(_))
            ));
        }
        let context = contextual(stem, "True", &files);
        assert!(!context.origins.contains(&Origin::Prelude));
        assert_eq!(context.unit.tables().prelude_namespace, None);
        let program = check::program(&context.unit);
        let Outcome::Done(Ok(value)) =
            Machine::new(Some(1 << 20)).run(&program)
        else {
            panic!("ordinary user True")
        };
        assert!(!Prelude::new(&program.tables.borrow()).is_true(&value));
    }
}

fn library() -> fipe::library::Prepared {
    fipe::library::prepare_bound(
        fipe::library::SOURCES,
        &["std"],
        &Declarations::new(),
        fipe::library::Limits {
            modules: 9,
            source_bytes: usize::MAX,
        },
        &[],
    )
    .unwrap()
}

/// The refusal of a file that would shadow the prepared `std.path`.
fn shadowed(errors: &[check::Error]) -> bool {
    matches!(
        errors,
        [check::Error::FileResolve { stem, error }]
            if stem == "std.path"
                && error.span == fipe::token::Span::default()
                && matches!(
                    error.reason,
                    fipe::resolve::Reason::Duplicate { .. }
                )
    )
}

#[test]
fn prepared_checks_compose_program_files_after_the_library() {
    let prepared = library();
    let program = files(&[
        ("helper", "pub text = \"a/b\""),
        ("lib", "use std.path\nuse helper\nparts = path.parse helper.text | { Ok p => path.components p, Err _ => [] }"),
    ]);
    let main = module("use std.path\nuse helper\npath.parse helper.text | { Ok p => (path.text p) == \"a/b\", Err _ => False }");
    let unit = check::check_prepared_files_at(
        &main,
        &prepared,
        &program,
        Options::default(),
        None,
    )
    .unwrap();
    assert_true(&ContextUnit {
        unit,
        origins: Vec::new(),
    });
    let fragment = module("parts == [\"a\", \"b\"]");
    let checked = check::check_context_prepared(
        Context::File {
            stem: "lib",
            fragment: &fragment,
        },
        &prepared,
        &program,
        Options::default(),
    )
    .unwrap();
    assert_true(&checked);
    // Without the program's files the owner is missing, as before.
    assert_eq!(
        check::check_context_prepared(
            Context::File {
                stem: "lib",
                fragment: &fragment,
            },
            &prepared,
            &[],
            Options::default(),
        )
        .unwrap_err(),
        ContextError::MissingOwner("lib".into())
    );
}

#[test]
fn prepared_checks_refuse_a_file_that_names_a_prepared_source() {
    let prepared = library();
    let shadow = files(&[("std.path", "pub x = 1")]);
    let main = module("use std.path\n1");
    let errors = check::check_prepared_files_at(
        &main,
        &prepared,
        &shadow,
        Options::default(),
        None,
    )
    .unwrap_err();
    assert!(shadowed(&errors), "{errors:?}");
    let entry = module("use std.path\n\n1");
    for context in [
        Context::File {
            stem: "std.path",
            fragment: &main,
        },
        Context::Entry {
            module: &entry,
            fragment_start: 14,
            home: None,
        },
    ] {
        match check::check_context_prepared(
            context,
            &prepared,
            &shadow,
            Options::default(),
        ) {
            Err(ContextError::Diagnostics(errors)) => {
                assert!(shadowed(&errors), "{errors:?}");
            }
            other => panic!("{other:?}"),
        }
    }
}
