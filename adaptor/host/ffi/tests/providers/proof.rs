use fipe::{
    admit::{
        CheckedMachine, CheckedSession, CheckedDeclarations, Limits, ProducerLimits,
        Offers, OfferLimits, RunError, RunLimits,
    },
    check, decl::Declarations,
    embed::{Outcome, Reply, Request},
    lex::lex,
    parse::parse,
    value::{Reason, Value},
    vm::{Fault, Machine, Stop},
};
use fipe_ffi::{abi, Error, Provider};
use fipe_proof_rust_provider as rust_provider;
use std::{
    mem::{align_of, offset_of, size_of},
    rc::Rc,
    sync::{Mutex, PoisonError},
};

/// The C call counter is process-global; tests that call C take turns.
static SERIAL: Mutex<()> = Mutex::new(());

extern "C" {
    fn proof_c_descriptor() -> abi::Provider;
    fn proof_c_bad_version() -> abi::Provider;
    fn proof_c_bad_size() -> abi::Provider;
    fn proof_c_wide_descriptor() -> abi::Provider;
    fn proof_c_calls() -> usize;
    fn proof_c_layout(index: usize) -> usize;
}

#[derive(Debug, PartialEq)]
struct Trace {
    label: String,
    arguments: Vec<Value>,
    reply: Result<Value, String>,
}

#[derive(Debug, PartialEq)]
struct Failure {
    message: String,
    namespace: String,
    start: usize,
    end: usize,
}

#[derive(Debug, PartialEq)]
struct Run {
    result: Result<Value, Failure>,
    trace: Vec<Trace>,
}

fn c_calls() -> usize {
    // SERIAL serializes every test that calls C; there are no overlapping calls.
    unsafe { proof_c_calls() }
}

fn run(provider: &mut Provider<'_>, source: &str, allowed: bool) -> Run {
    let mut declarations = Declarations::new();
    provider.register(&mut declarations).unwrap();
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(10_000));
    let mut outcome = machine.run(&program);
    let mut trace = Vec::new();
    loop {
        match outcome {
            Outcome::Request(request) => {
                let Request::Call {
                    declaration,
                    arguments,
                    ..
                } = &request
                else {
                    panic!("fully registered proof requests only calls");
                };
                let label = program.tables.borrow().declarations[*declaration]
                    .label
                    .clone();
                let reply = if allowed {
                    provider
                        .call(&request, &program.tables.borrow())
                        .map_err(|error| error.to_string())
                } else {
                    Err(String::from("denied by driver"))
                };
                trace.push(Trace {
                    label,
                    arguments: arguments.clone(),
                    reply: reply.clone(),
                });
                outcome = machine.reply(&program, Reply::Value(reply));
            }
            Outcome::Done(result) => {
                let result = result.map_err(|fault| {
                    let Reason::Host(message) = fault.reason else {
                        panic!("expected located Host Fault");
                    };
                    Failure {
                        message,
                        namespace: program.tables.borrow().namespaces
                            [fault.namespace]
                            .clone(),
                        start: fault.span.start,
                        end: fault.span.end,
                    }
                });
                return Run { result, trace };
            }
        }
    }
}

fn layout() {
    let fields = [
        size_of::<abi::Bytes>(),
        align_of::<abi::Bytes>(),
        offset_of!(abi::Bytes, data),
        offset_of!(abi::Bytes, len),
        size_of::<abi::Value>(),
        align_of::<abi::Value>(),
        offset_of!(abi::Value, tag),
        offset_of!(abi::Value, integer),
        offset_of!(abi::Value, float),
        offset_of!(abi::Value, bytes),
        size_of::<abi::Provider>(),
        align_of::<abi::Provider>(),
        offset_of!(abi::Provider, version),
        offset_of!(abi::Provider, size),
        offset_of!(abi::Provider, module),
        offset_of!(abi::Provider, declarations),
        offset_of!(abi::Provider, call),
        abi::VERSION as usize,
        abi::UNIT as usize,
        abi::INTEGER as usize,
        abi::FLOAT as usize,
        abi::TEXT as usize,
    ];
    for (index, expected) in fields.into_iter().enumerate() {
        // C returns only fixed sizeof/alignment/offset/tag constants.
        assert_eq!(
            unsafe { proof_c_layout(index) },
            expected,
            "layout entry {index}"
        );
    }
}

