//! A compiled-in library is not checked source by source: the check of a
//! script covers each source the script reaches, so a wrong one gives a
//! diagnostic and no code.
use super::*;
use crate::library::{self, Binding, Source};
use crate::{check, decl::Declarations};
use alloc::{format, vec};

/// A library of five sources, `house.wrong` with the text given.
const fn sources(wrong: &'static str) -> [Source<'static>; 5] {
    const fn source(
        name: &'static str,
        text: &'static str,
        dependencies: &'static [&'static str],
    ) -> Source<'static> {
        Source {
            name,
            text,
            dependencies,
        }
    }
    [
        source("lib", "pub n = 1", &[]),
        source("house.wrong", wrong, &[]),
        // Uses only the right member of the wrong source.
        source(
            "house",
            "pub use self.wrong\npub n = wrong.right",
            &["house.wrong"],
        ),
        // Uses nothing of the source it imports.
        source("far", "use house\npub n = 3", &["house"]),
        // Reaches the wrong source by the name of a binding.
        source("bound", "use leaf\npub n = 4", &["house.wrong"]),
    ]
}
/// A source with an unknown name, one with a wrong type, and one whose
/// literal the compile phase refuses.
const WRONG: [&[Source<'static>]; 3] = [
    &sources("pub right = 1\npub n = missing"),
    &sources("pub right = 1\npub n = 1 + \"a\""),
    &sources("pub right = 1\npub n: Integer = \"a\""),
];
const ROOTS: &[&str] = &["lib", "far", "bound"];
const BINDINGS: &[Binding<'static>] = &[Binding {
    owner: "bound",
    local: "leaf",
    target: "house.wrong",
}];
const LIMITS: library::Limits = library::Limits {
    modules: 5,
    source_bytes: usize::MAX,
};

fn checked(
    sources: &'static [Source<'static>],
    source: &str,
    files: Vec<(String, String)>,
) -> CheckedReport {
    let prepared = library::prepare_compiled(
        sources,
        ROOTS,
        &Declarations::new(),
        LIMITS,
        BINDINGS,
    )
    .unwrap();
    Executable::check_prepared_script(
        source,
        "main",
        files,
        &prepared,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

#[test]
fn a_script_that_reaches_a_wrong_source_gets_its_diagnostic_and_no_code() {
    let mut kinds = vec![];
    for sources in WRONG {
        // The text and the place that the check of each source alone reports.
        let Err(library::Error::Check { name, errors }) =
            library::prepare_bound(
                sources,
                ROOTS,
                &Declarations::new(),
                LIMITS,
                BINDINGS,
            )
        else {
            panic!("the full check finds the wrong source");
        };
        assert_eq!((name.as_str(), errors.len()), ("house.wrong", 1));
        let expected = format!("{errors:?}");
        kinds.push(core::mem::discriminant(&errors[0]));
        let helper = |text: &str| vec![("helper".into(), text.into())];
        for (source, files) in [
            ("use house.wrong\nwrong.n", vec![]),
            ("use house.wrong\nwrong.right", vec![]),
            ("use house\nhouse.n", vec![]),
            ("use far\nfar.n", vec![]),
            ("use far\n1", vec![]),
            ("use bound\nbound.n", vec![]),
            ("use helper\n1", helper("use far\npub n = 5")),
        ] {
            let report = checked(sources, source, files);
            assert_eq!(
                format!("{:?}", report.diagnostics()),
                expected,
                "{source}"
            );
            assert!(report.executable().is_none(), "{source}");
        }
    }
    kinds.dedup();
    assert_eq!(kinds.len(), 3, "three kinds of error");
}

#[test]
fn a_script_that_does_not_reach_a_wrong_source_holds_no_code_of_it() {
    for source in ["1", "use lib\nlib.n"] {
        let report = checked(WRONG[1], source, vec![]);
        assert!(report.diagnostics().is_empty(), "{source}");
        let code = report.into_executable().unwrap();
        let tables = code.0.program.tables.borrow();
        assert!(
            !tables.namespaces.iter().any(|name| name == "house.wrong"),
            "{source}: {:?}",
            tables.namespaces
        );
    }
}
