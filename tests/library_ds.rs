use fipe::{
    check, compile,
    decl::Declarations,
    embed::Outcome,
    lex::lex,
    library::{self, ds, Limits},
    parse::parse,
    value::Value,
    vm::Machine,
};

fn fixture(source: &str) -> Result<fipe::ast::Module, Vec<fipe::parse::Error>> {
    let source = format!(
        "vector: Items<a> c => c -> Vec<a> = xs => {{\nseed: Vec<a> = []\nxs | fold seed (ys x => ys ++ [x])\n}}\n{source}"
    );
    let formatted = fipe::format::format(&source)
        .unwrap_or_else(|e| panic!("{source}: {e}"));
    assert_eq!(formatted, fipe::format::format(&formatted).unwrap());
    parse(lex(&formatted))
}

fn files(json: bool) -> Vec<(String, fipe::ast::Module)> {
    let sources = if json { ds::JSON_SOURCES } else { ds::SOURCES };
    library::prepare(
        sources,
        &["std"],
        &Declarations::new(),
        Limits {
            modules: sources.len(),
            source_bytes: sources.iter().map(|s| s.text.len()).sum(),
        },
    )
    .unwrap()
}
fn assert_true(entry: &str) {
    let source =
        format!("use std.ds.[dict, set, queue, heap, limits]\n{entry}");
    let module = fixture(&source).unwrap_or_else(|e| panic!("{entry}: {e:?}"));
    let unit = check::check(
        &module,
        &Declarations::new(),
        &files(false),
        check::Options::default(),
    )
    .unwrap_or_else(|e| panic!("{entry}: {e:?}"));
    let result = Machine::new(Some(50_000_000)).run(&compile::compile(&unit));
    assert!(
        matches!(result, Outcome::Done(Ok(Value::Record(ref v))) if v.constructor == 0 && v.fields.is_empty()),
        "{entry}: {result:?}"
    );
}
#[test]
fn profiles_and_smoke() {
    assert_eq!(files(false).len(), 7);
    assert_eq!(files(true).len(), 9);
    assert_true("d: dict.Dict<Integer, String> = dict.empty (limits.Limits 3 1000)\n(dict.get d 1) == (Ok Nothing)");
    assert_true("q: queue.Queue<Integer> = queue.empty (limits.Limits 3 1000)\n(queue.peek q) == (Ok Nothing)");
    assert_true("h: heap.Heap<Integer> = heap.empty (limits.Limits 3 1000)\n(heap.peek h) == (Ok Nothing)");
    assert_true("s: set.Set<Integer> = set.empty (limits.Limits 3 1000)\n(set.contains s 1) == (Ok False)");
}

const HELPERS: &str = "\nunwrap: Result<a, limits.Error> -> a = result => result | { Ok value => value, Err _ => fault \"unexpected refusal\" }\n";
fn check(entry: &str) {
    assert_true(&format!("{HELPERS}\n{entry}"));
}

#[test]
fn dictionary_semantics_and_generic_identity() {
    check(
        r#"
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
 Ok (vector [1, 2]), Ok (vector ["ONE", "two"]), Ok (vector [(1, "ONE"), (2, "two")]),
 Ok (vector [2, 1]), Ok (vector [(1, "ONE"), (2, "two")]))
"#,
    );
    check(
        r#"
e: dict.Dict<Integer * String, Maybe<Integer>> = dict.empty (limits.Limits 2 1000)
d = unwrap (dict.insert e (7, "seven") Nothing)
(dict.get d (7, "seven"), dict.get d (8, "eight")) == (Ok (Just Nothing), Ok Nothing)
"#,
    );
    check(
        r#"
type Key: Eq { n: Integer, tag: String }
impl Key: Eq { eq = other self => self.n == other.n }
e: dict.Dict<Key, Integer> = dict.empty (limits.Limits 1 1000)
a = unwrap (dict.insert e (Key 1 "first") 2)
b = unwrap (dict.insert a (Key 1 "second") 3)
keys = unwrap (dict.keys b)
(keys | map (k => k.tag), dict.values a, dict.values b) == (vector ["first"], Ok (vector [2]), Ok (vector [3]))
"#,
    );
    check(
        r#"
e: dict.Dict<F64, String> = dict.empty (limits.Limits 1 1000)
d = unwrap (dict.insert e -0.0 "zero")
(dict.get d 0.0) == (Ok (Just "zero"))
"#,
    );
}

