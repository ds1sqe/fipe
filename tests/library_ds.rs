use fipe::{check, compile, decl::Declarations, embed::Outcome, lex::lex,
    library::{self, ds, Limits}, parse::parse, value::Value, vm::Machine};

fn files(json: bool) -> Vec<(String, fipe::ast::Module)> {
    let sources = if json { ds::JSON_SOURCES } else { ds::SOURCES };
    library::prepare(sources, &["std"], &Declarations::new(), Limits {
        modules: sources.len(), source_bytes: sources.iter().map(|s| s.text.len()).sum(),
    }).unwrap()
}
fn assert_true(entry: &str) {
    let source = format!("use std.ds.[dict, set, queue, heap, limits]\n{entry}");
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

const HELPERS: &str = "\nunwrap: Result<a, limits.Error> -> a = result => result | { Ok value => value, Err _ => fault \"unexpected refusal\" }\n";
fn check(entry: &str) { assert_true(&format!("{HELPERS}\n{entry}")); }

#[test]
fn dictionary_semantics_and_generic_identity() {
    check(r#"
e: dict.Dict<Integer, String> = dict.empty (limits.Limits 3 1000)
a = unwrap (dict.insert --dict e --key 1 --value "one")
b = unwrap (dict.insert a 2 "two")
alias = b
c = unwrap (dict.insert b 1 "ONE")
d = unwrap (dict.remove c 1)
r = unwrap (dict.insert d 1 "last")
(dict.get alias 1, dict.get c 1, dict.get c 9, dict.contains c 2,
 dict.keys c, dict.values c, dict.entries c, dict.keys r,
 dict.entries (unwrap (dict.remove c 9))) ==
(Ok (Just "one"), Ok (Just "ONE"), Ok Nothing, Ok True,
 Ok [1, 2], Ok ["ONE", "two"], Ok [(1, "ONE"), (2, "two")],
 Ok [2, 1], Ok [(1, "ONE"), (2, "two")])
"#);
    check(r#"
e: dict.Dict<Integer * String, Maybe<Integer>> = dict.empty (limits.Limits 2 1000)
d = unwrap (dict.insert e (7, "seven") Nothing)
(dict.get d (7, "seven"), dict.get d (8, "eight")) == (Ok (Just Nothing), Ok Nothing)
"#);
    check(r#"
type Key { n: Integer, tag: String }
impl Key: Eq { eq = other self => self.n == other.n }
e: dict.Dict<Key, Integer> = dict.empty (limits.Limits 1 1000)
a = unwrap (dict.insert e (Key 1 "first") 2)
b = unwrap (dict.insert a (Key 1 "second") 3)
keys = unwrap (dict.keys b)
(keys | map (k => k.tag), dict.values a, dict.values b) == (["first"], Ok [2], Ok [3])
"#);
    check(r#"
e: dict.Dict<F64, String> = dict.empty (limits.Limits 1 1000)
d = unwrap (dict.insert e -0.0 "zero")
(dict.get d 0.0) == Ok (Just "zero")
"#);
}

#[test]
fn equality_refusals_preserve_aliases() {
    for eq in ["False", "self.n <= other.n", "self.n == other.n || self.n == 2 || other.n == 2"] {
        let body = if eq == "False" {
            r#"(dict.insert e (Key 1) 1) | { Err limits.InvalidKey => (dict.entries e) == Ok [], _ => False }"#
        } else if eq.contains("<=") {
            r#"a = unwrap (dict.insert e (Key 1) 1)
(dict.insert a (Key 3) 3) | { Err limits.InvalidKey => (dict.values a) == Ok [1], _ => False }"#
        } else {
            r#"a = unwrap (dict.insert e (Key 1) 1)
b = unwrap (dict.insert a (Key 3) 3)
(dict.get b (Key 2), dict.contains b (Key 2)) == (Err limits.InvalidKey, Err limits.InvalidKey)"#
        };
        check(&format!("type Key {{ n: Integer }}\nimpl Key: Eq {{ eq = other self => {eq} }}\ne: dict.Dict<Key, Integer> = dict.empty (limits.Limits 5 1000)\n{body}"));
    }
    check(r#"
type Key { n: Integer }
impl Key: Eq { eq = other self => self.n == other.n || self.n == 2 || other.n == 2 }
e: set.Set<Key> = set.empty (limits.Limits 5 1000)
a = unwrap (set.insert e (Key 1))
b = unwrap (set.insert a (Key 3))
(set.contains b (Key 2), set.contains b (Key 1), set.contains a (Key 3)) == (Err limits.InvalidKey, Ok True, Ok False)
"#);
}

#[test]
fn queue_fifo_and_immutable_alias() {
    check(r#"
e: queue.Queue<String> = queue.empty (limits.Limits 2 100)
a = unwrap (queue.push --queue e --value "first")
b = unwrap (queue.push a "second")
p = unwrap (queue.pop b)
p | { Just (x, tail) => {
    rest = unwrap (queue.pop tail)
    rest | { Just (y, empty) =>
        (x, y, queue.peek a, queue.peek empty, queue.pop empty) == ("first", "second", Ok (Just "first"), Ok Nothing, Ok Nothing), _ => False }
}, _ => False }
"#);
}

#[test]
fn heap_minimum_and_stable_custom_ties() {
    check(r#"
type Job { priority: Integer, tag: String }
impl Job: Eq { eq = other self => self.priority == other.priority }
impl Job: Ord { cmp = other self => self.priority.cmp other.priority }
e: heap.Heap<Job> = heap.empty (limits.Limits 4 10000)
a = unwrap (heap.push e (Job 2 "two"))
b = unwrap (heap.push a (Job 1 "first"))
c = unwrap (heap.push b (Job 1 "second"))
unwrap (heap.pop c) | { Just (x, tail) => unwrap (heap.pop tail) | { Just (y, tail2) => unwrap (heap.pop tail2) | { Just (z, empty) =>
    ((x.tag, y.tag, z.tag), (unwrap (heap.peek a) | { Just j => j.tag, _ => "bad" }), heap.peek empty, heap.pop empty) == (("first", "second", "two"), "two", Ok Nothing, Ok Nothing), _ => False }, _ => False }, _ => False }
"#);
    for order in ["Equal", "if self.n == other.n { Equal } else if (self.n + 1) % 3 == other.n { Less } else { Greater }"] {
        let body = if order == "Equal" {
            "a = unwrap (heap.push e (Key 0))\n(heap.push a (Key 1)) | { Err limits.InvalidOrder => True, _ => False }"
        } else {
            "a = unwrap (heap.push e (Key 0))\nb = unwrap (heap.push a (Key 1))\n(heap.push b (Key 2)) | { Err limits.InvalidOrder => True, _ => False }"
        };
        check(&format!("type Key {{ n: Integer }}\nimpl Key: Eq {{ eq = other self => self.n == other.n }}\nimpl Key: Ord {{ cmp = other self => {order} }}\ne: heap.Heap<Key> = heap.empty (limits.Limits 5 10000)\n{body}"));
    }
}

#[test]
fn inclusive_budget_and_capacity_boundaries() {
    check(r#"
e: dict.Dict<Integer, Integer> = dict.empty (limits.Limits 0 0)
(dict.entries e, dict.keys e, dict.values e, dict.get e 1) == (Ok [], Ok [], Ok [], Err limits.WorkLimit)
"#);
    check(r#"
e: dict.Dict<Integer, Integer> = dict.empty (limits.Limits 0 1)
(dict.insert e 1 1) | { Err limits.EntryLimit => (dict.get e 1) == Ok Nothing, _ => False }
"#);
    for work in [2, 3] {
        let expected = if work == 3 { "Ok _" } else { "Err limits.WorkLimit" };
        check(&format!("e: dict.Dict<Integer, Integer> = dict.empty (limits.Limits 1 {work})\n(dict.insert e 1 1) | {{ {expected} => (dict.entries e) == Ok [], _ => False }}"));
    }
    for work in [3, 4] {
        let expected = if work == 4 { "Ok True" } else { "Err limits.WorkLimit" };
        check(&format!("e: dict.Dict<Integer, Integer> = dict.empty (limits.Limits 1 {work})\na = unwrap (dict.insert e 1 1)\n(dict.contains a 1) == {expected}"));
    }
    for work in [1, 2] {
        let expected = if work == 2 { "Ok _" } else { "Err limits.WorkLimit" };
        check(&format!("e: queue.Queue<Integer> = queue.empty (limits.Limits 1 {work})\n(queue.push e 1) | {{ {expected} => (queue.peek e) == Ok Nothing, _ => False }}"));
    }
    for work in [9, 10] {
        let expected = if work == 10 { "Ok _" } else { "Err limits.WorkLimit" };
        check(&format!("e: heap.Heap<Integer> = heap.empty (limits.Limits 1 {work})\n(heap.push e 1) | {{ {expected} => (heap.peek e) == Ok Nothing, _ => False }}"));
    }
    check(r#"
e: queue.Queue<Integer> = queue.empty (limits.Limits 0 0)
h: heap.Heap<Integer> = heap.empty (limits.Limits 0 0)
(queue.peek e, queue.pop e, heap.peek h, heap.pop h) == (Ok Nothing, Ok Nothing, Ok Nothing, Ok Nothing)
"#);
}
