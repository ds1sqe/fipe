//! Rust callbacks exercise the scalar C ABI; external C/backend proof is separate.
use fipe_base::token::Magnitude;
use fipe_check::check;
use fipe_embed::embed::{Outcome, Reply, Request};
use fipe_ffi::{abi, Error, Provider};
use fipe_hir::hir::Type;
use fipe_lex::lex::lex;
use fipe_mir::mir::Program;
use fipe_parse::parse::parse;
use fipe_semantic::decl::Declarations;
use fipe_value::value::{Reason, Value};
use fipe_vm::vm::{Fault, Machine};
use std::{cell::Cell, ffi::c_void, mem::size_of};

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static EMITTED: Cell<u32> = const { Cell::new(0) };
}

const DETAILS: &str = "café 名\r\n\t\0\u{b}\u{c}\u{85}\u{2028}\u{2029}end";

fn descriptor(source: &str) -> abi::Provider {
    abi::Provider {
        version: abi::VERSION,
        size: size_of::<abi::Provider>(),
        module: abi::Bytes::new(b"probe"),
        declarations: abi::Bytes::new(source.as_bytes()),
        call: Some(dispatch),
    }
}

fn provider(descriptor: &abi::Provider) -> Provider<'_> {
    // Fixtures keep descriptor/buffers/code alive and use stateless synchronous callbacks.
    unsafe { Provider::new(descriptor) }.unwrap()
}

