//! Shared session checks for named limits and byte places using the host fixture.

use fipe::token::Magnitude;

#[path = "limits/narrowing.rs"]
mod narrowing;

fn line(
    session: &mut fipe::session::Session,
    text: &str,
) -> fipe::session::Report {
    match session.line(text) {
        fipe::embed::Outcome::Done(report) => report,
        other @ fipe::embed::Outcome::Request(_) => panic!("{other:?}"),
    }
}

#[test]
fn bytes_and_shown_text_enter_a_byte_place_whole() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations
        .commands(include_str!("fixtures/host/commands.fipe"))
        .unwrap();
    for strict in [false, true] {
        let mut session = fipe::session::Session::new(declarations.clone());
        session.strict(strict);
        for text in [
            "put out \"abc\"",
            "x: Vec<U8> = \"abc\"",
            "s = \"abc\"",
            "s | put out",
            "n = 5",
            "put out n",
            "rb: Vec<U8> = b\"\\xC3\\xA9\"",
            "sv: Vec<U8> = x",
            "put out (1, 2)",
        ] {
            let report = line(&mut session, text);
            assert_eq!(
                report.diagnostics,
                [],
                "{text} strict={strict}: {:?}",
                report.diagnostics
            );
            assert_eq!(report.checks, [], "{text}: {:?}", report.checks);
        }
    }
    // A limit on the bytes themselves is still entered or decided.
    let mut session = fipe::session::Session::new(declarations);
    let short = line(&mut session, "type Short: Vec<U8> where self.len < 3");
    assert_eq!(short.diagnostics, []);
    assert_ne!(line(&mut session, "t: Short = \"abcdef\"").diagnostics, []);
    assert_ne!(line(&mut session, "u: Short = b\"abcd\"").diagnostics, []);
    let open = line(&mut session, "f = n => { v: Short = show n }");
    assert_eq!(open.diagnostics, [], "{:?}", open.diagnostics);
    assert_eq!(open.checks.len(), 1, "{:?}", open.checks);
    assert_eq!(open.checks[0].name, "Short");
}

#[path = "limits/arithmetic.rs"]
mod arithmetic;
#[path = "limits/containers.rs"]
mod containers;
#[path = "limits/gates.rs"]
mod gates;
#[path = "limits/holding.rs"]
mod holding;
#[path = "limits/purity.rs"]
mod purity;
#[path = "limits/records.rs"]
mod records;
#[path = "limits/strict.rs"]
mod strict;
#[path = "limits/timing.rs"]
mod timing;
#[path = "limits/written.rs"]
mod written;
