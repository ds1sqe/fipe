//! Meanings read from types: outcome and `Bool` indices, field types
//! under an outcome's arguments.
use crate::hir;

/// The meaning index of an outcome or `Bool` type, through a fixed
/// session slot.
pub(super) fn meaning_of(tables: &hir::Tables, ty: &hir::Type) -> usize {
    match ty {
        hir::Type::Meaning { index, .. } => *index,
        hir::Type::Session(slot) => meaning_of(
            tables,
            tables.session_meanings[*slot]
                .as_ref()
                .expect("a switched session meaning is fixed"),
        ),
        other => unreachable!("a meaning of {other:?}"),
    }
}

/// `Bool`'s `True` and `False` constructors.
pub(super) fn bool_cases(
    tables: &hir::Tables,
    ty: &hir::Type,
) -> (usize, usize) {
    let constructors = &tables.meanings[meaning_of(tables, ty)].constructors;
    let position = |label: &str| {
        constructors
            .iter()
            .position(|constructor| constructor.label == label)
            .expect("Bool's constructors")
    };
    (position("True"), position("False"))
}

/// An outcome's good and bad constructors, by label: `Just`, `Ok` and
/// `Right` are good; `Either` declares its bad side, `Left`, first.
pub(super) fn sides(tables: &hir::Tables, ty: &hir::Type) -> (usize, usize) {
    let constructors = &tables.meanings[meaning_of(tables, ty)].constructors;
    let position = |labels: [&str; 3]| {
        constructors
            .iter()
            .position(|constructor| labels.contains(&&*constructor.label))
            .expect("an outcome's sides")
    };
    (
        position(["Just", "Ok", "Right"]),
        position(["Nothing", "Err", "Left"]),
    )
}