fn program(provider: &Provider<'_>, source: &str) -> Program {
    let mut declarations = Declarations::new();
    provider.register(&mut declarations).unwrap();
    let text = format!("use probe\n{source}");
    let module = parse(lex(&text)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap_or_else(|errors| panic!("{text}: {errors:?}"));
    check::program(&unit)
}

fn request(program: &Program, preceding: &[Value]) -> Request {
    let mut machine = Machine::new(Some(10_000));
    let mut outcome = machine.run(program);
    for value in preceding {
        assert!(matches!(outcome, Outcome::Request(_)));
        outcome = machine.reply(program, Reply::Value(Ok(value.clone())));
    }
    match outcome {
        Outcome::Request(request) => request,
        other @ Outcome::Done(_) => panic!("expected request: {other:?}"),
    }
}

fn run(
    provider: &mut Provider<'_>,
    source: &str,
    authorized: bool,
) -> Result<Value, Fault> {
    let program = program(provider, source);
    let mut machine = Machine::new(Some(10_000));
    let mut outcome = machine.run(&program);
    loop {
        match outcome {
            Outcome::Done(result) => return result,
            Outcome::Request(request) => {
                let answer = if authorized {
                    provider
                        .call(&request, &program.tables.borrow())
                        .map_err(|error| error.to_string())
                } else {
                    Err(String::from("denied by driver"))
                };
                outcome = machine.reply(&program, Reply::Value(answer));
            }
        }
    }
}

fn contract<T>(result: Result<T, Error>, id: &str) -> String {
    let error = result.err().expect("expected a refusal");
    let entry = error.entry().unwrap();
    assert_eq!(entry.id, id);
    assert_eq!(error.kind(), Some(entry.kind));
    let line = error.diagnostic();
    assert!(line.starts_with(&format!("{}: ", entry.label())), "{line}");
    assert_eq!(line.lines().count(), 1);
    error.to_string()
}

fn tagged(tag: u32) -> abi::Value {
    abi::Value {
        tag,
        ..abi::Value::default()
    }
}

unsafe extern "C" fn dispatch(
    name: abi::Bytes,
    arguments: *const abi::Value,
    len: usize,
    emit: abi::Emit,
    context: *mut c_void,
) -> u32 {
    CALLS.with(|calls| calls.set(calls.get() + 1));
    // Adapter-owned label/array remain live throughout this synchronous call.
    let name = unsafe { std::slice::from_raw_parts(name.data, name.len) };
    let arguments = unsafe { std::slice::from_raw_parts(arguments, len) };
    let mut status = 0;
    let invalid_utf8 = [0xff];
    let value = match name {
        b"echo" if arguments.len() == 1 && arguments[0].tag <= abi::TEXT => {
            arguments[0]
        }
        b"sum"
            if arguments.len() == 2
                && arguments.iter().all(|v| v.tag == abi::INTEGER) =>
        {
            arguments[0]
                .integer
                .checked_add(arguments[1].integer)
                .map_or_else(
                    || {
                        status = 1;
                        abi::Value::text("sum overflow")
                    },
                    abi::Value::integer,
                )
        }
        b"zero" => abi::Value::integer(0),
        b"fault" => {
            status = 1;
            abi::Value::text("provider refused")
        }
        b"details" if arguments.is_empty() => {
            status = 1;
            abi::Value::text(DETAILS)
        }
        b"fault_number" => {
            status = 1;
            abi::Value::integer(1)
        }
        b"unknown_status" => {
            status = 8;
            abi::Value::default()
        }
        b"wrong" => abi::Value::text("not an integer"),
        b"nan" => abi::Value::float(f64::NAN),
        b"infinite" => abi::Value::float(f64::INFINITY),
        b"invalid_utf8" => abi::Value {
            tag: abi::TEXT,
            bytes: abi::Bytes::new(&invalid_utf8),
            ..abi::Value::default()
        },
        b"empty_text" => tagged(abi::TEXT),
        b"old_bytes" => tagged(4),
        b"old_sequence" => tagged(5),
        b"old_tuple" => tagged(6),
        b"old_record" => tagged(7),
        b"unknown_tag" => tagged(99),
        b"owned_text" => {
            let text = String::from("copied while the provider owns it");
            let value = abi::Value::text(&text);
            EMITTED.set(unsafe { emit(context, &raw const value) });
            return 0;
        }
        _ => {
            status = 1;
            abi::Value::text("unknown function or arguments")
        }
    };
    // All reply data is still live; malformed cases exercise defined metadata errors.
    EMITTED.set(unsafe { emit(context, &raw const value) });
    status
}

#[test]
fn checked_scalars_round_trip_without_coercion() {
    for (ty, expression, expected) in [
        ("()", "()", Value::Unit),
        ("Integer", "-9223372036854775808", Value::Int(i64::MIN)),
        ("Integer", "9223372036854775807", Value::Int(i64::MAX)),
        ("I64", "7", Value::Int(7)),
        ("F64", "2.5", Value::F64(2.5)),
        ("String", "\"한\\0é\"", Value::text("한\0é")),
    ] {
        let source = format!("pub echo: {ty} -> {ty}");
        let descriptor = descriptor(&source);
        let mut provider = provider(&descriptor);
        assert_eq!(provider.module(), "probe");
        assert_eq!(provider.declarations(), source);
        assert_eq!(
            run(&mut provider, &format!("probe.echo {expression}"), true),
            Ok(expected)
        );
    }
    let descriptor = descriptor("pub echo: F64 -> F64");
    let Value::F64(zero) =
        run(&mut provider(&descriptor), "probe.echo -0.0", true).unwrap()
    else {
        panic!("F64 reply");
    };
    assert_eq!(zero.to_bits(), (-0.0_f64).to_bits());
    let descriptor = self::descriptor(
        "pub zero: Integer\npub sum: Integer -> Integer -> Integer",
    );
    let mut provider = provider(&descriptor);
    assert_eq!(run(&mut provider, "probe.zero", true), Ok(Value::Int(0)));
    assert_eq!(
        run(&mut provider, "probe.sum 7 8", true),
        Ok(Value::Int(15))
    );
}

#[test]
fn integer_range_and_driver_denial_prevent_native_side_effects() {
    let descriptor = descriptor("pub echo: Integer -> Integer");
    let mut provider = provider(&descriptor);
    for number in ["9223372036854775808", "-9223372036854775809"] {
        CALLS.set(0);
        let fault = run(&mut provider, &format!("probe.echo {number}"), true)
            .unwrap_err();
        assert_eq!(
            fault.reason,
            Reason::Host("native Integer argument exceeds i64 range".into())
        );
        assert_eq!(CALLS.get(), 0);
    }
    CALLS.set(0);
    assert!(run(&mut provider, "probe.echo 1", false).is_err());
    assert_eq!(CALLS.get(), 0);
    assert_eq!(run(&mut provider, "probe.echo 1", true), Ok(Value::Int(1)));
    assert_eq!(CALLS.get(), 1);
}

#[test]
fn opaque_inputs_outputs_and_shadowed_primitive_names_never_reach_native_code()
{
    let descriptor = descriptor("pub type Handle\npub handle: Handle\npub id: Handle -> Integer\npub make: Integer -> Handle");
    let mut provider = provider(&descriptor);
    for backing in [Value::text("opaque token"), Value::Int(42)] {
        let program = program(&provider, "probe.id probe.handle");
        let request = request(&program, &[backing]);
        CALLS.set(0);
        assert!(contract(
            provider.call(&request, &program.tables.borrow()),
            "NAT054"
        )
        .contains("declaration type"));
        assert_eq!(CALLS.get(), 0);
    }
    for source in ["probe.handle", "probe.make 1"] {
        CALLS.set(0);
        assert!(run(&mut provider, source, true).is_err());
        assert_eq!(CALLS.get(), 0);
    }
    for name in ["Integer", "F64", "String"] {
        let source = format!(
            "pub type {name}\npub input: {name}\npub echo: {name} -> {name}"
        );
        let descriptor = self::descriptor(&source);
        let mut provider = self::provider(&descriptor);
        let program = program(&provider, "probe.echo probe.input");
        let request = request(&program, &[Value::text("host value")]);
        CALLS.set(0);
        assert!(provider.call(&request, &program.tables.borrow()).is_err());
        assert_eq!(CALLS.get(), 0);
    }
}

#[test]
fn checked_structured_f32_and_higher_order_calls_are_refused() {
    for (declarations, source) in [
        (
            "pub echo: (Integer * Integer) -> Integer",
            "probe.echo (1, 2)",
        ),
        ("pub echo: Vec<Integer> -> Integer", "probe.echo [1, 2]"),
        (
            "pub type Point { pub x: Integer }\npub echo: Point -> Integer",
            "probe.echo (probe.Point 1)",
        ),
        ("pub echo: F32 -> Integer", "x: F32 = 1.0\nprobe.echo x"),
        (
            "pub echo: (Integer -> Integer) -> Integer",
            "probe.echo (x => x)",
        ),
        ("pub zero: F32", "probe.zero"),
        ("pub echo: Integer -> (Integer * Integer)", "probe.echo 1"),
    ] {
        let descriptor = descriptor(declarations);
        let mut provider = provider(&descriptor);
        CALLS.set(0);
        assert!(run(&mut provider, source, true).is_err(), "{source}");
        assert_eq!(CALLS.get(), 0);
    }
}

#[test]
fn malformed_requests_and_unresolved_types_are_refused_before_invocation() {
    let descriptor = descriptor("pub echo: Integer -> Integer");
    let mut provider = provider(&descriptor);
    let program = program(&provider, "probe.echo 1");
    let original = request(&program, &[]);
    let tables = program.tables.borrow();
    let Request::Call { declaration, .. } = &original else {
        panic!("call")
    };
    let original_declaration = *declaration;
    for ty in [
        Type::Parameter(0),
        Type::Session(0),
        Type::Number(Magnitude::from(1_u64)),
        Type::Tuple(vec![]),
        Type::Array {
            element: Box::new(Type::Unit),
            length: Box::new(Type::Number(Magnitude::from(0_u64))),
        },
        Type::Packed(vec![]),
        Type::All(vec![]),
        Type::Not(Box::new(Type::Unit)),
        Type::Sum(vec![]),
    ] {
        let mut changed = tables.clone();
        changed.declarations[*declaration].ty = ty;
        CALLS.set(0);
        assert!(provider.call(&original, &changed).is_err());
        assert_eq!(CALLS.get(), 0);
    }
    let mut changed = tables.clone();
    let Type::Function { parameter, .. } =
        &mut changed.declarations[original_declaration].ty
    else {
        panic!("function signature");
    };
    let Type::Meaning { arguments, .. } = &mut **parameter else {
        panic!("Integer meaning");
    };
    arguments.push(Type::Unit);
    assert!(provider.call(&original, &changed).is_err());
    let mut changed = tables.clone();
    changed.meanings.clear();
    assert!(provider.call(&original, &changed).is_err());
    for arguments in [
        vec![],
        vec![Value::Int(1), Value::Int(2)],
        vec![Value::text("wrong")],
        vec![Value::F64(f64::NAN)],
    ] {
        let mut changed = original.clone();
        let Request::Call {
            arguments: actual, ..
        } = &mut changed
        else {
            panic!("call")
        };
        *actual = arguments;
        CALLS.set(0);
        assert!(provider.call(&changed, &tables).is_err());
        assert_eq!(CALLS.get(), 0);
    }
    let mut wrong = original.clone();
    let Request::Call { declaration, .. } = &mut wrong else {
        panic!("call")
    };
    *declaration = usize::MAX;
    assert_eq!(
        contract(provider.call(&wrong, &tables), "NAT045"),
        "unknown host declaration"
    );
    let mut changed = tables.clone();
    let namespace = changed.declarations[original_declaration].namespace;
    changed.namespaces[namespace] = String::from("other");
    assert!(contract(provider.call(&original, &changed), "NAT047")
        .contains("different provider"));
    assert!(provider
        .call(
            &Request::File {
                stem: String::from("probe")
            },
            &tables
        )
        .is_err());
}

#[test]
fn descriptor_validation_and_duplicate_registration_precede_calls() {
    let source = "pub zero: Integer";
    let mut descriptor = descriptor(source);
    CALLS.set(0);
    descriptor.version = 1;
    let mut several = descriptor;
    several.size -= 1;
    several.call = None;
    assert!(matches!(
        unsafe { Provider::new(&several) },
        Err(Error::Version(1))
    ));
    several.version = abi::VERSION;
    assert!(matches!(
        unsafe { Provider::new(&several) },
        Err(Error::DescriptorSize(_))
    ));
    assert!(contract(unsafe { Provider::new(&descriptor) }, "NAT038")
        .contains("version or size"));
    descriptor.version = abi::VERSION;
    descriptor.size -= 1;
    assert!(contract(unsafe { Provider::new(&descriptor) }, "NAT039")
        .contains("version or size"));
    descriptor.size = size_of::<abi::Provider>();
    descriptor.call = None;
    assert!(contract(unsafe { Provider::new(&descriptor) }, "NAT040")
        .contains("no call function"));
    descriptor.call = Some(dispatch);
    let bytes = abi::Bytes::new(&[0xff]);
    descriptor.module = bytes;
    assert_eq!(
        contract(unsafe { Provider::new(&descriptor) }, "NAT059"),
        "native text is not UTF-8"
    );
    descriptor.module = abi::Bytes::new(b"probe");
    descriptor.declarations = bytes;
    assert_eq!(
        contract(unsafe { Provider::new(&descriptor) }, "NAT059"),
        "native text is not UTF-8"
    );
    descriptor.declarations = abi::Bytes::default();
    assert!(unsafe { Provider::new(&descriptor) }.is_ok());
    descriptor.declarations = abi::Bytes::new(source.as_bytes());
    let provider = provider(&descriptor);
    let mut declarations = Declarations::new();
    provider.register(&mut declarations).unwrap();
    assert!(contract(provider.register(&mut declarations), "NAT041")
        .contains("already registered"));
    assert_eq!(CALLS.get(), 0);
}

#[test]
fn malformed_scalar_replies_have_explicit_contract_failures() {
    let invalid_tag = "unknown native tag or nonfinite float";
    // Reply counts and buffer metadata are checked directly in the
    // library so that each callback emits once from live storage.
    for (name, id, expected) in [
        ("nan", "NAT063", invalid_tag),
        ("infinite", "NAT063", invalid_tag),
        ("invalid_utf8", "NAT059", "native text is not UTF-8"),
        ("unknown_status", "NAT053", "unknown provider call status"),
        ("fault_number", "NAT052", "a host Fault must be UTF-8 text"),
        ("old_bytes", "NAT064", invalid_tag),
        ("old_sequence", "NAT064", invalid_tag),
        ("old_tuple", "NAT064", invalid_tag),
        ("old_record", "NAT064", invalid_tag),
        ("unknown_tag", "NAT064", invalid_tag),
    ] {
        let source = format!("pub {name}: Integer");
        let descriptor = descriptor(&source);
        let mut provider = provider(&descriptor);
        let program = program(&provider, &format!("probe.{name}"));
        let request = request(&program, &[]);
        CALLS.set(0);
        assert_eq!(
            contract(provider.call(&request, &program.tables.borrow()), id),
            expected,
            "{name}"
        );
        assert_eq!(CALLS.get(), 1, "{name}");
        let refused = matches!(id, "NAT059" | "NAT063" | "NAT064");
        assert_eq!(EMITTED.get(), u32::from(refused), "{name}");
    }
    let descriptor =
        descriptor("pub empty_text: String\npub owned_text: String");
    let mut provider = provider(&descriptor);
    CALLS.set(0);
    assert_eq!(
        run(&mut provider, "probe.empty_text", true),
        Ok(Value::text(""))
    );
    assert_eq!(CALLS.get(), 1);
    assert_eq!(EMITTED.get(), 0);
    assert_eq!(
        run(&mut provider, "probe.owned_text", true),
        Ok(Value::text("copied while the provider owns it"))
    );
    assert_eq!(CALLS.get(), 2);
}

#[test]
fn wrong_scalar_and_provider_faults_keep_the_original_call_location() {
    for (name, expected) in [
        ("wrong", "the reply is not an Integer"),
        ("fault", "provider refused"),
    ] {
        let source = format!("pub {name}: Integer");
        let descriptor = descriptor(&source);
        let fault =
            run(&mut provider(&descriptor), &format!("probe.{name}"), true)
                .unwrap_err();
        assert_eq!(fault.reason, Reason::Host(String::from(expected)));
        assert_eq!(fault.span.start, "use probe\n".len());
        assert_eq!(fault.span.end, format!("use probe\nprobe.{name}").len());
    }
}

#[test]
fn nonfinite_float_arguments_are_rejected_before_invocation() {
    let descriptor = descriptor("pub echo: F64 -> F64");
    let mut provider = provider(&descriptor);
    let program = program(&provider, "probe.echo 1.0");
    for number in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut request = request(&program, &[]);
        let Request::Call { arguments, .. } = &mut request else {
            panic!("call")
        };
        arguments[0] = Value::F64(number);
        CALLS.set(0);
        assert_eq!(
            contract(
                provider.call(&request, &program.tables.borrow()),
                "NAT061"
            ),
            "invalid native scalar argument"
        );
        assert_eq!(CALLS.get(), 0);
    }
}

