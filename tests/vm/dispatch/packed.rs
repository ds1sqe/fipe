//! Packed value tags, phantom witnesses and written wrapper methods.
use super::*;

#[test]
fn a_member_of_a_packed_value_runs_its_tag_s_row_on_the_payload() {
    let shapes = "type Shape where self.area: F64\n\
                  type C: Shape { r: F64 }\n\
                  impl C: Shape { area = self => self.r * 2.0 }\n";
    assert_eq!(shown(&format!("{shapes}x: Shape = C 2.0\nx.area")), "4.0");
    assert_eq!(
        shown(&format!("{shapes}g: Shape -> F64 = s => s.area\ng (C 1.5)")),
        "3.0"
    );
    // A later line reaches the value through `Shape` alone.
    assert_eq!(
        session(&[
            "type Shape where self.area: F64",
            "type C: Shape { r: F64 }",
            "impl C: Shape { area = self => self.r }",
            "x: Shape = C 2.0",
            "x.area",
            "type Named: Shape where 0.0 < self.area",
            "n: Named = x",
            "n.area",
        ]),
        ["()", "()", "()", "()", "2.0", "()", "()", "2.0"]
    );
}

#[test]
fn packed_values_compare_tags_first_then_values() {
    let keys = "type Key: Eq & Show\n\
                type C: Key { n: Integer }\n\
                type D: Key { m: Integer }\n\
                impl C: Show { show = self => \"c\" ++ self.n.show }\n\
                k: Key = C 1\n\
                j: Key = C 1\n\
                l: Key = C 2\n\
                d: Key = D 1\n";
    assert_eq!(
        shown(&format!("{keys}(k == j, k == l, k == d, d == d, k != d)")),
        "(True, False, False, True, True)"
    );
    assert_eq!(
        shown(&format!("{keys}(k.show, [k, d] | show)")),
        "(\"c1\", \"[c1, D 1]\")"
    );
}

const PACK_HIDDEN_LIBRARY: &str = "type Phantom<T>: Eq {}\npack: Phantom<a> -> Eq = p => p\nignore: Phantom<a> -> Integer = _ => 1";

fn pack_hidden_programs(
    route: usize,
    reverse: bool,
) -> Vec<fipe::mir::Program> {
    use fipe::{
        check, decl::Declarations, embed::Outcome, lex::lex, parse::parse,
    };
    let mut declarations = Declarations::new();
    declarations.module("csv", "pub echo: Eq -> Eq").unwrap();
    let prefix = if route == 1 { "foreign." } else { "" };
    let calls = if reverse {
        "right), csv.echo (Pleft"
    } else {
        "left), csv.echo (Pright"
    };
    let calls = calls.replace('P', &format!("{prefix}pack "));
    let body = format!("use csv\nleft: {prefix}Phantom<Integer> = {prefix}Phantom {{}}\nright: {prefix}Phantom<String> = {prefix}Phantom {{}}\n(csv.echo ({prefix}pack {calls}), {prefix}ignore left)");
    if route == 2 {
        let mut session = fipe::session::Session::new(declarations);
        let mut programs = Vec::new();
        for source in [PACK_HIDDEN_LIBRARY, &body] {
            let Outcome::Done(report) = session.line(source) else {
                panic!("no file")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            programs.push(check::program(&report.unit.expect("accepted unit")));
        }
        return programs;
    }
    let (source, files) = if route == 1 {
        let library = PACK_HIDDEN_LIBRARY
            .replace("type Phantom", "pub type Phantom")
            .replace("\npack:", "\npub pack:")
            .replace("\nignore:", "\npub ignore:");
        (
            format!("use foreign\n{body}"),
            vec![(String::from("foreign"), parse(lex(&library)).unwrap())],
        )
    } else {
        (format!("{PACK_HIDDEN_LIBRARY}\n{body}"), Vec::new())
    };
    let module = parse(lex(&source)).unwrap();
    vec![check::program(
        &check::check(
            &module,
            &declarations,
            &files,
            check::Options::default(),
        )
        .unwrap(),
    )]
}

fn pack_hidden_observe(programs: &[fipe::mir::Program], reverse: bool) {
    use fipe::{
        embed::{Outcome, Reply, Request},
        hir, mir,
        value::Value,
        vm::{Frame, Machine, Stop},
    };
    let mut machine = Machine::new(Some(super::run::BUDGET));
    for program in &programs[..programs.len() - 1] {
        assert!(matches!(machine.run(program), Outcome::Done(Ok(_))));
    }
    let program = programs.last().unwrap();
    machine.begin(program);
    let mut labels = Vec::new();
    let mut echoes = Vec::new();
    loop {
        match machine.next_stop() {
            Stop::Before(_) => {
                let Some(Frame::Body(frame)) = machine.frames().last() else {
                    continue;
                };
                let joined = machine.program().unwrap();
                let body = &joined.bodies[frame.body];
                let Some(mir::Statement::Assign(
                    _,
                    mir::Rvalue::Pack {
                        tag: hir::Type::Meaning { arguments, .. },
                        ..
                    },
                )) = body.blocks[frame.block].statements.get(frame.statement)
                else {
                    continue;
                };
                let [hir::Type::Parameter(parameter)] = arguments.as_slice()
                else {
                    panic!("actual generic Pack: {arguments:?}")
                };
                let position =
                    body.hidden.iter().position(|p| p == parameter).expect(
                        "Pack tag parameter must have a runtime witness",
                    );
                let witness = &frame.meanings[position];
                let hir::Type::Meaning { index, arguments } = witness else {
                    panic!("concrete witness {witness:?}")
                };
                assert!(arguments.is_empty());
                labels.push(
                    joined.tables.borrow().meanings[*index].label.clone(),
                );
            }
            Stop::After(..) => {}
            Stop::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) => {
                assert_eq!(
                    machine.program().unwrap().tables.borrow().declarations
                        [declaration]
                        .label,
                    "echo"
                );
                assert_eq!(arguments.len(), 1);
                assert!(matches!(arguments[0], Value::Packed(_)));
                echoes.push(arguments[0].clone());
                machine.answer(Reply::Value(Ok(arguments[0].clone())));
            }
            Stop::Request(Request::File { .. }) => {
                panic!("files resolved before execution")
            }
            Stop::Done(result) => {
                let expected = if reverse {
                    ["String", "Integer"]
                } else {
                    ["Integer", "String"]
                };
                assert_eq!(labels, expected);
                assert_eq!(echoes.len(), 2);
                echoes.push(Value::Int(1));
                assert_eq!(result.unwrap(), Value::Tuple(echoes.into()));
                break;
            }
        }
    }
}

