//! Saved calls, unit-parameter lambdas, generic field reads and defaults,
//! and witness-selected operations.

use super::*;

// The generic `value.default`: `v.default` on a receiver of generic type
// `a: Default`. A bound's `Self.default` is not reached through a value of
// a type parameter (04-members), so each shape is a check error at the dot
// and never reaches admission.

const MK: &str = "mk: Default a => a -> a = v => v.default\n";
const T_WRITTEN: &str =
    "type T: Default { n: Integer }\nimpl T: Default { default = T 7 }\n";

#[test]
fn generic_value_default_receiver_refuses() {
    for text in [
        // A written default row.
        format!("{T_WRITTEN}{MK}g = methods.good 1\n(mk (T 1)).n"),
        // Native default rows: the prelude's `Vec` and `Bool`.
        format!("{MK}g = methods.good 1\nxs: Vec<Integer> = [1, 2]\nlen (mk xs)"),
        format!("{MK}g = methods.good 1\nmk True"),
        // A default made from field defaults.
        format!("type D: Default {{ n: Integer = 3 }}\n{MK}g = methods.good 1\n(mk (D 1)).n"),
        // Nested: a derived default over a written row, and a generic caller.
        format!("{T_WRITTEN}type H: Default {{ inner: T }}\n{MK}g = methods.good 1\n(mk (H (T 1))).inner.n"),
        format!("{T_WRITTEN}{MK}outer: Default a => a -> a = v => mk v\ng = methods.good 1\n(outer (T 1)).n"),
    ] {
        let text = format!("use methods\n{text}");
        let mut session = session();
        let Outcome::Done(report) = session.line(&text) else {
            panic!("no file modules are used")
        };
        let diagnostics = format!("{:?}", report.unwrap().diagnostics());
        assert!(
            diagnostics.contains("MissingMember")
                && diagnostics.contains("Rigid")
                && diagnostics.contains("\"default\""),
            "{text}: {diagnostics}"
        );
    }
}

#[test]
fn concrete_value_default_receiver_is_admitted() {
    assert_admitted(
        ECHO,
        &format!("{T_WRITTEN}g = methods.good 1\nv: T = T 1\nv.default.n"),
        1,
    );
}

#[test]
fn an_incomplete_refusal_keeps_the_owed_call() {
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(offers(ECHO), Some(10_000_000));
    let owed = compile(ECHO, "use methods\nmethods.good 5");
    let Outcome::Request(request) = machine.run(&owed, limits).unwrap() else {
        panic!("the run asks for good")
    };
    let generic = compile(ECHO, &format!("use methods\n{WITNESS_WRITTEN}"));
    let refused = machine.begin(&generic, limits);
    assert!(
        matches!(refused, Err(RunError::Incomplete { .. })),
        "{refused:?}"
    );
    // The refused begin left the owed call and its request untouched.
    assert!(matches!(
        machine.next_stop(limits),
        Ok(Stop::Request(again)) if again == request
    ));
    let mut host = Host::default();
    let (call, reply) =
        machine.dispatch(&mut host, limits).unwrap().into_parts();
    assert_eq!(host.calls, ["good"]);
    assert_eq!(
        machine.reply(&call, reply, limits).unwrap(),
        Outcome::Done(Ok(Value::Int(5)))
    );
}

// An inferred generic body lowers a literal to `from_integer` (or
// `from_float`) on the operand's meaning: a row the VM selects by that
// witness alone. Its native is installed with the run, so each shape runs,
// with or without an earlier `good`, and ends as the ordinary Machine.

const GENERIC: [&str; 9] = [
    "f = x => x + 1\nf 2",
    "f = x => x * 2\nf 3",
    "f = x => x < 4\nf 3",
    "f = x => x - 1\nf 3",
    "f = x => x + 1\nf 2.5",
    "f = x => x + 1.5\nf 2.5",
    "f = x => show (x + 1)\nf 1",
    "add1 = x => x + 1\nxs: Vec<Integer> = [1, 2]\nxs | map add1 | sum",
    "f = x => x + 1\ng = y => f y\ng 2",
];

#[test]
fn witness_selected_intrinsics_are_installed() {
    for text in GENERIC {
        assert_admitted(ECHO, text, 0);
        assert_admitted(ECHO, &format!("g0 = methods.good 1\n{text}"), 1);
    }
    // The argument is a Host reply.
    assert_admitted(ECHO, "f = x => x + 1\na = methods.good 1\nf a", 1);
}

/// A written `literal` row selected by its witness meaning runs a body the
/// graph does not trace from that site: refused, and `good` never runs.
#[test]
fn witness_selected_written_rows_refuse() {
    assert_refused(ECHO, WITNESS_WRITTEN);
}

const WITNESS_WRITTEN: &str = "type V: Add & Literal { n: Integer }\nimpl V: Add { add = self other => V (self.n + other.n) }\nimpl V: Literal { literal = f => V 5 }\nf = x => x + 1\ng = methods.good 1\n(f (V 2)).n";

#[test]
fn generic_definitions_from_earlier_lines_install_their_intrinsics() {
    for lines in [
        &["f = x => x + 1", "use methods\na = methods.good 1\nf a"][..],
        &["f = x => x * 2", "use methods\na = methods.good 1\nf a"],
        &["f = x => x < 4", "use methods\na = methods.good 1\nf a"],
        &["f = x => x + 1", "1", "f 2.5"],
        &[
            "f = x => x + 1",
            "g = y => f y",
            "use methods\na = methods.good 1\ng a",
        ],
    ] {
        let mut session = session();
        let mut machine = CheckedMachine::new(offers(ECHO), Some(10_000_000));
        let limits = RunLimits::default();
        let mut host = Host::default();
        let checked = lines
            .iter()
            .map(|text| {
                let code = line(&mut session, text);
                let mut outcome = machine.run(&code, limits).expect(text);
                while let Outcome::Request(_) = outcome {
                    let (call, reply) = machine
                        .dispatch(&mut host, limits)
                        .unwrap()
                        .into_parts();
                    outcome = machine.reply(&call, reply, limits).unwrap();
                }
                outcome
            })
            .collect::<Vec<_>>();
        assert_eq!(checked, ordinary_lines(lines), "{lines:?}");
        let goods = lines.iter().filter(|text| text.contains("good")).count();
        assert_eq!(host.calls.len(), goods, "{lines:?}");
    }
}

/// Unit-parameter lambdas prepare and run as in the ordinary Session.
#[test]
fn unit_parameter_lambdas_prepare_and_run() {
    for lines in [
        &["t = () => 5"][..],
        &["t = () => 5\nt ()"],
        &["t: () -> Integer = () => 5\nt ()"],
        &["mk = () => (x => x + 1)\n(mk ()) 2"],
        &["f = () => 1\n[1] | map (x => f ())"],
        &["t = () => 5", "t ()"],
        &["use methods\nt = () => methods.good 1\nt ()"],
    ] {
        assert_lines_equal(lines);
    }
}

/// A generic field read (`e.size` in a global function) selects a field row,
/// whose prototype is the field value: the checked Machine calls it with the
/// receiver, as the ordinary Machine does.
#[test]
fn generic_field_reads_run_on_the_checked_machine() {
    assert_admitted(
        ECHO,
        "type E { name: String, size: Integer }\nolder = n e => e.size > n * 10\nxs = [E \"a\" 30, E \"b\" 1]\nxs | filter (older 2) | map .name",
        0,
    );
    assert_admitted(
        ECHO,
        "type E { size: Integer }\nsize = e => e.size\ng = methods.good 1\nsize (E 4)",
        1,
    );
}