fn genuine_resource(program: &Program) -> Value {
    use fipe_value::value::resource::{ResourceDomain, ResourceType};
    use std::rc::Rc;

    let ty =
        ResourceType::registered(&program.tables.borrow(), "probe", "Handle")
            .expect("live checked resource declaration");
    let domain = ResourceDomain::new();
    let value = domain.issue(&ty, Rc::from(&b"private-entry"[..]));
    let Value::Resource(reference) = &value else {
        panic!("genuine resource")
    };
    assert_eq!(reference.resource_type(), &ty);
    assert_eq!(reference.domain(), &domain);
    value
}

const RESOURCE_DECLARATIONS: &str = "pub type resource Handle\npub input: Handle\npub marked: Handle -> Integer\npub composite: Vec<Handle> -> Integer\npub make: Integer -> Handle\npub echo: Integer -> Integer";

#[test]
fn genuine_resource_arguments_never_reach_a_scalar_callback() {
    use std::rc::Rc;

    let descriptor = descriptor(RESOURCE_DECLARATIONS);
    let mut provider = provider(&descriptor);
    let program = program(&provider, "r = probe.input\nprobe.echo 7");
    assert!(program.tables.borrow().has_resources);
    let resource = genuine_resource(&program);
    // This must execute input and reach echo through the actual checked VM path.
    let original = request(&program, std::slice::from_ref(&resource));
    let Request::Call {
        declaration,
        arguments,
        ..
    } = &original
    else {
        panic!("echo call")
    };
    let tables = program.tables.borrow();
    let declared = &tables.declarations[*declaration];
    assert_eq!(tables.namespaces[declared.namespace], "probe");
    assert_eq!(declared.label, "echo");
    assert_eq!(arguments, &[Value::Int(7)]);
    for invalid in [
        resource.clone(),
        Value::Seq(Rc::new(vec![resource.clone()])),
        Value::Tuple(Rc::new(vec![resource])),
    ] {
        let mut changed = original.clone();
        let Request::Call { arguments, .. } = &mut changed else {
            panic!("echo call")
        };
        arguments[0] = invalid;
        CALLS.set(0);
        assert_eq!(
            contract(provider.call(&changed, &tables), "NAT062"),
            "invalid native scalar argument"
        );
        assert_eq!(CALLS.get(), 0);
    }
    // Mandatory positive: the checked marker is present, yet scalar echo works.
    CALLS.set(0);
    assert_eq!(provider.call(&original, &tables).unwrap(), Value::Int(7));
    assert_eq!(CALLS.get(), 1);
}