#[test]
fn equality_refusals_preserve_aliases() {
    for eq in [
        "False",
        "self.n <= other.n",
        "self.n == other.n || self.n == 2 || other.n == 2",
    ] {
        let body = if eq == "False" {
            r#"(dict.insert e (Key 1) 1) | { Err limits.InvalidKey => (dict.entries e) == (Ok (vector [])), _ => False }"#
        } else if eq.contains("<=") {
            r#"a = unwrap (dict.insert e (Key 1) 1)
(dict.insert a (Key 3) 3) | { Err limits.InvalidKey => (dict.values a) == (Ok (vector [1])), _ => False }"#
        } else {
            r#"a = unwrap (dict.insert e (Key 1) 1)
b = unwrap (dict.insert a (Key 3) 3)
(dict.get b (Key 2), dict.contains b (Key 2)) == (Err limits.InvalidKey, Err limits.InvalidKey)"#
        };
        check(&format!("type Key: Eq {{ n: Integer }}\nimpl Key: Eq {{ eq = other self => {eq} }}\ne: dict.Dict<Key, Integer> = dict.empty (limits.Limits 5 1000)\n{body}"));
    }
    check(
        r#"
type Key: Eq { n: Integer }
impl Key: Eq { eq = other self => self.n == other.n || self.n == 2 || other.n == 2 }
e: set.Set<Key> = set.empty (limits.Limits 5 1000)
a = unwrap (set.insert e (Key 1))
b = unwrap (set.insert a (Key 3))
(set.contains b (Key 2), set.contains b (Key 1), set.contains a (Key 3)) == (Err limits.InvalidKey, Ok True, Ok False)
"#,
    );
}

#[test]
fn queue_fifo_and_immutable_alias() {
    check(
        r#"
e: queue.Queue<String> = queue.empty (limits.Limits 2 100)
a = unwrap (queue.push --queue e --value "first")
b = unwrap (queue.push a "second")
p = unwrap (queue.pop b)
p | { Just (x, tail) => {
    rest = unwrap (queue.pop tail)
    rest | { Just (y, empty) =>
        (x, y, queue.peek a, queue.peek empty) == ("first", "second", Ok (Just "first"), Ok Nothing) && (queue.pop empty | { Ok Nothing => True, _ => False }), _ => False }
}, _ => False }
"#,
    );
}

#[test]
fn heap_minimum_and_stable_custom_ties() {
    check(
        r#"
type Job: Eq & Ord { priority: Integer, tag: String }
impl Job: Eq { eq = other self => self.priority == other.priority }
impl Job: Ord { cmp = other self => self.priority.cmp other.priority }
e: heap.Heap<Job> = heap.empty (limits.Limits 4 10000)
a = unwrap (heap.push e (Job 2 "two"))
b = unwrap (heap.push a (Job 1 "first"))
c = unwrap (heap.push b (Job 1 "second"))
unwrap (heap.pop c) | { Just (x, tail) => unwrap (heap.pop tail) | { Just (y, tail2) => unwrap (heap.pop tail2) | { Just (z, empty) =>
    ((x.tag, y.tag, z.tag), (unwrap (heap.peek a) | { Just j => j.tag, _ => "bad" }), heap.peek empty) == (("first", "second", "two"), "two", Ok Nothing) && (heap.pop empty | { Ok Nothing => True, _ => False }), _ => False }, _ => False }, _ => False }
"#,
    );
    for order in ["Equal", "if self.n == other.n { Equal } else if (self.n + 1) % 3 == other.n { Less } else { Greater }"] {
        let body = if order == "Equal" {
            "a = unwrap (heap.push e (Key 0))\n(heap.push a (Key 1)) | { Err limits.InvalidOrder => True, _ => False }"
        } else {
            "a = unwrap (heap.push e (Key 0))\nb = unwrap (heap.push a (Key 1))\n(heap.push b (Key 2)) | { Err limits.InvalidOrder => True, _ => False }"
        };
        check(&format!("type Key: Eq & Ord {{ n: Integer }}\nimpl Key: Eq {{ eq = other self => self.n == other.n }}\nimpl Key: Ord {{ cmp = other self => {order} }}\ne: heap.Heap<Key> = heap.empty (limits.Limits 5 10000)\n{body}"));
    }
}

