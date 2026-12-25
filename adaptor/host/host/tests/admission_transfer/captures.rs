//! Captured closures, resource exclusions and limits on captured values.

use super::*;

#[test]
fn captured_text_closure_returns_worker_result_on_destination_thread() {
    let packet = std::thread::spawn(|| {
        let mut source = session();
        let code = code(&mut source, "make: String -> (String -> String) = greeting => (suffix => greeting | concat suffix)\nmake \"hello\"");
        let mut machine = CheckedMachine::new(offers(), None);
        let result = machine.run(&code, RunLimits::default()).unwrap();
        assert!(matches!(result, Outcome::Done(Ok(Value::Function(_)))));
        let root = machine.retain_result().unwrap();
        machine.export(&root, TransferLimits::default()).unwrap()
    }).join().unwrap();
    std::thread::spawn(move || {
        let (mut machine, root) = unwrap_import(CheckedMachine::import(packet, offers(), None, TransferLimits::default()));
        assert!(matches!(machine.run_root(&root, Some(Value::text(" worker")), RunLimits::default()).unwrap(), Outcome::Done(Ok(Value::Text(text))) if &*text == "hello worker"));
    }).join().unwrap();
}

#[test]
fn nested_resources_refuse_but_unrelated_affine_globals_are_omitted() {
    const SIGNATURE: &str = "pub type resource File\npub open: () -> File";
    let calls = Rc::new(Cell::new(0));
    let domain = value::resource::ResourceDomain::new();
    let checked_declarations =
        CheckedDeclarations::check(&header(SIGNATURE), &[], Limits::default())
            .unwrap();
    let selector = checked_declarations
        .members()
        .iter()
        .position(|member| member.member.name == "open")
        .unwrap();
    let seen = Rc::clone(&calls);
    let offer = Offer::new(
        checked_declarations.declaration(selector).unwrap(),
        Transport::Value,
        move |&mut (), mut call: HostCall<'_>| {
            seen.set(seen.get() + 1);
            let ty = call.pending_resource_type().unwrap();
            Reply::Value(Ok(domain.issue(&ty, Rc::from(&b"owned-file"[..]))))
        },
    );
    let source_offers = Rc::new(
        Offers::new(checked_declarations, vec![offer], OfferLimits::default())
            .unwrap(),
    );
    let mut source = CheckedSession::new(
        header(SIGNATURE),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(source_offers, None);
    let first = code(&mut source, "use io\nowned = io.open ()\nowned");
    assert!(matches!(
        machine.run(&first, RunLimits::default()).unwrap(),
        Outcome::Request(_)
    ));
    assert_eq!(calls.get(), 0);
    let (call, reply) = machine
        .dispatch(&mut (), RunLimits::default())
        .unwrap()
        .into_parts();
    assert!(matches!(
        machine.reply(&call, reply, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Resource(_)))
    ));
    assert_eq!(calls.get(), 1);
    calls.set(0);
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    for text in [
        "nested = [[owned]]\nnested",
        "make = captured => (_ => captured)\nmake owned",
    ] {
        let code = code(&mut source, text);
        assert!(matches!(
            machine.run(&code, RunLimits::default()).unwrap(),
            Outcome::Done(Ok(_))
        ));
        let root = machine.retain_result().unwrap();
        assert!(matches!(
            machine.export(&root, limits),
            Err(TransferError::Affinity { .. })
        ));
        assert_eq!(calls.get(), 0, "refusal cannot call the issuer");
    }
    let code = code(&mut source, "pure: Integer -> Integer = n => n + 1\npure");
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let packet = machine.export(&root, limits).unwrap();
    let (destination, _root) =
        unwrap_import(CheckedMachine::import(packet, offers(), None, limits));
    assert!(
        destination
            .globals()
            .all(|(_, value)| !matches!(value, Value::Resource(_))),
        "omitted resources are unavailable"
    );
    assert_eq!(calls.get(), 0);
}

/// No float from a host is a NaN or an infinity, so none reaches an export.
/// The content of a packed value that a function holds is not compared, so
/// there one still does, and the export refuses it.
#[test]
fn host_nonfinite_values_refuse_both_captured_and_data_exports() {
    for (ty, value) in [
        ("F32", Value::F32(f32::NAN)),
        ("F32", Value::F32(f32::INFINITY)),
        ("F64", Value::F64(f64::NAN)),
        ("F64", Value::F64(f64::NEG_INFINITY)),
    ] {
        let mut source = session();
        let mut machine = CheckedMachine::new(offers(), None);
        let limits = RunLimits::default();
        let hold = format!("hold: {ty} -> (Integer -> {ty}) = x => (n => x)");
        let hold = code(&mut source, &format!("{hold}\nhold"));
        let _ = machine.run(&hold, limits).unwrap();
        let root = machine.retain_result().unwrap();
        assert!(matches!(
            machine.run_root(&root, Some(value.clone()), limits),
            Err(RunError::InputMismatch { .. })
        ));

        let made = format!("{{ x: Show = {{ v: {ty} = 1.5\nv }}\nk: Integer -> Show = n => x\nk }}");
        let made = code(&mut source, &made);
        let Outcome::Done(Ok(Value::Function(made))) =
            machine.run(&made, limits).unwrap()
        else {
            panic!("a function")
        };
        let mut function = value::Closure::clone(&made);
        for part in &mut function.captures {
            let Value::Packed(pack) = part else {
                panic!("a packed value")
            };
            let (source, target) = (pack.source_type(), pack.target_type());
            let pack = value::Packed::from_data(
                source.clone(),
                target.clone(),
                &value,
            );
            *part = Value::Packed(Rc::new(pack.unwrap()));
        }
        let function = Value::Function(Rc::new(function));
        let kept =
            "keep: (Integer -> Show) -> Vec<Integer -> Show> = f => [f]\nkeep";
        let shown = "call: (Integer -> Show) -> Show = f => f 1\ncall";
        for text in [kept, shown] {
            let code = code(&mut source, text);
            let outcome = machine
                .run_with_input(&code, function.clone(), limits)
                .unwrap();
            assert!(matches!(outcome, Outcome::Done(Ok(_))));
            let root = machine.retain_result().unwrap();
            assert!(matches!(
                machine.export(&root, TransferLimits::default()),
                Err(TransferError::InvalidPacket { .. })
            ));
        }
    }
}

#[test]
fn distinct_text_captures_fit_the_default_work_limit() {
    let mut source = session();
    let code = code(
        &mut source,
        "hold: Vec<String> -> (Integer -> Vec<String>) = xs => (n => xs)\nhold",
    );
    let mut machine = CheckedMachine::new(offers(), None);
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let hold = machine.retain_result().unwrap();
    let values = Value::seq(
        (0..10_000)
            .map(|index| Value::text(&index.to_string()))
            .collect(),
    );
    let outcome = machine
        .run_root(&hold, Some(values), RunLimits::default())
        .unwrap();
    assert!(matches!(&outcome, Outcome::Done(Ok(Value::Function(_)))));
    let root = machine.retain_result().unwrap();
    let packet = machine
        .export(
            &root,
            TransferLimits {
                allocations: 16 * 1024 * 1024 * 1024,
                ..TransferLimits::default()
            },
        )
        .unwrap();
    assert!(packet.charges().run.work < TransferLimits::default().run.work);
}
