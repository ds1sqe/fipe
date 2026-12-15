//! File loading, exports, module identity and import diagnostics.

use super::*;

const FILE_IDENTITY_SOURCE: &str = "pub type Point { pub x: Integer }\n\
pub first: Integer -> Point = x => Point x\n\
pub second: Integer -> Point = x => Point x\n";

fn run_file_identity_line(
    session: &mut Session,
    machine: &mut Machine,
    text: &str,
    loads: &mut usize,
) -> (Report, Value) {
    let mut outcome = session.line(text);
    let report = loop {
        match outcome {
            Outcome::Done(report) => break report,
            Outcome::Request(Request::File { stem }) => {
                assert!(["geometry", "other"].contains(&stem.as_str()));
                *loads += 1;
                outcome = session
                    .reply(Reply::File(Some(FILE_IDENTITY_SOURCE.into())));
            }
            other @ Outcome::Request(_) => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(report.diagnostics, [], "{text}");
    let program = check::program(report.unit.as_ref().unwrap());
    let Outcome::Done(Ok(value)) = machine.run(&program) else {
        panic!("failed run: {text}")
    };
    (report, value)
}

fn assert_file_function_results(session: &mut Session) {
    let signatures = done(session.query("(geometry.first, geometry.second)"));
    assert_eq!(signatures.diagnostics, []);
    let Entry::Line(id) = signatures.entries()[0] else {
        panic!()
    };
    let Type::Tuple(functions) =
        signatures.typed.as_ref().unwrap().expr(id).unwrap()
    else {
        panic!()
    };
    assert_eq!(functions.len(), 2);
    for function in functions {
        let Type::Function { result, .. } = function else {
            panic!()
        };
        let Type::Named { name, .. } = &**result else {
            panic!()
        };
        assert_eq!(name.origin, Origin::File("geometry".into()));
        assert_eq!(name.name, "Point");
    }
}

#[test]
fn file_module_record_identity_is_independent_of_session_lines() {
    for prefix in [
        &[][..],
        &[][..],
        &["warmup = 7"][..],
        &["type Point { label: String }", "local = Point \"local\""][..],
    ] {
        let mut session = Session::new(Declarations::new());
        let mut machine = Machine::new(Some(100_000));
        let mut loads = 0;
        for text in prefix {
            run_file_identity_line(
                &mut session,
                &mut machine,
                text,
                &mut loads,
            );
        }
        for _ in 0..2 {
            run_file_identity_line(
                &mut session,
                &mut machine,
                "use geometry",
                &mut loads,
            );
        }
        assert_file_function_results(&mut session);
        let (report, value) = run_file_identity_line(
            &mut session,
            &mut machine,
            "(geometry.first 1, geometry.second 2)",
            &mut loads,
        );
        let Value::Tuple(values) = value else {
            panic!()
        };
        assert_eq!(values.len(), 2);
        let first = file_record_identity(&report, &values[0]);
        assert_eq!(first.1, "geometry.Point");
        assert_eq!(file_record_identity(&report, &values[1]), first);
        for (value, expected) in values.iter().zip([1, 2]) {
            let Value::Record(record) = value else {
                panic!()
            };
            assert_eq!(record.fields, [Value::Int(expected)]);
        }
        let (report, value) = run_file_identity_line(
            &mut session,
            &mut machine,
            "geometry.second 3",
            &mut loads,
        );
        assert_eq!(file_record_identity(&report, &value), first);
        assert_eq!(loads, 1);
        run_file_identity_line(
            &mut session,
            &mut machine,
            "use other",
            &mut loads,
        );
        let (report, value) = run_file_identity_line(
            &mut session,
            &mut machine,
            "other.first 4",
            &mut loads,
        );
        let other = file_record_identity(&report, &value);
        assert_eq!(other.1, "other.Point");
        assert_ne!(other.0, first.0);
        assert_eq!(loads, 2);
    }

    for prefix in [&[][..], &["warmup = 7"][..]] {
        let mut session = Session::new(Declarations::new());
        let mut machine = Machine::new(Some(100_000));
        let mut loads = 0;
        for text in prefix {
            run_file_identity_line(
                &mut session,
                &mut machine,
                text,
                &mut loads,
            );
        }
        run_file_identity_line(
            &mut session,
            &mut machine,
            FILE_IDENTITY_SOURCE,
            &mut loads,
        );
        let (report, value) = run_file_identity_line(
            &mut session,
            &mut machine,
            "first 5",
            &mut loads,
        );
        assert_eq!(
            file_record_identity(&report, &value).1,
            format!("line {}.Point", prefix.len() + 1)
        );
        assert_eq!(loads, 0);
    }
}

#[test]
fn an_absent_file_module_is_unknown() {
    let mut session = Session::new(host());
    let Outcome::Request(_) = session.line("use missing") else {
        panic!()
    };
    let report = done(session.reply(Reply::File(None)));
    let [Diagnostic::Resolve(error)] = report.diagnostics.as_slice() else {
        panic!("{:?}", report.diagnostics)
    };
    assert_eq!(error.reason, Reason::UnknownModule);
    assert_eq!(error.span, span(4, 11));
    assert_eq!(session.source(), "");
    assert!(matches!(session.line("use missing"), Outcome::Request(_)));
}

#[test]
fn an_unparsable_file_module_is_reported_in_its_text() {
    let mut session = Session::new(host());
    let Outcome::Request(_) = session.line("use broken") else {
        panic!()
    };
    let report = done(session.reply(Reply::File(Some("x = (".into()))));
    assert!(matches!(
        report.diagnostics.as_slice(),
        [
            Diagnostic::File { stem, .. },
            Diagnostic::Resolve(error),
        ] if stem == "broken" && error.reason == Reason::UnknownModule
    ));
}

const BAD: &str = "pub k: I64 = 2
pub f: I64 = True
pub g = 1 + \"a\"
pub h = nosuch 1
";

#[test]
fn a_loaded_file_is_checked_once_and_its_values_are_typed() {
    let mut session = Session::new(host());
    let Outcome::Request(_) = session.line("use bad") else {
        panic!()
    };
    let report = done(session.reply(Reply::File(Some(BAD.into()))));
    let bad = |text: &'static str| ("bad".to_string(), text);
    assert_eq!(
        file_errors(&report, BAD),
        [bad("True"), bad("1 + \"a\""), bad("nosuch")]
    );
    assert!(matches!(
        report.diagnostics[0],
        Diagnostic::FileType {
            error: fipe::infer::Error {
                reason: fipe::infer::Reason::Mismatch { .. },
                ..
            },
            ..
        }
    ));
    // The file's errors are not the line's: the line is accepted.
    assert_eq!(report.diagnostics.len(), 3);
    assert_eq!(session.source(), "use bad\n\n");
    assert_eq!(query(&mut session, "bad.k"), "I64");
    assert_eq!(query(&mut session, "bad.f"), "I64");
    ok(&mut session, "w1: String = bad.k");
    // Loaded once: a later line that reaches the file reports nothing.
    ok(&mut session, "k2 = bad.k + 1");
}

#[test]
fn a_loaded_file_s_own_use_is_requested() {
    let mut session = Session::new(host());
    let Outcome::Request(_) = session.line("use shapes") else {
        panic!()
    };
    let shapes = "use points.Point\npub origin = Point 0\n";
    let Outcome::Request(Request::File { stem }) =
        session.reply(Reply::File(Some(shapes.into())))
    else {
        panic!()
    };
    assert_eq!(stem, "points");
    let points = "pub type Point { pub x: I64 }\n";
    let report = done(session.reply(Reply::File(Some(points.into()))));
    assert_eq!(report.diagnostics, []);
    assert_eq!(query(&mut session, "shapes.origin"), "Point");
}

/// Each file diagnostic's stem and reason, resolve errors only.
fn file_reasons(report: &Report) -> Vec<(String, Reason)> {
    report
        .diagnostics
        .iter()
        .filter_map(|diagnostic| match diagnostic {
            Diagnostic::FileResolve { stem, error } => {
                Some((stem.clone(), error.reason.clone()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_use_that_reaches_its_own_module_is_an_import_cycle() {
    let mut session = Session::new(host());
    let Outcome::Request(_) = session.line("use a") else {
        panic!()
    };
    let a = "use b\npub x = 1\n";
    let Outcome::Request(Request::File { stem }) =
        session.reply(Reply::File(Some(a.into())))
    else {
        panic!()
    };
    assert_eq!(stem, "b");
    let b = "use a\npub y = 2\n";
    let report = done(session.reply(Reply::File(Some(b.into()))));
    // Reported once, in `b`, whose `use a` closes the cycle.
    assert_eq!(file_reasons(&report), [("b".into(), Reason::ImportCycle)]);
    let Diagnostic::FileResolve { error, .. } = &report.diagnostics[0] else {
        panic!()
    };
    assert_eq!(error.span, span(4, 5));
    // A module that uses itself.
    let Outcome::Request(_) = session.line("use self_") else {
        panic!()
    };
    let report = done(session.reply(Reply::File(Some("use self_\n".into()))));
    assert_eq!(
        file_reasons(&report),
        [("self_".into(), Reason::ImportCycle)]
    );
}

#[test]
fn a_used_module_has_no_main() {
    let mut session = Session::new(host());
    let Outcome::Request(_) = session.line("use script") else {
        panic!()
    };
    let script = "pub x = 1\nls\ntype T {}\n";
    let report = done(session.reply(Reply::File(Some(script.into()))));
    assert_eq!(file_reasons(&report), [("script".into(), Reason::NoMain)]);
    let Diagnostic::FileResolve { error, .. } = &report.diagnostics[0] else {
        panic!()
    };
    assert_eq!(error.span, span(10, 12));
    // The line itself checks; the module's bindings are usable.
    assert_eq!(query(&mut session, "script.x"), "Integer");
}

#[test]
fn a_module_exports_its_final_bindings() {
    let mut session = Session::new(host());
    let Outcome::Request(_) = session.line("use m") else {
        panic!()
    };
    let m = "pub x = 1\npub x = \"two\"\npub y = 1\ny = 2\npub (left, right) = (3, \"leaf\")\n";
    done(session.reply(Reply::File(Some(m.into()))));
    assert_eq!(query(&mut session, "m.x"), "String");
    assert_eq!(query(&mut session, "m.left"), "Integer");
    assert_eq!(query(&mut session, "m.right"), "String");
    let report = done(session.query("m.y"));
    assert_eq!(only_resolve(&report), (Reason::UnknownMember, span(0, 3)));
}

#[test]
fn a_value_reached_through_an_import_cycle_has_no_type() {
    let mut session = Session::new(host());
    let Outcome::Request(_) = session.line("use a") else {
        panic!()
    };
    let a = "use b\npub x = b.y\n";
    let Outcome::Request(_) = session.reply(Reply::File(Some(a.into()))) else {
        panic!()
    };
    let b = "use a\npub y = a.x\n";
    done(session.reply(Reply::File(Some(b.into()))));
    // Not a fresh variable that would type `a.x` as anything.
    let report = done(session.query("a.x"));
    let cycle = report.diagnostics.iter().any(|diagnostic| {
        matches!(diagnostic, Diagnostic::Type(error)
            if error.reason == fipe::infer::Reason::ImportCycle
                && error.span == span(0, 3))
    });
    assert!(cycle, "{:?}", report.diagnostics);
}

const PRIMES: &str = "pub type Prime { pub n: U64 }
impl Prime { pub check: Prime -> Bool = self => self.n > 1 }
pub next: Prime -> Prime = p => Prime { n: p.n + 1 }
pub make: U64 -> Prime = n => Prime { n }
";

/// A session with `primes` loaded by `use primes.Prime primes.next
/// primes.make`.
fn primes() -> Session {
    let mut session = Session::new(host());
    let Outcome::Request(_) =
        session.line("use primes.Prime primes.next primes.make")
    else {
        panic!()
    };
    let report = done(session.reply(Reply::File(Some(PRIMES.into()))));
    assert_eq!(report.diagnostics, []);
    session
}

#[test]
fn a_value_of_a_module_s_type_keeps_it_across_lines() {
    let mut session = primes();
    ok(&mut session, "p = make 3");
    assert_eq!(line_type(&mut session, "next p"), "Prime");
    assert_eq!(line_type(&mut session, "next (next p)"), "Prime");
    ok(&mut session, "q = Prime 7");
    assert_eq!(line_type(&mut session, "next q"), "Prime");
    // The line's own type of that name is not the module's.
    ok(&mut session, "type Prime { s: String }");
    let report = done(session.line("next (Prime \"x\")"));
    assert!(matches!(
        type_reasons(&report).as_slice(),
        [fipe::infer::Reason::Mismatch { .. }]
    ));
    // `q` was made before: still the module's.
    assert_eq!(line_type(&mut session, "next q"), "Prime");
}

#[test]
fn a_module_s_type_members_answer_queries() {
    let mut session = primes();
    assert_eq!(query(&mut session, "Prime.check"), "Prime -> Bool");
    ok(&mut session, "p = make 3");
    assert_eq!(query(&mut session, "p.check"), "Bool");
    assert_eq!(query(&mut session, "2 + 2.5"), "F64");
    let report = done(session.line("next (p.n + 2)"));
    let [Diagnostic::Type(error)] = report.diagnostics.as_slice() else {
        panic!("{:?}", report.diagnostics)
    };
    assert_eq!(error.span, span(6, 13));
}

#[test]
fn diagnostics_follow_source_order() {
    let mut session = Session::new(host());
    assert!(matches!(session.line("use bad"), Outcome::Request(_)));
    let report = done(session.reply(Reply::File(Some(
        "a: Bool = 1\nx = missing\nb: String = (x => x)".into(),
    ))));
    let spans: Vec<_> = report
        .diagnostics
        .iter()
        .map(|d| match d {
            Diagnostic::FileResolve { error, .. } => error.span,
            Diagnostic::FileType { error, .. } => error.span,
            _ => panic!("unexpected diagnostic"),
        })
        .collect();
    assert!(spans.len() >= 3, "{spans:?}");
    assert!(
        spans.windows(2).all(|p| p[0].start <= p[1].start),
        "{spans:?}"
    );
}

#[test]
fn private_field_is_named_through_direct_and_deferred_dots() {
    let mut session = Session::new(host());
    assert!(matches!(session.line("use shapes"), Outcome::Request(_)));
    assert_eq!(
        done(session.reply(Reply::File(Some(
            "pub type P { secret: Integer = 0 }\npub p = P {}".into()
        ))))
        .diagnostics,
        []
    );
    for line in ["shapes.p.secret", "get = p => p.secret\nget shapes.p"] {
        let report = done(session.line(line));
        assert!(report.diagnostics.iter().any(|d| matches!(d, Diagnostic::Type(fipe::infer::Error { reason: fipe::infer::Reason::PrivateField { field }, .. }) if field == "secret")), "{:?}", report.diagnostics);
    }
}

#[test]
fn imported_field_in_session_keeps_its_type() {
    let mut session = Session::new(host());
    assert!(matches!(session.line("use shape"), Outcome::Request(_)));
    let shape =
        "use geo\npub type Box { pub p: geo.Pt }\npub b = Box (geo.Pt 1)";
    assert!(matches!(
        session.reply(Reply::File(Some(shape.into()))),
        Outcome::Request(_)
    ));
    let geo = "pub type Pt { pub x: I64 }";
    let report = done(session.reply(Reply::File(Some(geo.into()))));
    assert_eq!(report.diagnostics, []);
    assert_eq!(query(&mut session, "shape.b.p"), "Pt");
}

#[test]
fn failed_module_bindings_carry_no_proven_facts() {
    let mut session = Session::new(Declarations::new());
    assert!(matches!(session.line("use badnet"), Outcome::Request(_)));
    let report = done(session.reply(Reply::File(Some(
        "pub type Port: Integer where self > 0\npub type Box { pub p: Port }\npub zero: Port = 0\npub boxed = Box 0".into(),
    ))));
    assert_ne!(report.diagnostics, []);
    for source in [
        "y: badnet.Port = badnet.zero",
        "z: badnet.Port = badnet.boxed.p",
    ] {
        let report = done(session.line(source));
        assert!(!report.checks.is_empty(), "{report:?}");
    }
}

#[test]
fn imported_limits_read_host_constants() {
    let mut declarations = Declarations::new();
    declarations
        .module("config", "pub max_port = 65535")
        .unwrap();
    let mut session = Session::new(declarations);
    assert!(matches!(session.line("use net"), Outcome::Request(_)));
    let report = done(session.reply(Reply::File(Some("pub type Port: Integer where self > 0, self <= config.max_port\npub type Conn { pub host: String, pub port: Port = 80 }".into()))));
    assert_eq!(report.diagnostics, []);
    assert_eq!(done(session.line("c = net.Conn \"web\"")).diagnostics, []);
    assert_ne!(done(session.line("p: net.Port = 70000")).diagnostics, []);
}

#[test]
fn module_checks_are_unique_and_owned_by_their_binding() {
    let mut session = Session::new(host());
    assert!(matches!(session.line("use net"), Outcome::Request(_)));
    let report =
        done(session.reply(Reply::File(Some("pub p: U8 = cli.port".into()))));
    assert_eq!(report.diagnostics, []);
    let count = session.checks(None).len();
    assert!(count > 0);
    ok(&mut session, "x = net.p");
    assert_eq!(session.checks(None).len(), count);
    assert_eq!(session.checks(Some("x")), []);
    assert_eq!(session.checks(Some("net.p")).len(), count);
}

#[test]
fn supplied_constants_infer_and_enter_their_declared_type() {
    let mut declarations = Declarations::new();
    declarations
        .module("config", "pub answer = 42\npub bad: U8 = 300")
        .unwrap();
    let mut session = Session::new(declarations);
    assert_eq!(query(&mut session, "config.answer"), "Integer");
    assert_ne!(
        done(session.line("x: Bool = config.answer")).diagnostics,
        []
    );
    assert_ne!(done(session.line("config.bad")).diagnostics, []);
}

#[test]
fn private_named_constructor_field_has_one_diagnostic() {
    let mut session = Session::new(host());
    assert!(matches!(session.line("use gen"), Outcome::Request(_)));
    assert_eq!(
        done(session.reply(Reply::File(Some(
            "pub type P { pub x: I64, len: I64 = 0 }".into()
        ))))
        .diagnostics,
        []
    );
    assert_eq!(done(session.line("gen.P -len 5 3")).diagnostics.len(), 1);
}

#[test]
fn missing_transitive_imports_retry_only_for_written_uses() {
    let mut session = Session::new(host());
    assert!(matches!(session.line("use outer"), Outcome::Request(_)));
    assert!(
        matches!(session.reply(Reply::File(Some("use missing\npub n = 1".into()))), Outcome::Request(Request::File { stem }) if stem == "missing")
    );
    let report = done(session.reply(Reply::File(None)));
    assert_ne!(report.diagnostics, []);
    for _ in 0..10 {
        ok(&mut session, "1");
    }
    assert!(
        matches!(session.line("use outer"), Outcome::Request(Request::File { stem }) if stem == "missing")
    );
    done(session.reply(Reply::File(Some("pub n = 2".into()))));
    ok(&mut session, "use outer");
}