#[test]
fn inclusive_budget_and_capacity_boundaries() {
    check(
        r#"
e: dict.Dict<Integer, Integer> = dict.empty (limits.Limits 0 0)
(dict.entries e, dict.keys e, dict.values e, dict.get e 1) == (Ok (vector []), Ok (vector []), Ok (vector []), Err limits.WorkLimit)
"#,
    );
    check(
        r#"
e: dict.Dict<Integer, Integer> = dict.empty (limits.Limits 0 1)
(dict.insert e 1 1) | { Err limits.EntryLimit => (dict.get e 1) == (Ok Nothing), _ => False }
"#,
    );
    for work in [2, 3] {
        let expected = if work == 3 {
            "Ok _"
        } else {
            "Err limits.WorkLimit"
        };
        check(&format!("e: dict.Dict<Integer, Integer> = dict.empty (limits.Limits 1 {work})\n(dict.insert e 1 1) | {{ {expected} => (dict.entries e) == (Ok (vector [])), _ => False }}"));
    }
    for work in [3, 4] {
        let expected = if work == 4 {
            "(Ok True)"
        } else {
            "(Err limits.WorkLimit)"
        };
        check(&format!("e: dict.Dict<Integer, Integer> = dict.empty (limits.Limits 1 {work})\na = unwrap (dict.insert e 1 1)\n(dict.contains a 1) == {expected}"));
    }
    for work in [1, 2] {
        let expected = if work == 2 {
            "Ok _"
        } else {
            "Err limits.WorkLimit"
        };
        check(&format!("e: queue.Queue<Integer> = queue.empty (limits.Limits 1 {work})\n(queue.push e 1) | {{ {expected} => (queue.peek e) == (Ok Nothing), _ => False }}"));
    }
    for work in [9, 10] {
        let expected = if work == 10 {
            "Ok _"
        } else {
            "Err limits.WorkLimit"
        };
        check(&format!("e: heap.Heap<Integer> = heap.empty (limits.Limits 1 {work})\n(heap.push e 1) | {{ {expected} => (heap.peek e) == (Ok Nothing), _ => False }}"));
    }
    check(
        r#"
e: queue.Queue<Integer> = queue.empty (limits.Limits 0 0)
h: heap.Heap<Integer> = heap.empty (limits.Limits 0 0)
(queue.pop e, heap.pop h) | { (Ok Nothing, Ok Nothing) => (queue.peek e, heap.peek h) == (Ok Nothing, Ok Nothing), _ => False }
"#,
    );
}

#[test]
fn private_constructor_storage_and_profile_identity() {
    let modules = files(false);
    for source in [
        "use std.ds.dict\nx: dict.Dict<Integer, Integer> = dict.Dict []",
        "use std.ds.set\nx: set.Set<Integer> = set.Set []",
        "use std.ds.queue\nx: queue.Queue<Integer> = queue.Queue []",
        "use std.ds.heap\nx: heap.Heap<Integer> = heap.Heap []",
        "use std.ds.dict\nf: dict.Dict<Integer, Integer> -> Vec<Integer * Integer> = d => d.items",
        "use std.ds.set\nf: set.Set<Integer> -> Vec<Integer> = d => d.items",
        "use std.ds.queue\nf: queue.Queue<Integer> -> Vec<Integer> = d => d.items",
        "use std.ds.heap\nf: heap.Heap<Integer> -> Vec<Integer> = d => d.items",
    ] {
        let module = fixture(source).unwrap();
        let errors = check::check(&module, &Declarations::new(), &modules, check::Options::default()).err().expect("private storage must refuse");
        assert!(format!("{errors:?}").contains("PrivateField"), "{source}: {errors:?}");
    }
    assert_eq!(library::SOURCES.len(), 4);
    assert_eq!(library::json::SOURCES.len(), 3);
    assert_eq!(library::path::SOURCES.len(), 2);
    assert_eq!(library::text::SOURCES.len(), 2);
    for child in library::json::SOURCES.iter().skip(1) {
        let combined = ds::JSON_SOURCES
            .iter()
            .find(|s| s.name == child.name)
            .unwrap();
        assert_eq!(combined.text, child.text);
        assert_eq!(combined.dependencies, child.dependencies);
    }
    check(
        r#"
use std.ds.dict.Dict as Direct
use std.ds as facade
use std.ds.dict.empty as create
pass: Direct<Integer, String> -> facade.dict.Dict<Integer, String> = x => x
(dict.entries (pass (create (limits.Limits 0 0)))) == (Ok (vector []))
"#,
    );
}

