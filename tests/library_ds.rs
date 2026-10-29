use fipe::{check, compile, decl::Declarations, embed::Outcome, lex::lex,
    library::{self, ds, Limits}, parse::parse, value::Value, vm::Machine};

fn files(json: bool) -> Vec<(String, fipe::ast::Module)> {
    let sources = if json { ds::JSON_SOURCES } else { ds::SOURCES };
    library::prepare(sources, &["std"], &Declarations::new(), Limits {
        modules: sources.len(), source_bytes: sources.iter().map(|s| s.text.len()).sum(),
    }).unwrap()
}
fn assert_true(entry: &str) {
    let source = format!("use std.ds.{{dict, set, queue, heap, limits}}\n{entry}");
    let module = parse(lex(&source)).unwrap_or_else(|e| panic!("{entry}: {e:?}"));
    let unit = check::check(&module, &Declarations::new(), &files(false), check::Options::default())
        .unwrap_or_else(|e| panic!("{entry}: {e:?}"));
    let result = Machine::new(Some(50_000_000)).run(&compile::compile(&unit));
    assert!(matches!(result, Outcome::Done(Ok(Value::Record(ref v))) if v.constructor == 0 && v.fields.is_empty()), "{entry}: {result:?}");
}
#[test]
fn profiles_and_smoke() {
    assert_eq!(files(false).len(), 7);
    assert_eq!(files(true).len(), 9);
    assert_true("d: dict.Dict<Integer, String> = dict.empty (limits.Limits 3 1000)\n(dict.get d 1) == Ok Nothing");
    assert_true("q: queue.Queue<Integer> = queue.empty (limits.Limits 3 1000)\n(queue.peek q) == Ok Nothing");
    assert_true("h: heap.Heap<Integer> = heap.empty (limits.Limits 3 1000)\n(heap.peek h) == Ok Nothing");
    assert_true("s: set.Set<Integer> = set.empty (limits.Limits 3 1000)\n(set.contains s 1) == Ok False");
}