#[test]
fn genuine_resource_parameter_signatures_refuse_before_callbacks() {
    let descriptor = descriptor(RESOURCE_DECLARATIONS);
    let mut provider = provider(&descriptor);
    for (source, label, container) in [
        ("probe.marked probe.input", "marked", false),
        ("probe.composite [probe.input]", "composite", true),
    ] {
        let program = program(&provider, source);
        let resource = genuine_resource(&program);
        let request = request(&program, std::slice::from_ref(&resource));
        let Request::Call {
            declaration,
            arguments,
            ..
        } = &request
        else {
            panic!("resource parameter call")
        };
        let tables = program.tables.borrow();
        let declared = &tables.declarations[*declaration];
        assert_eq!(tables.namespaces[declared.namespace], "probe");
        assert_eq!(declared.label, label);
        assert_eq!(arguments.len(), 1);
        if container {
            assert!(
                matches!(&arguments[0], Value::Seq(parts) if parts.as_slice() == [resource])
            );
        } else {
            assert_eq!(arguments[0], resource);
        }
        CALLS.set(0);
        assert_eq!(
            contract(provider.call(&request, &tables), "NAT054"),
            "unsupported native declaration type",
            "{label}"
        );
        assert_eq!(CALLS.get(), 0, "{label}");
    }
}