#[test]
fn real_json_record_consumer() {
    let source = format!(
        r#"
use std.ds.[dict, limits]
use std.codec.json
{HELPERS}
parsed = json.parse (json.ParseLimits 4096 16 128 1000000) "{{\"empty\":null,\"count\":2}}"
xs = parsed | {{ Ok (json.Object values) => values, _ => fault "parse fixture" }}
e: dict.Dict<String, json.Value> = dict.empty (limits.Limits 8 10000)
original = xs | fold e (d (k, v) => unwrap (dict.insert d k v))
alias = original
updated = unwrap (dict.insert original "count" (json.Number "3"))
replaced = unwrap (dict.insert updated "empty" (json.Text "set"))
appended = unwrap (dict.insert replaced "new" json.Null)
removed = unwrap (dict.remove appended "missing")
reinserted = unwrap (dict.insert (unwrap (dict.remove removed "empty")) "empty" json.Null)
(dict.get original "missing", dict.get original "empty", dict.get alias "count", dict.get updated "count", json.stringify (json.EncodeLimits 4096 16 128 1000000) (json.Object (unwrap (dict.entries replaced))), dict.keys appended, dict.keys reinserted) ==
(Ok Nothing, Ok (Just json.Null), Ok (Just (json.Number "2")), Ok (Just (json.Number "3")), Ok "{{\"empty\":\"set\",\"count\":3}}", Ok (vector ["empty", "count", "new"]), Ok (vector ["count", "new", "empty"]))
"#
    );
    let module = fixture(&source).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &files(true),
        check::Options::default(),
    )
    .unwrap();
    let result = Machine::new(Some(50_000_000)).run(&compile::compile(&unit));
    assert!(
        matches!(result, Outcome::Done(Ok(Value::Record(ref v))) if v.constructor == 0 && v.fields.is_empty()),
        "{result:?}"
    );
}

#[test]
fn injected_nonreflexive_float_and_comparator_fault() {
    for ty in ["F64", "F64 * Integer"] {
        let source = format!("use std.ds.[dict, limits]\nf: {ty} -> Bool = key => {{\n d: dict.Dict<{ty}, Integer> = dict.empty (limits.Limits 1 100)\n (dict.insert d key 1) | {{ Err limits.InvalidKey => (dict.entries d) == (Ok (vector [])), _ => False }}\n}}\nf");
        let module = fixture(&source).unwrap();
        let unit = check::check(
            &module,
            &Declarations::new(),
            &files(false),
            check::Options::default(),
        )
        .unwrap();
        let input = if ty == "F64" {
            Value::F64(f64::NAN)
        } else {
            Value::Tuple(vec![Value::F64(f64::NAN), Value::Int(1)].into())
        };
        let result = Machine::new(Some(1_000_000))
            .run_with_input(&compile::compile(&unit), input)
            .unwrap();
        assert!(
            matches!(result, Outcome::Done(Ok(Value::Record(ref v))) if v.constructor == 0 && v.fields.is_empty()),
            "{result:?}"
        );
    }
    let source = "use std.ds.[dict, limits]\ntype Key: Eq { n: Integer }\nimpl Key: Eq { eq = other self => fault \"comparator fault\" }\ne: dict.Dict<Key, Integer> = dict.empty (limits.Limits 1 100)\ndict.insert e (Key 1) 1";
    let module = fixture(source).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &files(false),
        check::Options::default(),
    )
    .unwrap();
    assert!(matches!(
        Machine::new(Some(1_000_000)).run(&compile::compile(&unit)),
        Outcome::Done(Err(_))
    ));
}

