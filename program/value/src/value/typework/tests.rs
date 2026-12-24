use super::{Reason, Work};

#[test]
fn resource_work_failure_exhausts_only_the_finite_remainder() {
    let work = Work::new(Some(7));
    assert!(work.pay(3).is_ok());
    assert!(matches!(work.pay(8), Err(Reason::Budget)));
    assert_eq!(work.spent(), 7);
    assert_eq!(work.left.get(), Some(0));
    assert!(matches!(work.pay(1), Err(Reason::Budget)));
    assert_eq!(work.spent(), 7);
    let unlimited = Work::new(None);
    assert!(unlimited.pay(8).is_ok());
    assert_eq!(unlimited.spent(), 8);
}

/// A copy of a type without arguments under each limit: which bound refuses
/// it, then the nodes, edges and work charged by then, and the fuel spent.
/// The rows are those of a copy made through the work lists.
#[test]
fn a_type_without_arguments_is_charged_in_this_order() {
    use crate::hir::{Tables, Type};
    use crate::meter::{RunLimits, RunMeter};
    use alloc::{format, rc::Rc, string::String, vec::Vec};

    let copy = |limits, meter: bool, fuel, refuse: bool| {
        let run = Rc::new(RunMeter::new(limits));
        let work = if meter {
            Work::bounded_with_left(Rc::clone(&run), fuel)
        } else {
            Work::new(fuel)
        };
        let of = |index| Type::Meaning {
            index,
            arguments: Vec::new(),
        };
        let mut map = |index| {
            if refuse {
                Err(Reason::Cast)
            } else {
                Ok(index + 4)
            }
        };
        let tables = Tables::default();
        let copied =
            super::materialize(&of(3), &[], &[], &tables, &work, &mut map);
        let result = match copied {
            Ok(copied) => {
                assert_eq!(copied.0, [of(7)]);
                String::from("copied")
            }
            Err(reason) => format!("{reason:?} {:?}", run.exhausted()),
        };
        let used = run.charges();
        assert_eq!(used.members, 0);
        let (nodes, edges) = (used.nodes, used.edges);
        format!("{result}: {nodes} {edges} {}, {}", used.work, work.spent())
    };
    let all = RunLimits::default();
    for (nodes, expected) in
        [(0, "Budget Some(Nodes): 0 1 2, 1"), (1, "copied: 1 2 5, 2")]
    {
        let limits = RunLimits { nodes, ..all };
        assert_eq!(copy(limits, true, None, false), expected, "{limits:?}");
    }
    for (edges, expected) in [
        (0, "Budget Some(Edges): 0 0 0, 0"),
        (1, "Budget Some(Edges): 1 1 3, 1"),
        (2, "copied: 1 2 5, 2"),
    ] {
        let limits = RunLimits { edges, ..all };
        assert_eq!(copy(limits, true, None, false), expected, "{limits:?}");
    }
    for (work, expected) in [
        (0, "Budget Some(Work): 0 0 0, 0"),
        (1, "Budget Some(Work): 0 1 1, 0"),
        (2, "Budget Some(Work): 0 1 2, 1"),
        (3, "Budget Some(Work): 1 1 3, 1"),
        (4, "Budget Some(Work): 1 2 4, 1"),
        (5, "copied: 1 2 5, 2"),
    ] {
        let limits = RunLimits { work, ..all };
        assert_eq!(copy(limits, true, None, false), expected, "{limits:?}");
    }
    for (fuel, metered, plain) in [
        (0, "Budget None: 0 1 2, 0", "Budget None: 0 0 0, 0"),
        (1, "Budget None: 1 2 5, 1", "Budget None: 0 0 0, 1"),
        (2, "copied: 1 2 5, 2", "copied: 0 0 0, 2"),
    ] {
        let fuel = Some(fuel);
        assert_eq!(copy(all, true, fuel, false), metered, "{fuel:?}");
        assert_eq!(copy(all, false, fuel, false), plain, "{fuel:?}");
    }
    // An index the caller refuses, after the charges made before it is read.
    assert_eq!(copy(all, true, None, true), "Cast None: 1 2 4, 1");
    let limits = RunLimits { edges: 1, ..all };
    let refused = "Budget Some(Edges): 1 1 3, 1";
    assert_eq!(copy(limits, true, None, true), refused);
}

/// Room for exactly one type shows that the copy did not go through the
/// loop, whose list grows by pushing.
#[test]
fn a_type_without_arguments_is_copied_in_one_step() {
    use crate::hir::{Tables, Type};

    let ty = Type::Meaning {
        index: 3,
        arguments: alloc::vec::Vec::new(),
    };
    let work = Work::new(None);
    let tables = Tables::default();
    let copied =
        super::materialize(&ty, &[], &[], &tables, &work, &mut Ok).unwrap();
    assert_eq!((copied.0.len(), copied.0.capacity()), (1, 1));
}
