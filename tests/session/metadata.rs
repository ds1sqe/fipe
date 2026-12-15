//! Session meanings and dispatch rows after accepted lines and queries.

use super::*;

#[test]
fn weak_meaning_metadata_keeps_the_session_slot() {
    let mut session = Session::new(host());
    let first = done(session.line("[empty] = [[]]"));
    assert_eq!(first.diagnostics, []);
    let first = first.typed.unwrap();
    assert_eq!(
        first
            .session_variables
            .values()
            .copied()
            .collect::<Vec<_>>(),
        [0]
    );
    let second = done(session.line("empty"));
    assert_eq!(second.diagnostics, []);
    let second = second.typed.unwrap();
    // The earlier weak variable keeps its number; only a new one is listed.
    assert!(second.session_variables.is_empty());
    let unit = ok(&mut session, "fixed: [Integer; 0] = empty")
        .unit
        .unwrap();
    assert!(unit.tables().session_meanings[0].is_some());
}

#[test]
fn later_lines_record_receivers_for_earlier_generic_members() {
    let mut session = Session::new(Declarations::new());
    ok(&mut session, "inc = n => n + 1");
    let report = ok(&mut session, "inc 2.0");
    let typed = report.typed.unwrap();
    let dispatch = typed.dispatch.iter().find(|d| d.name == "add").unwrap();
    assert!(dispatch
        .rows
        .iter()
        .any(|row| row.receiver.to_string() == "F64"));
}

#[test]
fn indexed_session_meanings_follow_accept_and_query() {
    let mut session = Session::new(host());
    let unit = ok(&mut session, "[empty] = [[]]").unit.unwrap();
    assert_eq!(unit.tables().session_meanings, [None]);
    let nodes = unit.tables().nodes.len();
    let queried = done(session.query("fixed: [Integer; 0] = empty"));
    assert_eq!(queried.diagnostics, []);
    assert_eq!(unit.tables().session_meanings, [None]);
    assert_eq!(unit.tables().nodes.len(), nodes);
    let next = ok(&mut session, "fixed: [Integer; 0] = empty")
        .unit
        .unwrap();
    assert_eq!(unit.tables().nodes.len(), next.tables().nodes.len());
    let tables = unit.tables();
    let Some(fipe::hir::Type::Meaning { index, .. }) =
        &tables.session_meanings[0]
    else {
        panic!("fixed meaning")
    };
    assert_eq!(tables.meanings[*index].label, "Integer");
}

#[test]
fn indexed_dispatch_rows_follow_accepted_lines_not_queries() {
    let mut session = Session::new(Declarations::new());
    let unit = ok(&mut session, "inc = n => n + 1").unit.unwrap();
    let before: Vec<_> = unit
        .tables()
        .dispatch
        .iter()
        .map(|d| d.rows.clone())
        .collect();
    assert_eq!(done(session.query("inc 2.0")).diagnostics, []);
    for (dispatch, rows) in unit.tables().dispatch.iter().zip(&before) {
        assert_eq!(&dispatch.rows, rows);
    }
    ok(&mut session, "inc 2.0");
    assert_ne!(
        unit.tables()
            .dispatch
            .iter()
            .map(|d| d.rows.clone())
            .collect::<Vec<_>>(),
        before
    );
}