#[test]
fn set_operations_order_representatives_and_left_bounds() {
    let source = format!(
        r#"
use std.ds.[set, limits]
{HELPERS}
e: set.Set<Integer> = set.empty (limits.Limits 6 10000)
a = unwrap (set.insert (unwrap (set.insert e 2)) 1)
b = unwrap (set.insert (unwrap (set.insert e 1)) 3)
duplicate = unwrap (set.insert a 2)
removed = unwrap (set.remove a 2)
reinserted = unwrap (set.insert removed 2)
(unwrap (set.union a b), unwrap (set.intersection a b), unwrap (set.difference a b), duplicate, unwrap (set.remove a 99), reinserted)
"#
    );
    let module = fixture(&source).unwrap();
    let unit = check::check(
        &module,
        &Declarations::new(),
        &files(false),
        check::Options::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(Value::Tuple(results))) =
        Machine::new(Some(1_000_000)).run(&compile::compile(&unit))
    else {
        panic!("set tuple")
    };
    for (result, expected) in results.iter().zip([
        vec![2, 1, 3],
        vec![1],
        vec![2],
        vec![2, 1],
        vec![2, 1],
        vec![1, 2],
    ]) {
        let Value::Record(set) = result else {
            panic!("Set")
        };
        assert_eq!(
            set.fields[0],
            Value::seq(expected.into_iter().map(Value::Int).collect())
        );
    }
    check(
        r#"
small: set.Set<Integer> = set.empty (limits.Limits 1 100)
big: set.Set<Integer> = set.empty (limits.Limits 5 10000)
a = unwrap (set.insert small 1)
b = unwrap (set.insert big 2)
(set.union a b) | { Err limits.EntryLimit => (set.contains a 2, set.contains b 2) == (Ok False, Ok True), _ => False }
"#,
    );
    check(
        r#"
e: set.Set<Integer> = set.empty (limits.Limits 1 3)
a = unwrap (set.insert e 1)
right: set.Set<Integer> = set.empty (limits.Limits 0 0)
(set.union a right) | { Ok result => (set.insert result 2) | { Err limits.WorkLimit => True, _ => False }, _ => False }
"#,
    );
    // Union must use a single fresh left budget across all right elements.
    check(
        r#"
e: set.Set<Integer> = set.empty (limits.Limits 3 9)
r: set.Set<Integer> = set.empty (limits.Limits 3 1000)
b = unwrap (set.insert (unwrap (set.insert r 1)) 2)
(set.union e b) | { Err limits.WorkLimit => (set.contains e 1, set.contains b 2) == (Ok False, Ok True), _ => False }
"#,
    );
}

#[test]
fn deliberately_effectful_comparison_keeps_producer_request() {
    let mut declarations = Declarations::new();
    declarations
        .module("producer", "pub compare: Integer -> Integer -> Bool")
        .unwrap();
    let modules = library::prepare(
        ds::SOURCES,
        &["std"],
        &declarations,
        Limits {
            modules: 7,
            source_bytes: 131072,
        },
    )
    .unwrap();
    let source = "use producer\nuse std.ds.[dict, limits]\ntype Key: Eq { n: Integer }\nimpl Key: Eq { eq = other self => producer.compare self.n other.n }\ne: dict.Dict<Key, Integer> = dict.empty (limits.Limits 1 100)\n(dict.insert e (Key 7) 1) | { Ok _ => (dict.entries e) == (Ok (vector [])), _ => False }";
    let module = fixture(source).unwrap();
    let unit = check::check(
        &module,
        &declarations,
        &modules,
        check::Options::default(),
    )
    .unwrap();
    let program = compile::compile(&unit);
    let mut machine = Machine::new(Some(1_000_000));
    let Outcome::Request(fipe::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("producer comparison request")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "compare"
    );
    assert_eq!(arguments, [Value::Int(7), Value::Int(7)]);
    let yes = fipe::value::Prelude::new(&program.tables.borrow()).bool(true);
    let outcome = machine.reply(&program, fipe::embed::Reply::Value(Ok(yes)));
    assert!(
        matches!(outcome, Outcome::Done(Ok(Value::Record(ref v))) if v.constructor == 0 && v.fields.is_empty()),
        "{outcome:?}"
    );
}

