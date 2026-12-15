//! Shared resolution helpers and end-to-end checks of example programs.

mod common;

use common::{host::host, pipeline::module};
use fipe::{
    ast::{Entry, ExprKind, Module},
    decl::Declarations,
    lex::lex,
    parse::parse,
    resolve::{resolve, Error, Origin, Reason, Resolved, Target, Unchecked},
    token::{Source, Span},
};

fn ok(text: &str) -> (Module, Resolved) {
    let parsed = module(text);
    let resolved = resolve(&parsed, &host(), &[]).unwrap_or_else(|errors| {
        let located: Vec<_> = errors
            .iter()
            .map(|e| (&e.reason, Source::new(text).slice(e.span)))
            .collect();
        panic!("{text:?}: {located:?}")
    });
    (parsed, resolved)
}

fn errors(text: &str) -> Vec<(Reason, Option<&str>)> {
    let parsed = module(text);
    let errors: Vec<Error> = resolve(&parsed, &host(), &[]).expect_err(text);
    errors
        .into_iter()
        .map(|e| (e.reason, Source::new(text).slice(e.span)))
        .collect()
}

/// The target of the first name expression spelled `spelling`.
fn target<'a>(
    text: &str,
    parsed: &Module,
    resolved: &'a Resolved,
    spelling: &str,
) -> &'a Target {
    let source = Source::new(text);
    resolved
        .expressions()
        .find(|(id, _)| {
            let expr = parsed.expr(*id).unwrap();
            matches!(expr.kind, ExprKind::Name(_) | ExprKind::Instance { .. })
                && source.slice(expr.span) == Some(spelling)
        })
        .map_or_else(|| panic!("no name {spelling}"), |(_, target)| target)
}

fn value(origin: Origin, name: &str) -> Target {
    Target::Value {
        origin,
        name: name.into(),
    }
}

/// Every example, parsed, keyed by stem: the module tree `use` reads.
fn examples() -> Vec<(String, Module)> {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("Documentation/examples");
    let mut paths: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "fipe"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let stem = path.file_stem().unwrap().to_str().unwrap().to_string();
            (stem, module(&std::fs::read_to_string(&path).unwrap()))
        })
        .collect()
}

fn example(stem: &str) -> (String, Module, Resolved) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("Documentation/examples")
        .join(format!("{stem}.fipe"));
    let text = std::fs::read_to_string(path).unwrap();
    let parsed = module(&text);
    let resolved =
        resolve(&parsed, &host(), &examples()).unwrap_or_else(|errors| {
            let located: Vec<_> = errors
                .iter()
                .map(|e| {
                    (
                        &e.reason,
                        Source::new(&text).line_col(e.span.start),
                        Source::new(&text).slice(e.span),
                    )
                })
                .collect();
            panic!("{stem}: {located:?}")
        });
    (text, parsed, resolved)
}

#[test]
fn every_example_resolves() {
    let files = examples();
    assert!(files.len() >= 6);
    for (stem, _) in &files {
        example(stem);
    }
}

#[test]
fn the_first_two_examples_resolve() {
    for path in ["01-files", "02-outcomes"] {
        let (text, parsed, resolved) = example(path);
        assert!(resolved.exports.is_empty(), "{path}");
        if path == "01-files" {
            assert_eq!(
                target(&text, &parsed, &resolved, "ls"),
                &value(Origin::Commands, "ls")
            );
            assert_eq!(
                target(&text, &parsed, &resolved, "filter"),
                &value(Origin::Prelude, "filter")
            );
            assert_eq!(
                target(&text, &parsed, &resolved, "map"),
                &value(Origin::Prelude, "map")
            );
            // A binding above its use, at its site.
            assert!(matches!(
                target(&text, &parsed, &resolved, "older"),
                Target::Local { .. }
            ));
            let Target::Members { head, members } =
                target(&text, &parsed, &resolved, "e.size")
            else {
                panic!()
            };
            assert!(matches!(**head, Target::Local { .. }));
            assert_eq!(members, &["size"]);
        } else {
            assert!(matches!(
                target(&text, &parsed, &resolved, "Ok"),
                Target::Constructor {
                    origin: Origin::Prelude,
                    ..
                }
            ));
            assert_eq!(
                target(&text, &parsed, &resolved, "read<U16>"),
                &value(Origin::Prelude, "read")
            );
        }
    }
}

/// The reasons and spellings of `resolve` over `text` with `files`.
fn unit_errors(
    text: &str,
    files: &[(&str, &str)],
) -> Vec<(Reason, Option<String>)> {
    let files: Vec<_> = files
        .iter()
        .map(|(stem, text)| ((*stem).to_string(), module(text)))
        .collect();
    resolve(&module(text), &host(), &files).map_or_else(
        |errors| {
            errors
                .into_iter()
                .map(|e| {
                    let spelled = Source::new(text).slice(e.span);
                    (e.reason, spelled.map(str::to_string))
                })
                .collect()
        },
        |_| Vec::new(),
    )
}

#[path = "resolve/bindings.rs"]
mod bindings;
#[path = "resolve/diagnostics.rs"]
mod diagnostics;
#[path = "resolve/exports.rs"]
mod exports;
#[path = "resolve/members.rs"]
mod members;
#[path = "resolve/modules.rs"]
mod modules;
