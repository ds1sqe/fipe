use fipe::{
    ast::Module,
    check, compile,
    decl::Declarations,
    hir,
    lex::lex,
    mir::{self, Body, Program},
    parse::parse,
};

/// From `tests/infer.rs`.
pub fn module(text: &str) -> Module {
    parse(lex(text)).unwrap_or_else(|errors| panic!("{text:?}: {errors:?}"))
}

/// From `tests/mir.rs`.
pub fn checked(source: &str) -> hir::Unit {
    let module = parse(lex(source)).unwrap();
    check::check(
        &module,
        &Declarations::new(),
        &[],
        check::Options::default(),
    )
    .unwrap_or_else(|errors| panic!("{source}: {errors:?}"))
}

/// From `tests/mir.rs`.
pub fn program(source: &str) -> (hir::Unit, mir::Program) {
    let unit = checked(source);
    let program = compile::compile(&unit);
    (unit, program)
}

/// From `tests/mir/outcomes.rs`.
pub fn main_body(program: &Program) -> &Body {
    &program.bodies[program.main]
}