#[test]
fn exact_operation_work_and_retained_capacity() {
    for (operation, exact) in [
        ("dict.get a 1", 4),
        ("dict.insert a 1 2", 8),
        ("dict.remove a 1", 5),
    ] {
        for work in [exact - 1, exact] {
            let expected = if work == exact {
                "Ok _"
            } else {
                "Err limits.WorkLimit"
            };
            check(&format!("e: dict.Dict<Integer,Integer> = dict.empty (limits.Limits 1 {work})\na = unwrap (dict.insert e 1 1)\n({operation}) | {{ {expected} => (dict.entries a) == (Ok (vector [(1,1)])), _ => False }}"));
        }
    }
    for work in [4, 5] {
        let expected = if work == 5 {
            "Ok _"
        } else {
            "Err limits.WorkLimit"
        };
        check(&format!("e: queue.Queue<Integer> = queue.empty (limits.Limits 3 {work})\na = unwrap (queue.push (unwrap (queue.push (unwrap (queue.push e 1)) 2)) 3)\n(queue.pop a) | {{ {expected} => (queue.peek a) == (Ok (Just 1)), _ => False }}"));
    }
    for (operation, exact) in [("set.contains a 1", 4), ("set.remove a 1", 5)] {
        for work in [exact - 1, exact] {
            let expected = if work == exact {
                "Ok _"
            } else {
                "Err limits.WorkLimit"
            };
            check(&format!("e: set.Set<Integer> = set.empty (limits.Limits 1 {work})\na = unwrap (set.insert e 1)\n({operation}) | {{ {expected} => True, _ => False }}"));
        }
    }
    for (module, ty) in [("queue", "Queue"), ("heap", "Heap")] {
        check(&format!("e: {module}.{ty}<Integer> = {module}.empty (limits.Limits 1 1000)\na = unwrap ({module}.push e 1)\n({module}.push a 2) | {{ Err limits.EntryLimit => ({module}.peek a) == (Ok (Just 1)), _ => False }}"));
    }
    check(
        r#"
e: dict.Dict<Integer,Integer> = dict.empty (limits.Limits 1 100)
a = unwrap (dict.insert e 1 1)
(dict.insert a 2 2) | { Err limits.EntryLimit => (dict.entries a) == (Ok (vector [(1,1)])), _ => False }
"#,
    );
    check(
        r#"
e: set.Set<Integer> = set.empty (limits.Limits 1 100)
a = unwrap (set.insert e 1)
b = unwrap (set.insert a 1)
(set.insert b 2) | { Err limits.EntryLimit => (set.contains a 1) == (Ok True), _ => False }
"#,
    );
}

#[test]
fn common_limit_and_error_reexports_keep_nominal_identity() {
    check(
        r#"
use ds_limits as canonical
same: canonical.Limits -> limits.Limits = x => x
same_error: canonical.Error -> limits.Error = x => x
e: dict.Dict<Integer,Integer> = dict.empty (same (canonical.Limits 0 1))
(dict.insert e 1 1) | { Err error => (same_error error) == limits.EntryLimit, _ => False }
"#,
    );
}