fn verify(descriptor: &abi::Provider, calls: fn() -> usize) -> Vec<Run> {
    let before = calls();
    // Both fixture descriptors refer to immutable static bytes and live code.
    let mut provider = unsafe { Provider::new(descriptor) }.unwrap();
    assert_eq!(provider.module(), "proof.ops");
    assert_eq!(provider.declarations(), include_str!("api.fipe"));
    let mut declarations = Declarations::new();
    provider.register(&mut declarations).unwrap();
    let selected = declarations.get_module("proof.ops").unwrap().clone();
    assert!(provider.register(&mut declarations).is_err());
    assert_eq!(declarations.get_module("proof.ops"), Some(&selected));
    let source = "use proof.ops\n(ops.unit (), ops.integer -9223372036854775808, ops.integer 9223372036854775807, ops.float -0.0, ops.text \"hé\\0x\", ops.choose 7 \"two args\")";
    // Checking/registration alone must never execute the provider.
    check::check(
        &parse(lex(source)).unwrap(),
        &declarations,
        &[],
        check::Options::default(),
    )
    .unwrap();
    assert_eq!(calls(), before);
    let success = run(&mut provider, source, true);
    let Value::Tuple(parts) = success.result.as_ref().unwrap() else {
        panic!("tuple result");
    };
    assert_eq!(parts.len(), 6);
    assert_eq!(parts[0], Value::Unit);
    assert_eq!(parts[1], Value::Int(i64::MIN));
    assert_eq!(parts[2], Value::Int(i64::MAX));
    let Value::F64(zero) = parts[3] else {
        panic!("F64 result");
    };
    assert_eq!(zero.to_bits(), (-0.0_f64).to_bits());
    assert_eq!(parts[4], Value::text("hé\0x"));
    assert_eq!(parts[5], Value::text("two args"));
    assert_eq!(
        success
            .trace
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        ["unit", "integer", "integer", "float", "text", "choose"]
    );
    assert_eq!(
        success.trace[5].arguments,
        [Value::Int(7), Value::text("two args")]
    );
    assert_eq!(calls(), before + 6);
    let extra = run(
        &mut provider,
        "use proof.ops\n(ops.float 1.25, ops.text \"\")",
        true,
    );
    assert_eq!(
        extra.result,
        Ok(Value::Tuple(std::rc::Rc::new(vec![
            Value::F64(1.25),
            Value::text("")
        ])))
    );
    let mut results = vec![success, extra];
    for (label, message) in [
        ("fail", "provider refused"),
        ("wrong", "the reply is not an Integer"),
    ] {
        let source = format!("use proof.ops\nops.{label} ()");
        let result = run(&mut provider, &source, true);
        let fault = result.result.as_ref().unwrap_err();
        assert_eq!(fault.message, message);
        assert_eq!(fault.namespace, "main");
        assert_eq!(&source[fault.start..fault.end], format!("ops.{label} ()"));
        if label == "wrong" {
            assert!(result.trace[0].reply.is_ok());
        }
        results.push(result);
    }
    assert_eq!(calls(), before + 10);
    let denied = run(&mut provider, "use proof.ops\nops.integer 7", false);
    assert_eq!(
        denied.result.as_ref().unwrap_err().message,
        "denied by driver"
    );
    assert_eq!(calls(), before + 10);
    results.push(denied);
    results
}

#[test]
fn independently_compiled_c_and_rust_providers_match() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    layout();
    // C functions return complete by-value descriptors backed by static storage.
    let (c, bad_version, bad_size) = unsafe {
        (
            proof_c_descriptor(),
            proof_c_bad_version(),
            proof_c_bad_size(),
        )
    };
    let rust = rust_provider::descriptor();
    for (descriptor, calls) in [
        (&c, c_calls as fn() -> usize),
        (&rust, rust_provider::calls),
    ] {
        let before = calls();
        let mut wrong_version = *descriptor;
        wrong_version.version = 1;
        let mut wrong_size = *descriptor;
        wrong_size.size -= 1;
        for invalid in [wrong_version, wrong_size] {
            // Invalid version/size do not truncate storage or invalidate its buffers.
            assert!(unsafe { Provider::new(&invalid) }.is_err());
        }
        assert_eq!(calls(), before);
    }
    let before = c_calls();
    for invalid in [bad_version, bad_size] {
        // Same complete storage and valid static buffers, constructed in C.
        assert!(unsafe { Provider::new(&invalid) }.is_err());
    }
    assert_eq!(c_calls(), before);
    assert_eq!(verify(&c, c_calls), verify(&rust, rust_provider::calls));
}