#[test]
fn pack_hidden_supplies_each_concrete_phantom_witness_through_references() {
    for route in 0..3 {
        for reverse in [false, true] {
            pack_hidden_observe(&pack_hidden_programs(route, reverse), reverse);
        }
    }
}

fn written_packed_wrapper_shown(
    header: &str,
    source: &str,
    member: &str,
) -> String {
    use super::{check, lex, parse, Declarations, Machine, Outcome};
    use fipe::{
        hir::{Implementation, Type},
        value::structural,
    };
    let mut declarations = Declarations::new();
    declarations.module("probe", header).unwrap();
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    {
        let tables = program.tables.borrow();
        let key = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Key")
            .unwrap();
        assert!(tables.dispatch.iter().filter(|dispatch| dispatch.label == member).flat_map(|dispatch| &dispatch.rows).any(|row| {
            matches!(row.receiver, Type::Meaning { index, .. } if index == key)
                && matches!(row.target, Implementation::Definition { .. })
        }), "the wrapper must own an executable written {member} body");
    }
    let mut machine = Machine::new(Some(super::run::BUDGET));
    let Outcome::Done(Ok(value)) = machine.run(&program) else {
        panic!("written wrapper body must complete without a Host callback")
    };
    let shown = structural::show(&value, &program.tables.borrow());
    shown
}

#[test]
fn packed_written_wrapper_ord_precedes_payload_order() {
    let header = "pub type Key: Ord\nimpl Key: Ord { eq: Self -> (self: Self) -> Bool = other self => False, cmp: Self -> (self: Self) -> Ordering = other self => Greater }";
    let source = "use probe\ntype P: probe.Key { n: Integer }\na: probe.Key = P 1\nb: probe.Key = P 2\na < b";
    assert_eq!(written_packed_wrapper_shown(header, source, "cmp"), "False");
}

#[test]
fn packed_nested_widening_keeps_each_actual_layer_and_member() {
    use super::{Machine, Outcome, Value};
    use fipe::hir::Type;
    let source = "type Shape where self.area: Integer\ntype Child: Shape & Show\ntype P: Child { n: Integer }\nimpl P: Shape { area = self => self.n }\nimpl P: Show { show = self => self.n.show }\nx: Child = P 7\ny: Shape = x\n(x, y, y.area)";
    let program = super::run::program(source);
    let mut machine = Machine::new(Some(super::run::BUDGET));
    let Outcome::Done(Ok(Value::Tuple(parts))) = machine.run(&program) else {
        panic!("nested widening")
    };
    assert_eq!(parts[2], Value::Int(7));
    let (Value::Packed(child), Value::Packed(shape)) = (&parts[0], &parts[1])
    else {
        panic!("both actual wrappers")
    };
    let label = |ty: &Type| {
        let Type::Meaning { index, .. } = ty else {
            panic!("nominal source")
        };
        program.tables.borrow().meanings[*index].label.clone()
    };
    assert_eq!(label(child.source_type()), "P");
    assert_eq!(label(child.target_type()), "Child");
    assert_eq!(label(shape.source_type()), "Child");
    assert_eq!(label(shape.target_type()), "Shape");
    let Value::Packed(retained) = shape.value() else {
        panic!("outer widening retains inner Child")
    };
    assert!(std::rc::Rc::ptr_eq(retained, child));
}

#[test]
fn packed_nested_written_wrapper_eq_precedes_payload_inequality() {
    let header = "pub type Key: Eq\nimpl Key: Eq { eq: Self -> (self: Self) -> Bool = other self => True }";
    let source = "use probe\ntype P: probe.Key { n: Integer }\nx: probe.Key = P 1\ny: probe.Key = P 2\n(x, 0) == (y, 0)";
    assert_eq!(written_packed_wrapper_shown(header, source, "eq"), "True");
}

#[test]
fn packed_nested_written_wrapper_show_preserves_argument_parentheses() {
    let header = "pub type Key: Show\nimpl Key: Show { show: (self: Self) -> String = self => \"key word\" }";
    let source = "use probe\ntype P: probe.Key { n: Integer }\ntype Holder: Show { item: probe.Key }\nx: probe.Key = P 7\nshow (x, Holder x)";
    assert_eq!(
        written_packed_wrapper_shown(header, source, "show"),
        "\"(key word, Holder (key word))\""
    );
}
