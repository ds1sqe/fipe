//! What the rows cost a run.

use super::*;

/// The least node limit with which the last line starts, less that of the
/// same line when the member asked is `tcp`.
fn extra_nodes(lines: &dyn Fn(&str) -> Vec<String>) -> usize {
    let least = |member: &str| {
        let mut run = Run::new(&["tcp", "wide"], Transport::Value);
        let lines = lines(&format!("{{ v = net.{member} n\n\"a\" }}"));
        let code: Vec<_> = lines.iter().map(|text| run.code(text)).collect();
        let (last, earlier) = code.split_last().unwrap();
        // A new machine each time, as one that has run code pays more.
        let mut starts = |nodes| {
            let offers = offers(&["tcp", "wide"], Transport::Value);
            run.machine = CheckedMachine::new(offers, None);
            for code in earlier {
                run.machine.begin(code, RunLimits::default()).unwrap();
                assert!(run.machine.abandon());
            }
            let limits = RunLimits {
                nodes,
                ..RunLimits::default()
            };
            match run.machine.begin(last, limits) {
                Ok(()) => true,
                Err(RunError::LimitExceeded { .. }) => false,
                Err(other) => panic!("{other:?}"),
            }
        };
        let (mut low, mut high) = (0, RunLimits::default().nodes);
        while low + 1 < high {
            let nodes = low.midpoint(high);
            if starts(nodes) {
                high = nodes;
            } else {
                low = nodes;
            }
        }
        high
    };
    least("wide") - least("tcp")
}

/// The offer of a member is looked up once, not for each call in a row.
#[test]
fn more_calls_of_one_member_in_rows_need_no_more_lookups() {
    let rows = |count: usize| {
        extra_nodes(&|ask| {
            let rows = (0..count)
                .map(|n| format!("type T{n}: Show {{ n: Integer }}\nimpl T{n}: Show {{ show = self => {{ n = self.n\n{ask} }} }}\n"))
                .collect::<Vec<_>>().concat();
            vec![format!("use net\n{rows}x: Show = T0 1\nshow x")]
        })
    };
    let (one, many) = (rows(1), rows(20));
    assert!(one > 100, "{one}");
    assert_eq!(many, one);
}

/// Nor is it for a call that the trace has proved. Each line has a catalog
/// of its own, so nothing found for one line serves another.
#[test]
fn a_call_the_trace_proved_is_not_looked_up_again() {
    let calls = |last: &str| {
        extra_nodes(&|ask| {
            let mut lines = vec![format!("use net\n{F}")];
            lines.extend((0..10).map(|n| {
                format!("use net\nh{n}: Integer -> String = n => {ask}")
            }));
            let calls = (0..10)
                .map(|n| format!("c{n} = h{n} 1\n"))
                .collect::<Vec<_>>()
                .concat();
            lines.push(format!("{calls}x: Show = F (n => show n)\n{last}"));
            lines
        })
    };
    assert_eq!(calls("show x"), calls("1"));
}