fn checked_declarations(declarations: &Declarations) -> CheckedDeclarations {
    CheckedDeclarations::check(declarations, &[], Limits::default()).unwrap()
}

/// One session over `proof.ops` serves every line: both providers declare
/// the same bytes, and a session is costly to prepare in debug builds.
fn session(provider: &Provider<'_>) -> CheckedSession {
    let mut declarations = Declarations::new();
    provider.register(&mut declarations).unwrap();
    session_over(declarations)
}

fn session_over(declarations: Declarations) -> CheckedSession {
    CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

/// Run one checked session line with offers from `bound`. Their handlers
/// must ignore `host`, the `H` passed to dispatch.
fn checked(
    session: &mut CheckedSession,
    bound: &Provider<'_>,
    members: &[&str],
    host: &mut Provider<'_>,
    source: &str,
) -> Result<Result<Value, Fault>, RunError> {
    let mut declarations = Declarations::new();
    bound.register(&mut declarations).unwrap();
    let header = checked_declarations(&declarations);
    let offer_rows = bound.bind(&header, members).unwrap();
    let offers = Offers::new(header, offer_rows, OfferLimits::default());
    let Outcome::Done(report) = session.line(source) else {
        panic!("no file modules are used");
    };
    let code = report.unwrap().into_executable().expect("the line checks");
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(Rc::new(offers.unwrap()), None);
    machine.begin(&code, limits)?;
    loop {
        match machine.next_stop(limits)? {
            Stop::Request(_) => {
                let (call, result) =
                    machine.dispatch(host, limits)?.into_parts();
                let reply = result.map_err(|error| error.to_string());
                machine.answer(&call, Reply::Value(reply), limits)?;
            }
            Stop::Done(result) => return Ok(result),
            Stop::Before(_) | Stop::After(..) => {}
        }
    }
}

/// Serve with each provider bound in turn, the other one dispatched as H.
fn both<'a>(
    c: &mut Provider<'a>,
    rust: &mut Provider<'a>,
    mut check: impl FnMut(usize, &Provider<'a>, &mut Provider<'a>),
) {
    check(0, c, rust);
    check(1, rust, c);
}

fn bind_error(
    provider: &Provider<'_>,
    header: &CheckedDeclarations,
    name: &str,
    id: &str,
) -> String {
    match provider.bind::<()>(header, &[name]) {
        Err(error) => {
            assert_eq!(error.entry().unwrap().id, id);
            error.to_string()
        }
        Ok(_) => panic!("{name} must not bind"),
    }
}

