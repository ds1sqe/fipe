use super::*;
use crate::check;
use crate::session::Session;
use crate::{
    admit::{Charges, RunLimits},
    capture::requirements,
    compile::admission::compile,
    embed::Outcome,
};
use core::fmt::Write as _;

#[test]
fn original_selected_contract_capture_keeps_exact_quotas_and_source_tables() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub type Probe where self.inspect: Integer\npub type resource Rd<T>\npub open: Rd<Integer>\nimpl Rd<a>: Probe { inspect: (self: Self) -> Integer }").unwrap();
    let module = crate::parse::parse(crate::lex::lex(
        "g: host.Probe -> Integer = x => x.inspect\ng host.open",
    ))
    .unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let ordinary = crate::check::program(&unit);
    let before = alloc::format!(
        "{:?}",
        crate::typed::contract::host::HostTables::read(
            &unit.tables.borrow().host
        )
        .uses
    );
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let checked = compile(&unit, Rc::clone(&meter), requirements).unwrap();
    let expected = alloc::format!("{:?}", ordinary.host_contracts);
    assert_eq!(
        alloc::format!("{:?}", checked.program.host_contracts),
        expected
    );
    assert!(!(checked.program.host_contracts.as_deref().unwrap()
        as &dyn core::any::Any)
        .downcast_ref::<crate::capture::Requirements>()
        .unwrap()
        .rows()
        .is_empty());
    let Charges {
        nodes,
        edges,
        members,
        work,
    } = meter.charges();
    let exact = RunLimits {
        nodes,
        edges,
        members,
        work,
    };
    assert!(compile(&unit, Rc::new(RunMeter::new(exact)), requirements).is_ok());
    for (limits, bound) in [
        (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
        (
            RunLimits {
                nodes: nodes - 1,
                ..exact
            },
            RunBound::Nodes,
        ),
        (RunLimits { edges: 0, ..exact }, RunBound::Edges),
        (
            RunLimits {
                edges: edges - 1,
                ..exact
            },
            RunBound::Edges,
        ),
        (RunLimits { work: 0, ..exact }, RunBound::Work),
        (
            RunLimits {
                work: work - 1,
                ..exact
            },
            RunBound::Work,
        ),
    ] {
        assert!(
            matches!(compile(&unit, Rc::new(RunMeter::new(limits)), requirements), Err(actual) if actual == bound)
        );
        assert_eq!(
            alloc::format!(
                "{:?}",
                crate::typed::contract::host::HostTables::read(
                    &unit.tables.borrow().host
                )
                .uses
            ),
            before
        );
    }
    let healthy = compile(
        &unit,
        Rc::new(RunMeter::new(RunLimits::default())),
        requirements,
    )
    .unwrap();
    assert_eq!(
        alloc::format!("{:?}", healthy.program.host_contracts),
        expected
    );
}

#[test]
fn genuine_unused_session_rows_cost_scan_work_without_becoming_requirements() {
    let mut declarations = crate::decl::Declarations::new();
    let mut host = String::new();
    let mut source = String::from("(");
    for n in 0..32 {
        let _ = write!(host, "pub type resource Rd{n}<T>\npub first{n}: Rd{n}<()>\nimpl Rd{n}<a>: Show {{ show: (self: Self) -> String }}\n");
        let _ = write!(source, "show [host.first{n}],");
    }
    source.push(')');
    declarations.module("host", &host).unwrap();
    let mut session = Session::new(declarations);
    let Outcome::Done(first) = session.line(&source) else {
        panic!("source request")
    };
    assert!(first.diagnostics.is_empty(), "{:?}", first.diagnostics);
    let Outcome::Done(pure) = session.line("42") else {
        panic!("source request")
    };
    assert!(pure.diagnostics.is_empty());
    let tables = pure.unit.as_ref().unwrap().tables();
    let rows = crate::typed::contract::host::HostTables::read(&tables.host)
        .rows
        .len();
    assert!(rows >= 32, "genuine source must retain unused rows");
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let empty =
        crate::capture::Requirements::capture(&tables, &[], Some(&meter))
            .unwrap();
    assert!(empty.sources().is_empty() && empty.rows().is_empty());
    let work = meter.charges().work;
    assert!(work >= rows as u64);
    for limit in [0, work - 1] {
        let meter = Rc::new(RunMeter::new(RunLimits {
            work: limit,
            ..RunLimits::default()
        }));
        assert!(matches!(
            crate::capture::Requirements::capture(&tables, &[], Some(&meter)),
            Err(RunBound::Work)
        ));
        assert_eq!(
            crate::typed::contract::host::HostTables::read(&tables.host)
                .rows
                .len(),
            rows
        );
    }
    let meter = Rc::new(RunMeter::new(RunLimits {
        work,
        ..RunLimits::default()
    }));
    let healthy =
        crate::capture::Requirements::capture(&tables, &[], Some(&meter))
            .unwrap();
    assert!(healthy.sources().is_empty() && healthy.rows().is_empty());
}