#[test]
fn resource_results_refuse_but_unused_markers_allow_scalar_callbacks() {
    let descriptor = descriptor(RESOURCE_DECLARATIONS);
    let mut provider = provider(&descriptor);
    let program = program(&provider, "probe.make 7");
    let request = request(&program, &[]);
    let Request::Call {
        declaration,
        arguments,
        ..
    } = &request
    else {
        panic!("resource result call")
    };
    let tables = program.tables.borrow();
    let declared = &tables.declarations[*declaration];
    assert_eq!(tables.namespaces[declared.namespace], "probe");
    assert_eq!(declared.label, "make");
    assert_eq!(arguments, &[Value::Int(7)]);
    let Type::Function { result, .. } = &declared.ty else {
        panic!("one-parameter function")
    };
    let Type::Meaning { index, arguments } = result.as_ref() else {
        panic!("nominal resource result")
    };
    assert!(arguments.is_empty());
    assert!(tables.meanings[*index].resource);
    assert_eq!(tables.meanings[*index].label, "Handle");
    CALLS.set(0);
    assert_eq!(
        contract(provider.call(&request, &tables), "NAT054"),
        "unsupported native declaration type"
    );
    assert_eq!(CALLS.get(), 0);
    drop(tables);
    // No registered lookup or materialization assumption for the unused marker.
    CALLS.set(0);
    assert_eq!(run(&mut provider, "probe.echo 7", true), Ok(Value::Int(7)));
    assert_eq!(CALLS.get(), 1);
}