#[test]
fn checked_entries_bind_the_exact_c_and_rust_descriptors() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    // C functions return complete by-value descriptors backed by static storage.
    let (c, wide) =
        unsafe { (proof_c_descriptor(), proof_c_wide_descriptor()) };
    let rust = rust_provider::descriptor();
    // Every descriptor refers to immutable static bytes and linked code.
    let (mut c, mut rust, wide) = unsafe {
        (
            Provider::new(&c).unwrap(),
            Provider::new(&rust).unwrap(),
            Provider::new(&wide).unwrap(),
        )
    };
    let calls = || (c_calls(), rust_provider::calls());
    let mut session = session(&c);
    let start = calls();

    // The selected member reaches only the bound descriptor, even when the
    // dispatched H is another Provider of the same Rust type.
    let source = "use proof.ops\nops.integer 42";
    assert_eq!(
        checked(&mut session, &c, &["integer"], &mut rust, source),
        Ok(Ok(Value::Int(42)))
    );
    assert_eq!(calls(), (start.0 + 1, start.1));
    assert_eq!(
        checked(&mut session, &rust, &["integer"], &mut c, source),
        Ok(Ok(Value::Int(42)))
    );
    assert_eq!(calls(), (start.0 + 1, start.1 + 1));

    // An unbound member refuses the whole run before any C call, including
    // the bound call that would come first.
    let before = calls();
    let source = "use proof.ops\n(ops.integer 1, ops.text \"x\")";
    both(&mut c, &mut rust, |_, bound, host| {
        let refused = checked(&mut session, bound, &["integer"], host, source);
        assert!(
            matches!(refused, Err(RunError::MissingMember { .. })),
            "{refused:?}"
        );
    });
    assert_eq!(calls(), before);

    // Bind-time refusals: tags outside the scalar ABI, a generic member, a
    // name the module does not declare, another module's member and a
    // header whose contract differs from the descriptor.
    let mut declarations = Declarations::new();
    wide.register(&mut declarations).unwrap();
    let wide_header = checked_declarations(&declarations);
    for (name, id) in [
        ("flag", "NAT054"),
        ("pair", "NAT054"),
        ("same", "NAT055"),
    ] {
        assert_eq!(
            bind_error(&wide, &wide_header, name, id),
            "unsupported native declaration type",
            "{name}"
        );
    }
    assert_eq!(
        wide.bind::<()>(&wide_header, &["integer"]).unwrap().len(),
        1
    );
    let not_member = "selected member is not one provider member";
    assert_eq!(
        bind_error(&wide, &wide_header, "missing", "NAT044"),
        not_member
    );
    assert_eq!(bind_error(&c, &wide_header, "integer", "NAT044"), not_member);
    let mut changed = Declarations::new();
    changed
        .module("proof.ops", "pub integer: String -> String")
        .unwrap();
    assert_eq!(
        bind_error(&c, &checked_declarations(&changed), "integer", "ADM030"),
        "selected member differs from the provider declarations"
    );
    assert_eq!(calls(), before);

    // Supported members give the legacy results; a provider Fault stays a
    // Host Fault, and a wrong-typed reply is refused before delivery.
    let all = [
        "unit", "integer", "float", "text", "choose", "fail", "wrong",
    ];
    let source = "use proof.ops\n(ops.unit (), ops.integer -9223372036854775808, ops.integer 9223372036854775807, ops.float -0.0, ops.text \"hé\\0x\", ops.choose 7 \"two args\", ops.float 1.25, ops.text \"\")";
    let expected = [
        run(&mut c, source, true).result.unwrap(),
        run(&mut rust, source, true).result.unwrap(),
    ];
    both(&mut c, &mut rust, |index, bound, host| {
        let Ok(Ok(actual)) = checked(&mut session, bound, &all, host, source)
        else {
            panic!("checked run");
        };
        assert_eq!(format!("{actual:?}"), format!("{:?}", expected[index]));
        let fault = checked(
            &mut session,
            bound,
            &all,
            host,
            "use proof.ops\nops.fail ()",
        )
        .unwrap()
        .unwrap_err();
        assert_eq!(fault.reason, Reason::Host("provider refused".into()));
        let wrong = checked(
            &mut session,
            bound,
            &all,
            host,
            "use proof.ops\nops.wrong ()",
        );
        assert!(matches!(wrong, Err(RunError::InvalidReply)), "{wrong:?}");
    });
    assert_eq!(calls(), (before.0 + 18, before.1 + 18));
}

/// Run one session line against `offers` until its first dispatch, and
/// return that handler's result.
fn first_dispatch(
    session: &mut CheckedSession,
    offers: &Rc<Offers<'_, (), Result<Value, Error>>>,
    source: &str,
) -> Result<Result<Value, Error>, RunError> {
    let Outcome::Done(report) = session.line(source) else {
        panic!("no file modules are used");
    };
    let code = report.unwrap().into_executable().expect("the line checks");
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(Rc::clone(offers), None);
    machine.begin(&code, limits)?;
    loop {
        if let Stop::Request(_) = machine.next_stop(limits)? {
            return Ok(machine.dispatch(&mut (), limits)?.into_parts().1);
        }
    }
}