#[test]
fn binary_set_and_nonempty_heap_work_is_shared_and_inclusive() {
    for (operation, key, exact) in [("union",2,8),("intersection",1,7),("difference",2,7)] {
        for work in [exact - 1, exact] {
            let expected = if work == exact { "Ok _" } else { "Err limits.WorkLimit" };
            check(&format!("e: set.Set<Integer> = set.empty (limits.Limits 2 {work})\nr: set.Set<Integer> = set.empty (limits.Limits 3 1000)\na = unwrap (set.insert e 1)\nb = unwrap (set.insert r {key})\n(set.{operation} a b) | {{ {expected} => (set.contains a 1, set.contains b {key}) == (Ok True, Ok True), _ => False }}"));
        }
    }
    for work in [33,34] {
        let expected = if work == 34 { "Ok _" } else { "Err limits.WorkLimit" };
        check(&format!("e: heap.Heap<Integer> = heap.empty (limits.Limits 2 {work})\na = unwrap (heap.push e 1)\n(heap.push a 2) | {{ {expected} => (heap.peek a) == (Ok (Just 1)), _ => False }}"));
    }
}

#[test]
fn generic_tuple_witness_controls() {
    for (name, body) in [
        ("direct", "key: Integer * String = (1, \"one\")\nkey == key"),
        ("generic", "same: Eq k => k -> k -> Bool = a b => a == b\nsame (1, \"one\") (1, \"one\")"),
        ("fold", "query: Eq k => Vec<k * v> -> k -> Bool = items key => items | fold True (found (stored, _) => stored == key)\nitems: Vec<(Integer * String) * Integer> = [((1, \"one\"), 1)]\nquery items (1, \"one\")"),
        ("typed_fold", "query: Eq k => Vec<k * v> -> k -> Bool = items key => items | fold True (found (stored, _) => {\n typed: k = stored\n typed == key\n})\nitems: Vec<(Integer * String) * Integer> = [((1, \"one\"), 1)]\nquery items (1, \"one\")"),
        ("helper_fold", "same: Eq k => k -> k -> Bool = a b => a == b\nquery: Eq k => Vec<k * v> -> k -> Bool = items key => items | fold True (found (stored, _) => same stored key)\nitems: Vec<(Integer * String) * Integer> = [((1, \"one\"), 1)]\nquery items (1, \"one\")"),
        ("nested_fold", "query: Eq k => Vec<k * v> -> k -> Result<Bool, String> = items key => items | fold (Ok True) (state (stored, _) => state | { Ok _ => Ok (stored == key), Err e => Err e })\nitems: Vec<(Integer * String) * Integer> = [((1, \"one\"), 1)]\nquery items (1, \"one\")"),
        ("nested_alias", "query: Eq k => Vec<k * v> -> k -> Result<Bool, String> = items key => items | fold (Ok True) (state (stored, _) => state | { Ok _ => {\n a = stored\n b = key\n Ok (a == b)\n}, Err e => Err e })\nitems: Vec<(Integer * String) * Integer> = [((1, \"one\"), 1)]\nquery items (1, \"one\")"),
        ("nested_typed", "query: Eq k => Vec<k * v> -> k -> Result<Bool, String> = items key => items | fold (Ok True) (state (stored, _) => state | { Ok _ => {\n a: k = stored\n b: k = key\n Ok (a == b)\n}, Err e => Err e })\nitems: Vec<(Integer * String) * Integer> = [((1, \"one\"), 1)]\nquery items (1, \"one\")"),
        ("nested_helper", "same: Eq k => k -> k -> Bool = a b => a == b\nquery: Eq k => Vec<k * v> -> k -> Result<Bool, String> = items key => items | fold (Ok True) (state (stored, _) => state | { Ok _ => Ok (same stored key), Err e => Err e })\nitems: Vec<(Integer * String) * Integer> = [((1, \"one\"), 1)]\nquery items (1, \"one\")"),
        ("captured_fold", "query: Eq k => Vec<k * v> -> k -> Bool = items key => items | fold True (found (stored, _) => key == key)\nitems: Vec<(Integer * String) * Integer> = [((1, \"one\"), 1)]\nquery items (1, \"one\")"),
    ] {
        let module = parse(lex(body)).unwrap();
        let unit = match check::check(&module, &Declarations::new(), &[], check::Options::default()) { Ok(unit) => unit, Err(e) => { println!("TUPLE CHECK {name}\n{body}\n{e:?}"); continue; } };
        let program = compile::compile(&unit);
        let result = Machine::new(Some(1_000_000)).run(&program);
        println!("TUPLE CONTROL {name}\n{body}\n{result:?}");
    }
}