#[test]
fn provider_declarations_report_each_site_and_name_a_conflicting_module() {
    let repeated = descriptor("x = 1\nx = 2\nx = 3");
    // The descriptor borrows a string literal and uses the fixture callback.
    let error = unsafe { Provider::new(&repeated) }.err().unwrap();
    assert_eq!(
        error.to_string(),
        "invalid provider declarations: probe:2:1: error[DCL008] decl.duplicate: already declared: first declared at 1:1\n\
         probe:3:1: error[DCL008] decl.duplicate: already declared: first declared at 1:1"
    );

    let mut declarations = Declarations::new();
    declarations.module("a", "pub b: Integer").unwrap();
    let mut child = descriptor("");
    child.module = abi::Bytes::new(b"a.b");
    let error = provider(&child).register(&mut declarations).unwrap_err();
    assert_eq!(
        error.to_string(),
        "invalid provider declarations: a.b: error[DCL002] decl.module-conflict: host submodule `a.b` conflicts with a declared value"
    );
}

#[test]
fn provider_checks_keep_each_declaration_reason() {
    use fipe_base::error::Kind;
    let source = "x = 1\nx = 2\n3";
    let descriptor = descriptor(source);
    let error = unsafe { Provider::new(&descriptor) }.err().unwrap();
    let Error::Declarations {
        module,
        source: original,
        errors,
    } = &error
    else {
        panic!("declarations");
    };
    assert_eq!(module, "probe");
    assert_eq!(original, source);
    assert_eq!(errors.len(), 2);
    assert_eq!(error.entry().unwrap().id, "DCL008");
    assert_eq!(error.kind(), Some(Kind::Name));
    assert_eq!(error.diagnostic(),
        "invalid provider declarations: probe:2:1: error[DCL008] decl.duplicate: already declared: first declared at 1:1\n\
         probe:3:1: error[DCL006] decl.not-declaration: not a declaration or `name = value`");

    let syntax = self::descriptor("x = )");
    let error = unsafe { Provider::new(&syntax) }.err().unwrap();
    assert_eq!(error.entry().unwrap().id, "SYN002");
    assert_eq!(error.kind(), Some(Kind::Syntax));
    assert_eq!(error.diagnostic(),
        "invalid provider declarations: probe:1:5: error[SYN002] syntax.expected: expected an expression");

    let error = Error::Declarations {
        module: "x é\n".into(),
        source: String::new(),
        errors: vec![],
    };
    assert_eq!(error.entry(), None);
    assert_eq!(error.kind(), None);
    assert_eq!(
        error.diagnostic(),
        r"no declaration diagnostics for `x é\n`"
    );
}

