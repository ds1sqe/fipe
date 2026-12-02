use super::*;
use crate::vm::retained::{evaluate_prepared, install_meter, install_shapes};
use crate::{
    admission::RunLimits,
    embed::{Outcome, Reply, Request},
    value::Value,
};
use alloc::vec::Vec;

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
fn genuine_nested_call_projects_parameters_result_and_witnesses_once() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub echo: a -> a").unwrap();
    let module = crate::parse::parse(crate::lex::lex(
        "outer = x => { y => echo (x,y) }\n(outer 7) \"s\"",
    ))
    .unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let compiled = crate::compile::admission::compile(
        &unit,
        Rc::new(RunMeter::new(RunLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    let mut machine = crate::vm::Machine::new(None);
    let outcome = evaluate_prepared(
        &mut machine,
        &compiled.program,
        |machine, program, mapping| {
            install_shapes(
                machine,
                program,
                mapping,
                &compiled.shapes,
                &RunMeter::new(RunLimits::default()),
            )?;
            install_meter(
                machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            );
            Ok::<_, crate::admission::PrepareError>(())
        },
    )
    .unwrap();
    let Outcome::Request(Request::Call { arguments, .. }) = outcome else {
        panic!("real nested echo")
    };
    assert!(
        matches!(arguments.as_slice(),[Value::Tuple(parts)] if matches!(parts.as_slice(),[Value::Int(7),Value::Text(text)] if text.as_str()=="s"))
    );
    let program = machine.joined();
    let frame = machine
        .frames
        .iter()
        .rev()
        .find_map(|frame| {
            if let crate::vm::Frame::Body(frame) = frame {
                Some(frame)
            } else {
                None
            }
        })
        .unwrap();
    let site = (frame.body, frame.block);
    let shape = machine.admission_shapes[frame.body].as_ref().unwrap();
    let tables = program.tables.borrow();
    let prelude = crate::value::Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let string = prelude.string.unwrap();
    let pair = |ty: &Type| {
        assert!(
            matches!(ty,Type::Tuple(parts) if matches!(parts.as_slice(),[Type::Meaning {index:a,arguments:x},Type::Meaning {index:b,arguments:y}] if *a==integer && *b==string && x.is_empty() && y.is_empty()))
        );
    };
    let fuel = machine.charged();
    let projected = call_context(
        &program,
        &machine.admission_shapes,
        site,
        &frame.meanings,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    assert_eq!(projected.parameters().len(), 1);
    pair(&projected.parameters()[0]);
    pair(projected.result());
    assert_eq!(projected.witnesses().len(), 1);
    pair(&projected.witnesses()[0]);
    let (parameters, result, witnesses) = pending_shape(&machine).unwrap();
    assert_eq!(parameters.len(), 1);
    pair(&parameters[0]);
    pair(result);
    assert_eq!(witnesses.len(), 1);
    pair(&witnesses[0]);
    // Mechanical alias stress uses the genuine body's two original IDs;
    // it does not alter the live frame or manufacture a source inference.
    let body = &program.bodies[frame.body];
    let Type::Parameter(a) = shape.captures.0[0] else {
        panic!("original capture binder")
    };
    let Type::Parameter(b) = body.locals[1].ty else {
        panic!("original argument binder")
    };
    assert_ne!(a, b);
    assert_eq!(body.hidden.len() + shape.parameters.len(), 2);
    let mut aliases = Forest::default();
    for parameter in body.hidden.iter().chain(&shape.parameters) {
        aliases.0.push(if *parameter == a {
            Type::Parameter(b)
        } else {
            assert_eq!(*parameter, b);
            Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }
        });
    }
    let alias = call_context(
        &program,
        &machine.admission_shapes,
        site,
        &aliases.0,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let once = |ty: &Type| {
        assert!(
            matches!(ty,Type::Tuple(parts) if matches!(parts.as_slice(),[Type::Parameter(first),Type::Meaning {index,..}] if *first==b && *index==integer))
        );
    };
    once(&alias.parameters()[0]);
    once(alias.result());
    once(&alias.witnesses()[0]);
    assert_eq!(machine.charged(), fuel);
    drop(tables);
    let reply = arguments[0].clone();
    let Outcome::Done(Ok(Value::Tuple(done))) =
        machine.reply(&program, Reply::Value(Ok(reply.clone())))
    else {
        panic!("nested result")
    };
    assert!(
        matches!(done.as_slice(),[Value::Int(7),Value::Text(text)] if text.as_str()=="s")
    );
    let mut legacy = crate::vm::Machine::new(None);
    assert!(matches!(
        legacy.run(&compiled.program),
        Outcome::Request(Request::Call { .. })
    ));
    assert!(matches!(
        legacy.reply(&compiled.program, Reply::Value(Ok(reply))),
        Outcome::Done(Ok(Value::Tuple(_)))
    ));
    assert_eq!(
        machine.charged(),
        legacy.charged(),
        "metadata projection preserves original runtime fuel"
    );
}
