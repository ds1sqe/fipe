use crate::{
    compile::admission::compile,
    hir,
    meter::{ProducerLimits, RunMeter},
};
use alloc::rc::Rc;

#[test]
fn original_function_and_value_thunk_capture_shapes() {
    for source in [
        "make = x => { y => (x, y) }\nf = make 1\nf 2",
        "add = x y => x + y\nf = add 1\nf 2",
        "type Point { x: Integer, y: Integer }\np = Point { x: 1, y: 2 }\np.x",
    ] {
        let declarations = crate::decl::Declarations::new();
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
            Rc::new(RunMeter::new(ProducerLimits::default())),
            crate::capture::requirements,
        )
        .unwrap();
        assert_eq!(compiled.shapes.len(), compiled.program.bodies.len());
        for (body, shape) in
            compiled.program.bodies.iter().zip(&compiled.shapes)
        {
            assert_eq!(shape.captures.0.len(), body.captures);
            assert_eq!(shape.roles.len(), body.hidden.len());
            assert_eq!(shape.source_node, body.node);
            let mut ty = &shape.callable.0[0];
            for parameter in &body.locals[1..=body.arity] {
                let hir::Type::Function {
                    parameter: expected,
                    result,
                } = ty
                else {
                    panic!("body parameter missing")
                };
                assert_eq!(expected.as_ref(), &parameter.ty);
                ty = result;
            }
            assert_eq!(ty, &body.locals[0].ty);
        }
    }
}
