//! The deepest expression the parser admits checks, compiles and runs
//! on a 2 MiB stack: every stage after the parser walks the tree.
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    lex::lex,
    parse::parse,
    parse::MAX_DEPTH,
    value::{
        resource::{ResourceError, ResourceStep},
        structural, Reason, Value,
    },
    vm::{Machine, Stop},
};

/// 100,000 lists, each directly in the next.
fn nested() -> Value {
    (0..100_000)
        .fold(Value::seq(Vec::new()), |layers, _| Value::seq(vec![layers]))
}

/// Runs `runs` on a stack where one frame for each layer would not fit.
fn on_a_small_stack(runs: fn()) {
    let small = std::thread::Builder::new().stack_size(512 * 1024);
    small.spawn(runs).unwrap().join().unwrap();
}

/// A stop that a host is the last to hold, whichever of its values is deep.
#[test]
fn a_deep_stop_is_let_go_on_a_small_stack() {
    on_a_small_stack(|| {
        Stop::After(0, nested()).release();
        Stop::Done(Ok(nested())).release();
        let request = Request::Call {
            declaration: 0,
            arguments: vec![nested()],
            environment: vec![(0, nested())],
        };
        Stop::Request(request).release();
    });
}

/// An input of a type that is a list of itself, 100,000 layers of it, goes
/// without a deep stack wherever the machine lets it go: with each limit of
/// fuel up to one that is enough, and when the last line does not take it.
#[test]
fn a_deep_input_is_let_go_on_a_small_stack() {
    on_a_small_stack(|| {
        let program = |line: &str| {
            let source = format!(
                "type Nest: Vec<Nest> where (len self) < 5\n\
                 q: {line}\nq"
            );
            let module = parse(lex(&source)).unwrap();
            let options = check::Options::default();
            let unit =
                check::check(&module, &Declarations::new(), &[], options);
            check::program(&unit.unwrap())
        };
        let takes = program("Nest -> Integer = x => 1");
        let mut machine = Machine::new(None);
        let ended = machine.run_with_input(&takes, nested()).unwrap();
        assert_eq!(ended, Outcome::Done(Ok(Value::Int(1))));
        let enough = machine.charged();
        for fuel in enough - 40..enough {
            let mut machine = Machine::new(Some(fuel));
            let ended = machine.run_with_input(&takes, nested()).unwrap();
            let Outcome::Done(Err(fault)) = ended else {
                panic!("{fuel} of {enough} is not enough")
            };
            assert_eq!(fault.reason, Reason::Budget);
        }
        let text = program("String -> Integer = x => 1");
        let ended = Machine::new(None).run_with_input(&text, nested());
        assert!(matches!(ended, Ok(Outcome::Done(Err(_)))));
        let none = program("Integer = 1");
        assert!(Machine::new(None).run_with_input(&none, nested()).is_err());
    });
}

/// So does a reply that the machine refuses: one of another type, and one to
/// a call whose fuel ended when the host asked for a type of its result.
#[test]
fn a_deep_reply_is_refused_on_a_small_stack() {
    on_a_small_stack(|| {
        let mut declarations = Declarations::new();
        let net =
            "pub type resource Key<T>\npub get: () -> (Key<()> * Integer)";
        declarations.module("net", net).unwrap();
        let module = parse(lex("use net\nnet.get ()")).unwrap();
        let options = check::Options::default();
        let unit = check::check(&module, &declarations, &[], options);
        let program = check::program(&unit.unwrap());

        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let enough = machine.charged();
        let ended = machine.reply(&program, Reply::Value(Ok(nested())));
        let Outcome::Done(Err(fault)) = ended else {
            panic!("a reply of another type")
        };
        assert_ne!(fault.reason, Reason::Budget);

        let mut machine = Machine::new(Some(enough));
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let key = machine.pending_resource_type_at(&[ResourceStep::Tuple(0)]);
        assert_eq!(key, Err(ResourceError::Budget));
        let ended = machine.reply(&program, Reply::Value(Ok(nested())));
        let Outcome::Done(Err(fault)) = ended else {
            panic!("a reply without fuel")
        };
        assert_eq!(fault.reason, Reason::Budget);
    });
}

/// The value `source` runs to, on a thread with a 2 MiB stack.
fn run_on_small_stack(source: String) -> String {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let module = parse(lex(&source)).unwrap();
            let unit = check::check(
                &module,
                &Declarations::new(),
                &[],
                check::Options::default(),
            )
            .unwrap();
            let program = check::program(&unit);
            let mut machine = Machine::new(None);
            let Outcome::Done(Ok(value)) = machine.run(&program) else {
                panic!("the run ends with a value")
            };
            let shown = structural::show(&value, &program.tables.borrow());
            shown
        })
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn the_deepest_operator_chain_runs_on_a_small_stack() {
    let chain = format!("0{}\n", " + 1".repeat(MAX_DEPTH - 1));
    assert_eq!(run_on_small_stack(chain), (MAX_DEPTH - 1).to_string());
}

#[test]
fn the_deepest_pipeline_runs_on_a_small_stack() {
    let pipeline =
        format!("f = x => x + 1\n0{}\n", " | f".repeat(MAX_DEPTH - 1));
    assert_eq!(run_on_small_stack(pipeline), (MAX_DEPTH - 1).to_string());
}

#[test]
fn the_deepest_lift_chain_runs_on_a_small_stack() {
    let stages = MAX_DEPTH - 8;
    let chain = format!("Just 0{}\n", " |: (x => Just (x + 1))".repeat(stages));
    assert_eq!(run_on_small_stack(chain), format!("Just {stages}"));
}

#[test]
fn the_deepest_condition_chain_runs_on_a_small_stack() {
    // Each `&&` sits one above the last, over `1 < 2`, two deep.
    let chain = format!("True{}\n", " && 1 < 2".repeat(MAX_DEPTH - 2));
    assert_eq!(run_on_small_stack(chain), "True");
}