#[test]
fn provider_binding_delegates_declaration_checks_and_comparisons() {
    use fipe_base::meter::declarations;
    use fipe_host_contract::CheckedDeclarations;
    let mut declarations = Declarations::new();
    declarations
        .module("probe", "pub echo: Integer -> Integer")
        .unwrap();
    let checked = CheckedDeclarations::check(
        &declarations,
        &[],
        declarations::Limits::default(),
    )
    .unwrap();
    CALLS.set(0);
    for (source, id) in [
        ("pub echo: Missing -> Integer", "ADM028"),
        ("pub zero: Integer", "ADM029"),
        ("pub echo: String -> String", "ADM030"),
    ] {
        let descriptor = descriptor(source);
        let error = provider(&descriptor)
            .bind::<()>(&checked, &["echo"])
            .err()
            .unwrap();
        let cause = match &error {
            Error::Check(cause) if id == "ADM028" => cause,
            Error::Compatibility(cause) if id != "ADM028" => cause,
            _ => panic!("expected a declaration check"),
        };
        assert_eq!(cause.entry().id, id);
        assert_eq!(error.entry(), Some(cause.entry()));
        assert_eq!(error.kind(), Some(cause.kind()));
        assert_eq!(error.diagnostic(), cause.diagnostic().to_string());
        let repeated = provider(&descriptor)
            .bind::<()>(&checked, &["echo", "echo"])
            .err()
            .unwrap();
        let first = if id == "ADM028" { id } else { "NAT043" };
        assert_eq!(repeated.entry().unwrap().id, first);
    }
    assert_eq!(CALLS.get(), 0);
}

#[test]
fn binding_selects_external_members_of_the_registered_module() {
    use fipe_base::meter::declarations::Limits;
    use fipe_host_contract::CheckedDeclarations;
    let mut d = descriptor(
        "pub echo: Integer -> Integer\n\
         pub same: a -> a\n\
         pub type Doc\n\
         impl Doc {inspect: (self: Doc) -> Integer}\n\
         local = 1",
    );
    d.module = abi::Bytes::new(b"main");
    let provider = provider(&d);
    CALLS.set(0);
    let mut declarations = Declarations::new();
    provider.register(&mut declarations).unwrap();
    declarations
        .module("elsewhere", "pub another: Integer")
        .unwrap();
    let checked =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    assert!(checked
        .members()
        .iter()
        .any(|row| row.member.name == "inspect" && row.member.owner.is_some()));
    assert_eq!(provider.bind::<()>(&checked, &["echo"]).unwrap().len(), 1);
    assert_eq!(
        contract(provider.bind::<()>(&checked, &["echo", "echo"]), "NAT043"),
        "selected member is named twice"
    );
    assert_eq!(
        contract(provider.bind::<()>(&checked, &["same"]), "NAT055"),
        "unsupported native declaration type"
    );
    for name in ["absent", "inspect", "another", "local"] {
        assert_eq!(
            contract(provider.bind::<()>(&checked, &[name]), "NAT044"),
            "selected member is not one provider member"
        );
    }
    let name = "café 名\n\t\u{2028}";
    let error = provider.bind::<()>(&checked, &[name]).err().unwrap();
    assert!(
        matches!(&error, Error::MemberSelection { module, member } if module == "main" && member == name)
    );
    assert_eq!(
        error.diagnostic(),
        r"error[NAT044] native.provider-member: `café 名\n\t\u{2028}` does not select exactly one external member of `main`"
    );
    assert_eq!(CALLS.get(), 0);
}

