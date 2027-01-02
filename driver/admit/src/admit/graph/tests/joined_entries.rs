//! What a call that joins a running one brings with it: every reader of a
//! context takes it beside what the context was made with.
use super::super::*;
use super::support::*;
use crate::admit::RunLimits;
use alloc::{boxed::Box, string::String, vec};

/// Three functions of one body. `hold` gives the third one numbers of any
/// size, so it tests them.
const SOURCE: &str = "\
type Small: Integer where self < 10
first: Integer -> Integer = n => n
second: Integer -> Integer = n => n + 1
wrap: (Integer -> Integer) -> ((Integer -> Integer) -> Small -> Integer) = k => (f n => k (f n))
hold = f g n => (f, f g n)
go = n => hold (wrap second) first n
(wrap first, wrap second, go 3, first, second)";

#[test]
fn a_joined_entry_is_read_beside_the_first() {
    let (machine, values, shapes) =
        stored_callback_fixture(SOURCE, &crate::decl::Declarations::new());
    let [made, joined, Value::Tuple(tested), first, second] = values.as_slice()
    else {
        panic!("four functions and a pair")
    };
    let Value::Function(closure) = made else {
        panic!("a function")
    };
    let program = machine.program().unwrap();
    let meter = &Rc::new(RunMeter::new(RunLimits::default()));
    let body = closure.body;
    let references = crate::admit::machine::program_references(
        program,
        &shapes,
        &[body],
        meter,
    )
    .unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = || hir::Type::Meaning {
        index: prelude.integer.unwrap(),
        arguments: Vec::new(),
    };
    let arrow = |parameter, result| hir::Type::Function {
        parameter: Box::new(parameter),
        result: Box::new(result),
    };
    let expected =
        arrow(arrow(integer(), integer()), arrow(integer(), integer()));
    let mut roots =
        InputRoots::collect(made, &expected, &tables, &prelude, meter).unwrap();
    drop(tables);
    roots
        .closure_parts(program, &shapes, &prelude, meter)
        .unwrap();
    let mut trace = roots
        .calls(program, &shapes, &references, &machine, meter)
        .unwrap();
    let index = trace
        .contexts
        .iter()
        .position(|context| context.body == body)
        .unwrap();
    trace.visiting = Some(index);
    let meanings = Rc::clone(&trace.contexts[index].meanings);
    let mut enter = |origin, given| {
        let size = trace.size(meter).unwrap();
        let context = trace
            .insert(
                body,
                Rc::clone(&meanings),
                Some(ValueSource::Value(origin)),
                vec![Some(ArgumentSource::Sources(vec![ValueSource::Value(
                    given,
                )]))],
                meter,
            )
            .unwrap();
        assert_eq!(context, index);
        trace.size(meter).unwrap() != size
    };
    // A new entry needs a further pass, one that is there already does not.
    assert!(enter(joined, first));
    assert!(!enter(joined, first));
    assert!(enter(joined, second));
    assert!(enter(&tested[0], second));

    let mut read = |operand| {
        let query = OperandUse {
            default: None,
            context: index,
            block: 0,
            before: 0,
            operand,
            fields: Vec::new(),
        };
        trace.sources(program, &references, query, meter).unwrap()
    };
    let is =
        |source: &ValueSource<'_>, value| *source == ValueSource::Value(value);
    let (kept, complete) = read(crate::mir::Operand::Capture(0));
    assert!(complete && kept.len() == 3, "a capture of each function");
    // The first entry, a function of its own, has no argument.
    let (given, complete) = read(crate::mir::Operand::Local(1));
    assert!(!complete && given.len() == 2);
    assert!(given.iter().any(|source| is(source, first)));
    assert!(given.iter().any(|source| is(source, second)));

    let known = trace.contexts.len();
    trace
        .insert_guard_contexts(program, trace.shapes, index, meter)
        .unwrap();
    assert_eq!(trace.contexts.len(), known + 1, "the test of `Small`");

    // Code that a value keeps does not join code that may run.
    let own = trace
        .insert_kept(
            body,
            meanings,
            Some(ValueSource::Value(joined)),
            vec![None],
            meter,
        )
        .unwrap();
    assert_ne!(own, index);
}

/// Which parameters give up their source where a call joins, and which a
/// reader without a source takes for plain data.
#[test]
fn only_values_built_by_constructors_give_up_their_source() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("net", "pub type Table\npub type Stamp: Show")
        .unwrap();
    let cases = [
        ("Vec<(Integer * String)>", true, true),
        ("P", true, true),
        ("T", true, true),
        ("Tag<P>", true, true),
        ("Integer -> Integer", false, false),
        ("Vec<Integer -> Integer>", false, false),
        ("Show", false, false),
        ("Op", true, false),
        ("Vec<Op>", true, false),
        ("(Integer * Op)", true, false),
        ("[Op; 2]", true, false),
        // In the second constructor, in a field of a field, as an argument
        // no field has, and below a test.
        ("Held", true, false),
        ("T2", true, false),
        ("Tag<Op>", true, false),
        ("Few", true, false),
        ("net.Table", true, false),
        ("net.Stamp", true, false),
        // Each part holds a larger one, so the walk gives up at its bound.
        ("Grow<Integer>", false, false),
    ];
    let types = "\
type Op where self.run: Integer -> Integer
type P { v: Integer, w: Vec<String> }
type T { Leaf, Node(l: T, v: Integer, r: T) }
type Tag<A> { n: Integer }
type Held { Empty, Full(o: Op) }
type T2 { Leaf2, Node2(l: T2, v: Held) }
type Few: Vec<Op> where (len self) < 3
type Grow<A> { End, More(v: A, next: Grow<Vec<A>>) }
";
    let functions = cases.iter().enumerate().map(|(index, (ty, ..))| {
        alloc::format!("f{index}: ({ty}) -> Integer = a => 1\n")
    });
    let functions: String = functions.collect();
    let names = (0..cases.len()).map(|index| alloc::format!("f{index}"));
    let names = names.collect::<Vec<_>>().join(", ");
    let source = alloc::format!("use net\n{types}{functions}({names})");
    let (machine, values, shapes) =
        stored_callback_fixture(&source, &declarations);
    let program = machine.program().unwrap();
    let meter = &Rc::new(RunMeter::new(RunLimits::default()));
    let trace = InputRoots { callables: vec![] }
        .calls(program, &shapes, &[], &machine, meter)
        .unwrap();
    for ((ty, data, built), value) in cases.iter().zip(values.iter()) {
        let Value::Function(function) = value else {
            panic!("a function for {ty}")
        };
        let place = (function.body, 1);
        let given = trace.data_local(program, place, &[], &[], meter);
        assert_eq!(given, Ok(*data), "read as data: {ty}");
        let given = trace.built_local(program, place, &[], meter);
        assert_eq!(given, Ok(*built), "without a source: {ty}");
    }
}
