use crate::{compile::admission::compile, hir, meter::RunMeter, mir};
use alloc::{rc::Rc, vec::Vec};
#[test]
fn original_generic_calls_retain_each_actual_formal_type() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub type Phantom<T> { value: Bool }\npub echo: a -> a\npub accept: Phantom<a> -> Integer").unwrap();
    let source = "use host\nx: Integer = host.echo 1\ny: String = host.echo \"x\"\np: host.Phantom<Integer> = host.Phantom\nq: host.Phantom<String> = host.Phantom\nhost.accept p\nhost.accept q\n(x, y)";
    let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let compiled = compile(
        &unit,
        Rc::new(RunMeter::new(crate::meter::ProducerLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    let tables = compiled.program.tables.borrow();
    let mut echoed = Vec::new();
    let mut accepted = Vec::new();
    for (body, shape) in compiled.program.bodies.iter().zip(&compiled.shapes) {
        for call in &shape.calls {
            let (block, parameters) = (&call.block, &call.parameters);
            let mir::Terminator::Call {
                callee: mir::Callee::Host(declaration),
                args,
                ..
            } = &body.blocks[*block].terminator
            else {
                continue;
            };
            assert_eq!(args.len(), parameters.0.len());
            match tables.declarations[*declaration].label.as_str() {
                "echo" => echoed.push(&parameters.0[0]),
                "accept" => accepted.push(&parameters.0[0]),
                _ => {}
            }
        }
    }
    let named = |ty: &hir::Type| match ty {
        hir::Type::Meaning { index, .. } => {
            tables.meanings[*index].label.as_str()
        }
        _ => panic!("concrete source formal: {ty:?}"),
    };
    assert_eq!(
        echoed.iter().map(|ty| named(ty)).collect::<Vec<_>>(),
        ["Integer", "String"]
    );
    let arguments: Vec<_> = accepted
        .iter()
        .map(|ty| match ty {
            hir::Type::Meaning { arguments, .. } => named(&arguments[0]),
            _ => panic!("source phantom formal"),
        })
        .collect();
    assert_eq!(arguments, ["Integer", "String"]);
}