#[test]
fn the_provider_message_is_one_diagnostic_and_an_unchanged_reply() {
    let descriptor = descriptor("pub details: Integer");
    let mut provider = provider(&descriptor);
    let program = program(&provider, "probe.details");
    let mut machine = Machine::new(Some(10_000));
    let Outcome::Request(request) = machine.run(&program) else {
        panic!("request");
    };
    CALLS.set(0);
    let error = provider
        .call(&request, &program.tables.borrow())
        .unwrap_err();
    assert_eq!(CALLS.get(), 1);
    assert_eq!(EMITTED.get(), 0);
    assert!(matches!(&error, Error::Host(message) if message == DETAILS));
    assert_eq!(
        error.diagnostic(),
        r"error[NAT051] native.provider-fault: café 名\r\n\t\u{0}\u{b}\u{c}\u{85}\u{2028}\u{2029}end"
    );
    let reply = Reply::Value(Err(error.to_string()));
    assert_eq!(reply, Reply::Value(Err(DETAILS.into())));
    let Outcome::Done(Err(fault)) = machine.reply(&program, reply) else {
        panic!("host fault");
    };
    assert_eq!(fault.reason, Reason::Host(DETAILS.into()));
}

#[test]
fn call_arguments_and_provider_names_keep_their_details() {
    use fipe_value::value::BigInt;
    use std::rc::Rc;
    let descriptor = descriptor("pub echo: Integer -> Integer");
    let mut provider = provider(&descriptor);
    let program = program(&provider, "probe.echo 7");
    let tables = program.tables.borrow();
    let original = request(&program, &[]);
    let Request::Call { declaration, .. } = &original else {
        panic!("call");
    };
    CALLS.set(0);
    let file = Request::File {
        stem: "名 x\n".into(),
    };
    let error = provider.call(&file, &tables).unwrap_err();
    assert_eq!(
        error.diagnostic(),
        r"error[NAT042] native.file-request: a provider cannot answer the file request for `名 x\n`"
    );
    assert_eq!(
        error.to_string(),
        "a provider answers calls, not file requests"
    );
    let mut changed = tables.clone();
    let namespace = changed.declarations[*declaration].namespace;
    changed.namespaces[namespace] = "x é\u{2029}".into();
    let error = provider.call(&original, &changed).unwrap_err();
    assert_eq!(
        error.diagnostic(),
        r"error[NAT047] native.provider-module: the call names module `x é\u{2029}` but this provider serves `probe`"
    );
    changed.declarations[*declaration].namespace = usize::MAX;
    assert_eq!(
        contract(provider.call(&original, &changed), "NAT046"),
        "call belongs to a different provider"
    );
    let call = |arguments| Request::Call {
        declaration: *declaration,
        arguments,
        environment: vec![],
    };
    assert_eq!(
        contract(provider.call(&call(vec![]), &tables), "NAT048"),
        "wrong native argument count"
    );
    let error = provider
        .call(&call(vec![Value::text("7")]), &tables)
        .unwrap_err();
    assert_eq!(error.diagnostic(), "error[NAT062] native.argument-type: expected an argument of type Integer, received String");
    assert_eq!(error.to_string(), "invalid native scalar argument");
    // With an Integer parameter, even a nonfinite F64 has the wrong type.
    let error = provider
        .call(&call(vec![Value::F64(f64::NAN)]), &tables)
        .unwrap_err();
    assert!(matches!(
        error,
        Error::ArgumentType {
            expected: "Integer",
            actual: "F64"
        }
    ));
    for integer in [
        Value::integer(false, Magnitude::from(1_u64 << 63)),
        Value::integer(true, Magnitude::from((1_u64 << 63) + 1)),
        Value::Big(Rc::new(BigInt {
            negative: false,
            magnitude: Magnitude::from(7_u64),
        })),
    ] {
        assert!(matches!(integer, Value::Big(_)));
        let error = provider.call(&call(vec![integer]), &tables).unwrap_err();
        assert_eq!(error.diagnostic(), "error[NAT060] native.integer-form: the native Integer argument uses Value::Big, which the scalar ABI cannot carry");
        assert_eq!(
            error.to_string(),
            "native Integer argument exceeds i64 range"
        );
    }
    assert_eq!(CALLS.get(), 0);
    for value in [i64::MIN, 7, i64::MAX] {
        let integer =
            Value::integer(value < 0, Magnitude::from(value.unsigned_abs()));
        assert_eq!(integer, Value::Int(value));
        assert_eq!(
            provider.call(&call(vec![integer]), &tables).unwrap(),
            Value::Int(value)
        );
    }
    assert_eq!(CALLS.get(), 3);
}
