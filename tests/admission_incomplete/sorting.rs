//! Sort keys, projections and comparison rows.

use super::*;

const HOST_ORD: &str = "pub type H: Ord { pub n: Integer }\nimpl H: Ord { cmp: Self -> (self: Self) -> Ordering }\npub good: Integer -> Integer";

#[test]
fn sorts_meeting_unmodeled_rows_refuse() {
    let sorted = |extra: &str, key: &str| {
        format!("{extra}g = methods.good 1\nkey = {key}\nxs: Vec<Integer> = [5, 1, 3]\nxs | sort --by key | sum")
    };
    assert_refused(
        ECHO,
        &sorted(
            &format!("{K_ORD}type W: Ord {{ items: Vec<K> }}\n"),
            "x => { items: Vec<K> = [K x]\nW items }",
        ),
    );
    assert_refused(
        ECHO,
        &sorted(
            &format!("{K_ORD}type W: Ord {{ A(k: K), B(k: K) }}\n"),
            "x => A (K x)",
        ),
    );
    // A host-declared `cmp` row, never registered: the VM would ask the host.
    assert_refused(HOST_ORD, &sorted("", "x => methods.H x"));
}

fn run_sort_line(
    machine: &mut CheckedMachine<'_, Host, Reply>,
    code: &Executable,
    host: &mut Host,
) -> Result<Value, RunError> {
    let limits = RunLimits::default();
    let mut outcome = machine.run(code, limits)?;
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(host, limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    let Outcome::Done(value) = outcome else {
        unreachable!()
    };
    Ok(value.expect("sort program runs"))
}

fn sort_script(text: &str) -> Executable {
    let report = Executable::check_script(
        text,
        "sort",
        Vec::new(),
        &header(ECHO),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{text}: {:?}",
        report.diagnostics()
    );
    report.into_executable().unwrap()
}

/// `sort`'s implicit key `x => x` at a script type is the explicit
/// `--by (x => x)`: the key's derived or written `cmp` is modelled, so
/// each program is admitted and ends as the ordinary Machine.
#[test]
fn implicit_sort_key_projection_runs_as_the_ordinary_machine() {
    const RECORD: &str = "type P: Eq & Ord & Show { a: Integer, b: F64 }\n[P 2 1.0, P 1 2.0] | sort";
    const PRIOR: &str = "use methods\nprior = methods.good 3\nprior";
    let written = format!(
        "{K_ORD}g = methods.good 1\nxs: Vec<K> = [K 5, K 1]\nxs | sort | len"
    );
    let explicit = format!("{RECORD} --by (x => x)");
    let offers = offers_of(ECHO, &["echo", "good"]);
    for script in [false, true] {
        let generic =
            "type B<T: Eq & Ord & Show>: Eq & Ord & Show { v: T }\n[B 2, B 1] | sort";
        let cases = [
            RECORD,
            generic,
            "type K: Eq & Ord & Show { A(n: F64), Z }\n[Z, A 1.5] | sort",
            "type T: Eq & Ord & Show { A(n: Integer), B }\n[B, A 2, A 1] | sort | show",
            &written,
            &explicit,
        ];
        for text in cases {
            for prior in [false, true] {
                let prefix = if prior {
                    PRIOR
                } else if text == written {
                    "use methods"
                } else {
                    ""
                };
                let joined = if prefix.is_empty() {
                    text.to_owned()
                } else {
                    format!("{prefix}\n{text}")
                };
                let mut machine = CheckedMachine::new(Rc::clone(&offers), None);
                let mut host = Host::default();
                let mut source = (!script).then(session);
                let code = if let Some(source) = &mut source {
                    if prior {
                        let previous = line(source, PRIOR);
                        assert_eq!(
                            run_sort_line(&mut machine, &previous, &mut host),
                            Ok(Value::Int(3))
                        );
                        assert_eq!(host.calls, ["good"]);
                        line(source, text)
                    } else {
                        line(source, &joined)
                    }
                } else {
                    sort_script(&joined)
                };
                let result = run_sort_line(&mut machine, &code, &mut host);
                let expected = if script {
                    Outcome::Done(ordinary(ECHO, &joined))
                } else {
                    let lines = if prior {
                        vec![PRIOR, text]
                    } else {
                        vec![joined.as_str()]
                    };
                    ordinary_lines(&lines).pop().unwrap()
                };
                assert_eq!(
                    Outcome::Done(Ok(result.unwrap())),
                    expected,
                    "{text} (script={script}, prior={prior})"
                );
                // Only the written program calls the Host: `g`, then its
                // `cmp` row's `echo` once for the two keys.
                let made = if text == written { 2 } else { 0 };
                assert_eq!(host.calls.len(), usize::from(prior) + made);
                if let Some(source) = source.as_mut().filter(|_| prior) {
                    let retained = line(source, "prior");
                    let made = host.calls.len();
                    assert_eq!(
                        run_sort_line(&mut machine, &retained, &mut host),
                        Ok(Value::Int(3))
                    );
                    assert_eq!(host.calls.len(), made);
                }
            }
        }
    }
}

#[test]
fn sort_through_a_modeled_written_row_is_admitted() {
    assert_admitted(ECHO, &format!("{K_LT}type W: Ord {{ inner: K }}\ng = methods.good 1\nkey = x => W (K x)\nxs: Vec<Integer> = [5, 1, 3]\nxs | sort --by key | sum"), 1);
}