/// An offer keeps its original declaration. If the checked declarations
/// have another member or contract at its selector, `Offers::new` refuses
/// the offer before any run can reach C.
#[test]
fn bound_entries_refuse_a_profile_from_another_interface() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    // The C function returns a complete by-value descriptor backed by static storage.
    let c = unsafe { proof_c_descriptor() };
    // The descriptor refers to immutable static bytes and linked code.
    let c = unsafe { Provider::new(&c).unwrap() };
    let mut declarations = Declarations::new();
    c.register(&mut declarations).unwrap();
    let bound = checked_declarations(&declarations);
    let api = include_str!("api.fipe");
    let header = |module: &str, source: &str| {
        let mut declarations = Declarations::new();
        declarations.module(module, source).unwrap();
        checked_declarations(&declarations)
    };
    let refused = |target: CheckedDeclarations, member: &str| {
        let offer_rows = c.bind::<()>(&bound, &[member]).unwrap();
        let selector = offer_rows[0].selector();
        assert!(target.declaration(selector).is_some(), "{member}");
        match Offers::new(target, offer_rows, OfferLimits::default()) {
            Err(error) => {
                assert_eq!(error, RunError::InvalidProfile { selector });
            }
            Ok(_) => panic!("{member} must be refused"),
        }
    };
    let before = c_calls();
    assert!(matches!(
        c.bind::<()>(&bound, &["integer", "integer"]),
        Err(Error::RepeatedMember(name)) if name == "integer"
    ));

    // Reordered: `text` takes the selector `integer` was bound at.
    let swapped = header(
        "proof.ops",
        "pub unit: () -> ()\npub text: String -> String\npub float: F64 -> F64\npub integer: Integer -> Integer\npub choose: Integer -> String -> String\npub fail: () -> Integer\npub wrong: () -> Integer\n",
    );
    let selector = c.bind::<()>(&bound, &["integer"]).unwrap()[0].selector();
    assert_eq!(swapped.members()[selector].member.name, "text");
    refused(swapped, "integer");

    // The two declarations swap places but have identical tags.
    // Only the label distinguishes `wrong` from the offered `fail`.
    let same_tags = header(
        "proof.ops",
        &api.replace(
            "pub fail: () -> Integer\npub wrong: () -> Integer",
            "pub wrong: () -> Integer\npub fail: () -> Integer",
        ),
    );
    let selector = c.bind::<()>(&bound, &["fail"]).unwrap()[0].selector();
    assert_eq!(same_tags.members()[selector].member.name, "wrong");
    refused(same_tags, "fail");

    // A changed contract at the same selector, which `bind` itself refuses,
    // and the same source under another module name.
    let changed = header(
        "proof.ops",
        &api.replace(
            "pub integer: Integer -> Integer",
            "pub integer: String -> String",
        ),
    );
    assert!(c.bind::<()>(&changed, &["integer"]).is_err());
    refused(changed, "integer");
    refused(header("other.ops", api), "integer");
    assert_eq!(c_calls(), before);
}

/// A range or `where` refinement alone is invisible at call time.
/// Both `bind` and `Offers::new` check the refined declarations before
/// any run can reach C.
#[test]
fn refinement_mismatch_is_refused_before_any_run() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    // The C function returns a complete by-value descriptor backed by static storage.
    let c = unsafe { proof_c_descriptor() };
    // The descriptor refers to immutable static bytes and linked code.
    let c = unsafe { Provider::new(&c).unwrap() };
    let mut declarations = Declarations::new();
    c.register(&mut declarations).unwrap();
    let bound = checked_declarations(&declarations);
    let before = c_calls();
    let api = include_str!("api.fipe");
    for refined in [
        api.replace("pub integer: Integer -> Integer", "pub integer: U8 -> U8"),
        api.replace(
            "pub integer: Integer -> Integer",
            "pub type Small: Integer where self < 10\npub integer: Small -> Small",
        ),
    ] {
        let mut narrowed = Declarations::new();
        narrowed.module("proof.ops", &refined).unwrap();
        let header = checked_declarations(&narrowed);
        assert_eq!(
            bind_error(&c, &header, "integer", "ADM030"),
            "selected member differs from the provider declarations"
        );
        // The provider's offer lacks the refinement, so `Offers::new`
        // refuses it against the refined declarations.
        let offer_rows = c.bind::<()>(&bound, &["integer"]).unwrap();
        let selector = offer_rows[0].selector();
        let refused =
            Offers::new(header.clone(), offer_rows, OfferLimits::default());
        assert!(
            matches!(refused, Err(RunError::InvalidProfile { selector: s }) if s == selector),
            "{refined}"
        );

        // Build offers from the same checked declarations, omitting the
        // refused member. Admission stops the run before any callback.
        let offer_rows = c.bind(&header, &["text"]).unwrap();
        let offers = Rc::new(
            Offers::new(header, offer_rows, OfferLimits::default()).unwrap(),
        );
        let mut session = session_over(narrowed);
        let refused = first_dispatch(
            &mut session,
            &offers,
            "use proof.ops\nops.integer 7",
        );
        assert!(
            matches!(refused, Err(RunError::MissingMember { .. })),
            "{refused:?}"
        );
    }
    assert_eq!(c_calls(), before);
}
