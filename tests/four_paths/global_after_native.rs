//! Global callable reads after native operations and written rows.

use super::*;

// A global callable read after a native call on the same line: the call
// entered every written row it runs, none of which writes the global, so
// each checked path runs it at its ordinary twin's fuel. A written row
// the call does not enter keeps the checked paths refused.
const TABLE: [&str; 4] = [
    "type Row { x: I64, sq: I64 }",
    "table: Vec<Row> = [Row 10 100, Row 20 400, Row 30 900, Row 40 1600]",
    "score: I64 -> Natural -> I64 = k t => \
         table | filter (r => r.x > t) | map (r => r.sq * k) | sum",
    "doubled = score 2",
];
const KEY: &str = "type K: Ord { n: Integer }\n\
                       impl K: Ord { cmp = self other => \
                       if self.n < other.n { Less } else { Greater } }";
const SORTED: &str = "(xs | sort --by key | { [a, b, c] => \
                          a * 100 + b * 10 + c, _ => 0 }) + (f (inc 1))";

fn sorted<'a>(key: &[&'a str]) -> Vec<&'a str> {
    let mut entries = vec![
        KEY,
        "inc: Integer -> Integer = x => x + 1",
        "xs: Vec<Integer> = [3, 1, 2]",
        "step: (Integer -> Integer) -> Integer -> (Integer -> Integer) \
             = acc item => acc",
        "f: Integer -> Integer = xs | fold (x => x + 10) step",
    ];
    entries.extend(key);
    entries.push(SORTED);
    entries
}

#[test]
fn a_global_callable_read_after_a_native_call_runs() {
    for (line, value) in [
        (
            "(table | filter (r => r.x > 15) | map (r => r.sq) | sum, \
                 doubled 15)",
            (2900, 5800),
        ),
        ("(doubled 15, doubled 25)", (5800, 5000)),
    ] {
        let mut entries = TABLE.to_vec();
        entries.push(line);
        let value = Value::Tuple(Rc::new(vec![int(value.0), int(value.1)]));
        gate_g::assert_ends(&entries, None, 0, |end| {
            *end == End::Value(value.clone())
        });
    }
    let entries = sorted(&[
        "type W: Ord { inner: K }",
        "key: Integer -> W = x => W (K x)",
    ]);
    gate_g::assert_ends(&entries, None, 0, |end| *end == End::Value(int(135)));
}

#[test]
fn a_written_row_the_native_does_not_enter_stays_refused() {
    let entries = sorted(&[
        "type W: Ord { items: Vec<K> }",
        "key: Integer -> W = x => { items: Vec<K> = [K x]\nW items }",
    ]);
    let [script, checked_script, session, checked_session] =
        gate_g::ends(&entries, None);
    assert_eq!(script.0, End::Value(int(135)));
    assert_eq!(session.0, End::Value(int(135)));
    for end in [checked_script.0, checked_session.0] {
        assert!(
            matches!(&end, End::Refused(r) if r.starts_with("Incomplete")),
            "{end:?}"
        );
    }
}

/// The sorted key's written `cmp` row reads a global, asks the host,
/// or forces `f`'s own initializer inside the sort.
#[test]
fn a_written_cmp_row_with_effects_runs_or_is_refused() {
    for (global, cmp, calls, early) in [
        (
            "g: Integer = xs | fold 0 (a b => a + b)",
            "self.n + g < other.n + g",
            0,
            false,
        ),
        (
            "g: Integer = host.good 0",
            "self.n + g < other.n + g",
            1,
            false,
        ),
        ("g: Integer = 0", "(host.good self.n) < other.n", 3, false),
        // The script stores `f` inside the sort; the checked script
        // refuses that read before its store. A session stored `f`
        // on an earlier line.
        ("g: Integer = 0", "(f self.n) < (f other.n)", 0, true),
    ] {
        let key = format!(
            "type K: Ord {{ n: Integer }}\nimpl K: Ord {{ cmp = self other \
                 => if {cmp} {{ Less }} else {{ Greater }} }}"
        );
        let mut entries = sorted(&[
            global,
            "type W: Ord { inner: K }",
            "key: Integer -> W = x => W (K x)",
        ]);
        // `K`'s row names `global` and `f`, so it follows them.
        entries.remove(0);
        entries.insert(entries.len() - 3, &key);
        entries.insert(0, "use host");
        let ends = gate_g::ends(&entries, None);
        for (path, (end, made, charged)) in
            ["script", "checked script", "session", "checked session"]
                .iter()
                .zip(&ends)
        {
            if early && *path == "checked script" {
                assert!(
                    matches!(end, End::Refused(r)
                        if r.starts_with("Incomplete")),
                    "{cmp}: {end:?}"
                );
                continue;
            }
            assert_eq!(*end, End::Value(int(135)), "{path}: {cmp}");
            assert_eq!(*made, calls, "{path}: {cmp}");
            let twin = if path.contains("script") { 0 } else { 2 };
            assert_eq!(*charged, ends[twin].2, "{path}: {cmp}");
        }
    }
}
