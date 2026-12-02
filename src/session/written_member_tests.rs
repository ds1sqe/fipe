use super::*;
use crate::admission::RunLimits;
use crate::meter::RunMeter;
use alloc::rc::Rc;

fn unit(session: &mut Session, text: &str) -> crate::hir::Unit {
    let Outcome::Done(report) = session.line(text) else {
        panic!("no files")
    };
    assert!(
        report.diagnostics.is_empty(),
        "{text}: {:?}",
        report.diagnostics
    );
    report.unit.unwrap()
}

#[test]
fn every_definition_row_is_delivered_by_both_compilers() {
    for (declaration, stored, implementation, label) in [
            ("type P: Default { n: Integer = 5 }", "g = u => (P 1).default", "impl P: Default { default = P 7 }", "default"),
            ("type P: Show { n: Integer }", "g = u => (P 1).show", "impl P: Show { show = self => \"p\" }", "show"),
            ("type P: Eq { n: Integer }", "g = u => (P 1) == (P 2)", "impl P: Eq { eq = self other => True }", "eq"),
            ("type P: Ord { n: Integer }", "g = u => (P 1).cmp (P 2)", "impl P: Ord { cmp = self other => Equal }", "cmp"),
            ("type P: Read { n: Integer }", "g: Read a => String -> Result<a, ParseError> = s => read s", "impl P: Read { read = s => Ok (P 7) }", "read"),
            ("type P: Len { n: Integer }", "g: Len a => a -> Natural = x => len x", "impl P: Len { len = self => 7 }", "len"),
            ("type P: Add { n: Integer }", "g: Add a => a -> a -> a = x y => x + y", "impl P: Add { add = self other => P (self.n + other.n) }", "add"),
            ("type P: Add & Zero { n: Integer }\nimpl P: Add { add = self other => P (self.n + other.n) }", "g: Add a, Zero a => Vec<a> -> a = xs => sum xs", "impl P: Zero { zero = P 0 }", "zero"),
            ("type Get where self.get: Integer\ntype P: Get { n: Integer }", "g: Get a => a -> Integer = x => x.get", "impl P: Get { get = self => self.n }", "get"),
        ] {
            let mut session = Session::new(Declarations::new());
            unit(&mut session, declaration);
            unit(&mut session, stored);
            let delivered = unit(&mut session, implementation);
            let tables = delivered.tables();
            let member = tables.dispatch.iter().find(|member| member.label == label).unwrap();
            let row = member.rows.iter().rev().find(|row| {
                matches!(&row.receiver, crate::hir::Type::Meaning { index, .. }
                    if tables.meanings[*index].label == "P")
            }).expect("P receiver");
            let crate::hir::Implementation::Definition { index, .. } = &row.target else {
                panic!("written definition for {label}")
            };
            assert!(delivered.written_members.as_ref().unwrap().contains(index), "{label}: {:?}", delivered.written_members);
            let ordinary = crate::check::program(&delivered);
            let checked = crate::compile::admission::compile(&delivered, Rc::new(RunMeter::new(RunLimits::default())), crate::capture::requirements).unwrap();
            for program in [&ordinary, &checked.program] {
                assert!(program.definitions[*index].is_some() || program.globals[*index].is_some(), "{label}");
            }
        }
}

#[test]
fn scripts_and_following_lines_have_no_written_delivery() {
    let text = "type P: Show { n: Integer }\nimpl P: Show { show = self => \"p\" }\n(P 1).show";
    let module = crate::parse::parse(crate::lex::lex(text)).unwrap();
    let script = crate::check::check(
        &module,
        &Declarations::new(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    assert!(script.written_members.is_none());
    let mut session = Session::new(Declarations::new());
    unit(&mut session, "type P: Show { n: Integer }");
    unit(&mut session, "g = u => (P 1).show");
    assert!(unit(&mut session, "impl P: Show { show = self => \"p\" }")
        .written_members
        .is_some());
    assert!(unit(&mut session, "0").written_members.is_none());
    let Outcome::Done(report) =
        session.line("impl P: Show { show = self => 1 }")
    else {
        panic!("no files")
    };
    assert!(!report.diagnostics.is_empty());
    assert!(unit(&mut session, "0").written_members.is_none());
}
