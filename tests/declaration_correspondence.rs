//! Shared checks for correspondence between catalogs and source declarations.

mod common;

use common::host::header as host;
use fipe::{
    admit::{Bound, CheckedDeclarations, Error, Limits},
    decl::Declarations,
    lex::lex,
    parse::parse,
    types::{Type, Var},
};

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
        Err(Error::IncompatibleDeclaration { .. } | Error::MissingMember { .. })
    ));
}

#[path = "declaration_correspondence/budgets.rs"]
mod budgets;
#[path = "declaration_correspondence/catalog.rs"]
mod catalog;
#[path = "declaration_correspondence/coherence.rs"]
mod coherence;
#[path = "declaration_correspondence/defaults.rs"]
mod defaults;
#[path = "declaration_correspondence/helpers.rs"]
mod helpers;
#[path = "declaration_correspondence/public.rs"]
mod public;
