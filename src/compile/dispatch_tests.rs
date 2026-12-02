use crate::{
    hir,
    mir::dispatch::{select, select_by_head},
};

#[test]
fn session_default_precedence_is_shared_by_both_compiler_selectors() {
    use crate::{decl::Declarations, embed::Outcome, session::Session};

    let mut session = Session::new(Declarations::new());
    let mut checks = 0;
    for entry in [
        "type Leaf: Default { n: Integer = 5 }",
        "item = Leaf 13\nb = Bool.default",
        "(item.default).n",
        "impl Leaf: Default { default = Leaf 73 }",
    ] {
        let Outcome::Done(report) = session.line(entry) else {
            panic!("no files")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let unit = report.unit.unwrap();
        let tables = unit.tables();
        let Some((member, rows)) = tables
            .dispatch
            .iter()
            .enumerate()
            .find(|(_, member)| member.label == "default")
        else {
            continue;
        };
        let generated = rows.rows.iter().position(|row| match row.target {
            hir::Implementation::Definition { index, .. } => {
                tables.definitions[index].derived_default
            }
            _ => false,
        });
        let Some(generated) = generated else { continue };
        let receiver = &rows.rows[generated].receiver;
        let hir::Type::Meaning { index: meaning, .. } = receiver else {
            panic!("Leaf receiver")
        };
        let expected = if entry.starts_with("impl") {
            rows.rows
                .iter()
                .position(|row| {
                    row.receiver == *receiver
                        && match row.target {
                            hir::Implementation::Definition {
                                index, ..
                            } => !tables.definitions[index].derived_default,
                            _ => false,
                        }
                })
                .unwrap()
        } else {
            generated
        };
        assert_eq!(
            select(&tables, member, receiver, None).unwrap().row,
            expected
        );
        assert_eq!(
            select_by_head(&tables, member, *meaning).unwrap().row,
            expected
        );
        checks += 1;
    }
    assert_eq!(checks, 2, "both generated and written stages were checked");
}
