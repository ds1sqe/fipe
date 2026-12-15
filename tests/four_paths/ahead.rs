//! Checking written members ahead of their calls.

use super::*;

fn ahead_header() -> Declarations {
    common::host::header(
        "pub good: Integer -> Integer\npub sentinel: Integer -> Integer",
    )
}

fn ahead_offers() -> Rc<Offers<'static, (), Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&ahead_header(), &[], Limits::default())
            .unwrap();
    let offer_rows = (0..checked_declarations.members().len())
        .filter(|index| {
            checked_declarations.members()[*index].member.name != "sentinel"
        })
        .map(|index| {
            Offer::new(
                checked_declarations.declaration(index).unwrap(),
                Transport::Value,
                |(): &mut (), call: HostCall<'_>| {
                    count_call(call.arguments());
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    Rc::new(
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
            .unwrap(),
    )
}

/// Delay a writer and up to three following lines, then run in source order.
fn written_ahead(
    entries: &[&str],
    writer: usize,
    ahead: usize,
    query: bool,
    withdrawal: bool,
) -> [(End, usize); 2] {
    CALLS.take();
    let mut source = Session::new(ahead_header());
    let mut machine = Machine::new(Some(FUEL));
    let mut pending = Vec::new();
    let mut last = None;
    for (index, text) in entries.iter().enumerate() {
        let Outcome::Done(report) = source.line(text) else {
            panic!("no files")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        pending.push(fipe::check::program(report.unit.as_ref().unwrap()));
        if index == writer && query {
            let Outcome::Done(report) =
                source.query("type Queried: Show { n: Integer }\nimpl Queried: Show { show = self => \"query\" }")
            else {
                panic!("no files")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        }
        if index == writer + 1 && withdrawal {
            let Outcome::Done(report) = source.line("type Removed: Show { n: Integer }\nimpl Removed: Show { show = self => \"removed\" }") else { panic!("no files") };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            source.withdraw(report.accepted.unwrap()).unwrap();
        }
        if index < writer || index >= writer + ahead {
            for program in std::mem::take(&mut pending) {
                last = Some(ordinary(&mut machine, &program));
                assert!(matches!(last, Some(End::Value(_))), "{last:?}");
            }
        }
    }
    assert!(pending.is_empty());
    let legacy = (last.unwrap(), CALLS.take());

    let mut source = CheckedSession::new(
        ahead_header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(ahead_offers(), Some(FUEL));
    let mut pending = Vec::new();
    let mut last = None;
    for (index, text) in entries.iter().enumerate() {
        let Outcome::Done(report) = source.line(text) else {
            panic!("no files")
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        pending.push(report.into_executable().unwrap());
        if index == writer && query {
            let Outcome::Done(report) =
                source.query("type Queried: Show { n: Integer }\nimpl Queried: Show { show = self => \"query\" }")
            else {
                panic!("no files")
            };
            let report = report.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
        }
        if index == writer + 1 && withdrawal {
            let Outcome::Done(report) = source.line("type Removed: Show { n: Integer }\nimpl Removed: Show { show = self => \"removed\" }") else { panic!("no files") };
            let report = report.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            source
                .withdraw(report.accepted().unwrap())
                .unwrap()
                .unwrap();
        }
        if index < writer || index >= writer + ahead {
            for code in std::mem::take(&mut pending) {
                last = Some(checked(&mut machine, &code));
                if !matches!(last, Some(End::Value(_))) {
                    return [legacy, (last.unwrap(), CALLS.take())];
                }
            }
        }
    }
    assert!(pending.is_empty());
    [legacy, (last.unwrap(), CALLS.take())]
}

#[test]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn written_members_survive_checking_ahead() {
    for (claim, result, expression, member, expected) in [
        (
            "Show",
            "String",
            "(P 1).show",
            "show = self => \"written\"",
            Value::text("written"),
        ),
        (
            "Eq",
            "Bool",
            "(P 1) == (P 2)",
            "eq = other self => True",
            Value::Unit,
        ),
        (
            "Ord",
            "Ordering",
            "(P 1).cmp (P 2)",
            "cmp = other self => Equal",
            Value::Unit,
        ),
        (
            "Default",
            "Integer",
            "(P.default).n",
            "default = P 73",
            Value::Int(73),
        ),
    ] {
        let declaration = format!("type P: {claim} {{ n: Integer = 5 }}\ntype Q: Show {{ n: Integer }}");
        let callable = format!("g: () -> {result} = u => {expression}");
        let implementation = format!("impl P: {claim} {{ {member} }}");
        let immediate_use = [
            declaration.as_str(),
            &callable,
            "h = g",
            &implementation,
            "h ()",
        ];
        let reference = ends_counted(&immediate_use, None);
        let delayed = written_ahead(&immediate_use, 3, 1, false, false);
        for actual in delayed {
            assert_eq!(actual.1, 0);
            assert_eq!(actual.0, reference[2].0);
        }
        let mut entries =
            vec![declaration.as_str(), &callable, "h = g", &implementation];
        // Another writer grows the catalog while the first is delayed.
        entries.extend(["impl Q: Show { show = self => \"q\" }", "0", "1"]);
        entries.push("h ()");
        let [script, checked_script, _, _] = ends_counted(&entries, None);
        for ahead in 1..=3 {
            for query in [false, true] {
                for withdrawal in [false, true] {
                    let [legacy, checked] =
                        written_ahead(&entries, 3, ahead, query, withdrawal);
                    for (end, calls) in [
                        script.clone(),
                        checked_script.clone(),
                        legacy,
                        checked,
                    ] {
                        assert_eq!(calls, 0);
                        if matches!(claim, "Eq" | "Ord") {
                            assert!(matches!(&end, End::Value(Value::Record(value)) if value.constructor == usize::from(claim == "Ord") && value.fields.is_empty()), "{claim}, ahead={ahead}, query={query}, withdrawal={withdrawal}: {end:?}");
                        } else {
                            assert_eq!(end, End::Value(expected.clone()), "{claim}, ahead={ahead}, query={query}, withdrawal={withdrawal}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn retargeted_written_body_proves_host_before_calling() {
    for member in ["good", "sentinel"] {
        let implementation = format!(
            "impl P: Show {{ show = self => show (host.{member} 73) }}"
        );
        let entries = [
            "use host",
            "type P: Show { n: Integer }",
            "g: () -> String = u => (P 1).show",
            "h = g",
            &implementation,
            "0",
            "h ()",
        ];
        let [legacy, checked] = written_ahead(&entries, 4, 1, false, false);
        assert_eq!(legacy, (End::Value(Value::text("73")), 1));
        if member == "good" {
            assert_eq!(checked, legacy);
            for end in ends_counted_with_header(&entries, None, ahead_header) {
                assert_eq!(end, legacy);
            }
        } else {
            assert_eq!(checked.1, 0);
            assert!(
                matches!(&checked.0, End::Refused(text) if text.starts_with("MissingMember")),
                "{checked:?}"
            );
        }
    }
}
