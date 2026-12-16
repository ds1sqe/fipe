//! Check reports, strict mode, proof, compile faults and budgets.

use super::*;

#[test]
fn checks_print_the_named_scheme_and_the_same_facts_as_type_queries() {
    let mut repl = Repl::new();
    let text = written(test_feed(&mut repl, b"a: U8 = 200\nb: U16 = 1000\n:t a + b\nsum2: U8 -> U8 -> U8 = x y => x + y\n:checks sum2\n"));
    assert!(text.contains("a + b: Integer\nexact 1200\n"), "{text}");
    assert!(text.contains("sum2: U8 -> U8 -> U8\n"), "{text}");
    assert_eq!(text.matches("eval, per call").count(), 1, "{text}");
    assert!(
        text.contains("eval, per call: the result, range 0..510, against U8 (unknown input)\n"),
        "{text}"
    );
}

#[test]
fn strict_mode_rejects_implicit_checks_and_survives_host_reload() {
    for reload in [false, true] {
        let mut repl = Repl::new();
        repl.strict(true);
        if reload {
            let outs = test_feed(&mut repl, b":host\n");
            host(&mut repl, outs);
        }
        let text = written(test_feed(
            &mut repl,
            b"sum2: U8 -> U8 -> U8 = x y => x + y\n\ng = x => U8 x\n:t g\n",
        ));
        assert!(text.contains("open entry"), "{text}");
        assert!(text.contains("g: Integer -> Integer"), "{text}");
        repl.strict(false);
        let text = written(test_feed(
            &mut repl,
            b"sum2: U8 -> U8 -> U8 = x y => x + y\n:t sum2\n",
        ));
        assert!(!text.contains("open entry"), "{text}");
        assert!(text.contains("sum2: U8 -> U8 -> U8"), "{text}");
    }
}

#[test]
fn checks_name_places_and_disambiguate_identical_results() {
    let text = written(test_feed(&mut Repl::new(), b"is_prime = n => n > 1\n\ntype Prime: Integer where is_prime self\n\nn: Prime = 7\n\nf: U8 -> U8 = x => x + 1\n\nh: U8 -> U8 = x => x + 1\n\ntake: U8 -> Integer = amount => amount\n\nuse_it = x => take x\n\ntype Box { value: U8 }\n\nbox_it = x => Box x\n\nwrap: Integer -> Maybe<U8> = x => Just x\n\nitems: Vec<Integer> -> Vec<U8> = xs => xs\n:checks\n"));
    for expected in [
        "binding n, exact 7, against Prime",
        "parameter amount",
        "field Box.value",
        "a payload",
        "an element",
        "the result at ",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    assert_eq!(text.matches("the result at ").count(), 2, "{text}");
    assert!(text.contains("the result at 1:10,"), "{text}");
    assert!(text.contains("the result at 1:10,"), "{text}");
    assert!(!text.contains("entry at"), "{text}");
    let named = written(test_feed(
        &mut Repl::new(),
        b"f: U8 -> U8 = x => x + 1\n:checks f\n",
    ));
    assert!(!named.contains("the result at "), "{named}");
}

#[test]
fn timing_and_holding_facts_are_visible_on_both_driver_paths() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":host\n");
    host(&mut repl, outs);
    // A line reading the host Faults, since the REPL wires none, and is
    // withdrawn: `:t` on the line itself shows its facts.
    let text = written(test_feed(&mut repl, b"use cli config\ntype Port: Integer where 0 < self, self <= config.max_port\n:t port: Port = cli.port\nport: Port = ([8080] | head)\n:checks port\nx = Compile (2 + 3)\n:t x\n:t rgb = cli.rgb\n"));
    assert!(text.contains("known at init"), "{text}");
    assert!(text.contains("init, once:"), "{text}");
    assert!(text.contains("against Port: 0 < self"), "{text}");
    assert!(
        text.contains("against Port: self <= config.max_port"),
        "{text}"
    );
    assert!(!text.contains("binding port at "), "{text}");
    assert!(text.contains("known at compile"), "{text}");
    assert!(text.contains("held Size<3>"), "{text}");
    let text = written(test_feed(&mut repl, b"type Flag: Bool & Bits<1>\ntype Mode: Size<1> { read: Flag, write: Flag, exec: Flag }\nm = Mode -read -write=False -exec\n:t m\n"));
    assert!(text.contains("held Size<1>, 3 of 8 bits"), "{text}");
    assert!(
        text.contains("parts read: True, write: False, exec: True"),
        "{text}"
    );
}

#[test]
fn written_tests_keep_sources_and_include_proved_siblings() {
    let mut repl = Repl::new();
    let text = written(test_feed(&mut repl, b"type Band: Integer where 0 <= self, self < 10\nf: U8 -> Band = n => n\n:checks f\n"));
    assert_eq!(text.matches("against Band:").count(), 1, "{text}");
    assert!(text.contains("against Band: self < 10"), "{text}");
    assert!(!text.contains("the result at "), "{text}");

    let outs = test_feed(&mut repl, b"use bands\n\n");
    let id = file_request(&outs, "bands.fipe");
    written(test_file(&mut repl, &id, "bands.fipe", Some("pub type Band: Integer where 0 <= self, self < 10\npub f: Integer -> Band = n => n\n")).unwrap());
    let text = written(test_feed(&mut repl, b":checks\n"));
    assert!(text.contains("against Band: 0 <= self"), "{text}");
    assert!(text.contains("against Band: self < 10"), "{text}");

    let mut repl = Repl::new();
    let mut outs = test_feed(&mut repl, b":host\n");
    for (path, source) in HOST {
        let id = file_request(&outs, path);
        let source = if path.ends_with("config.fipe") {
            format!("{source}\n## A host limit.\npub type HostBand: Integer where 0 <= self, self < 10\n")
        } else {
            source.into()
        };
        outs = test_file(&mut repl, &id, path, Some(&source)).unwrap();
    }
    written(outs);
    let text = written(test_feed(
        &mut repl,
        b"use config\nf: U8 -> config.HostBand = n => n\n:checks f\n",
    ));
    assert!(text.contains("against HostBand: self < 10"), "{text}");
    assert!(!text.contains("the result at "), "{text}");
}

#[test]
fn global_checks_name_their_functions_with_local_positions() {
    let text = written(test_feed(&mut Repl::new(),
        b"x = 1\n\nf: U8 -> U8 = x => x + 1\n\ng: U8 -> U8 = x => x + 1\n:checks\n",
    ));
    assert!(text.contains("f: eval, per call:"), "{text}");
    assert!(text.contains("g: eval, per call:"), "{text}");
    assert!(text.contains("at 1:10"), "{text}");
    assert!(!text.contains("at 3:10"), "{text}");
    // A member's open entry names its type and member.
    let text = written(test_feed(&mut Repl::new(), b"type L: Len { n: Natural }\nimpl L: Len { len: Self -> Natural = self => self.n - 1 }\n:checks\n"));
    assert!(text.contains("L.len: eval, per call:"), "{text}");
    // One proved by its body has none.
    let text = written(test_feed(&mut Repl::new(), b"type L: Len { n: Natural }\nimpl L: Len { len = self => self.n }\n:checks\n"));
    assert!(!text.contains("L.len:"), "{text}");
}

#[test]
fn timing_diagnostic_names_the_impure_input() {
    let text = written(test_feed(&mut Repl::new(), b":t Compile (sin 1.0)\n"));
    assert!(
        text.contains("1:10: error[TYP042] type.limit: timing requires compile; input `sin` is not pure"),
        "{text}"
    );
    assert!(text.contains("         ^^^"), "{text}");
}

#[test]
fn a_type_without_a_test_explains_how_to_enter_it() {
    let text = written(test_feed(
        &mut Repl::new(),
        b"type Flag: Bool & Bits<1>\n\nFlag True\n\n",
    ));
    assert!(
        text.contains("`Flag` has no test, so it is no gate"),
        "{text}"
    );
    assert!(text.contains("to<Flag>"), "{text}");
}

#[test]
fn a_refuted_entry_names_its_limit_and_value_at_its_place() {
    let mut repl = Repl::new();
    let text = written(test_feed(
        &mut repl,
        b"big = _ => 300\n\nx: U8 = big ()\n\n",
    ));
    assert!(
        text.contains("fault at 1:9: error[RUN005] run.refuted: refuted entry against U8: 300"),
        "{text}"
    );
}

/// A primality test written in the language.
const PRIME: &[u8] = b"trial = n d => if d * d > n { True } else { if n % d == 0 { False } else { trial n (d + 1) } }\n\n\
is_prime = n => n > 1 && trial n 2\n\n\
type Prime: Integer where is_prime self\n\n";

#[test]
fn a_named_test_on_an_exact_value_is_proved_at_compile_time() {
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, PRIME)), "fipe> ");
    assert_eq!(written(test_feed(&mut repl, b"p: Prime = 7\n\n")), "fipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b":checks p\n")),
        "p: Prime\nexact 7\nnames Prime\nknown at compile\n\
         compile, once: binding p, exact 7, against Prime: \
         proved at compile time on 7\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"q: Prime = 8\n\n")),
        "1:4: error[CHK005] check.refuted: refuted entry against Prime: 8\nq: Prime = 8\n   ^^^^^\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"n: U8 & Prime = 13\n\n")),
        "fipe> "
    );
    let text = written(test_feed(&mut repl, b":checks n\n"));
    assert!(
        text.contains("against Prime: proved at compile time on 13"),
        "{text}"
    );
}

#[test]
fn the_compile_budget_leaves_an_entry_open() {
    let mut repl = Repl::new();
    repl.compile_budget(10);
    assert_eq!(written(test_feed(&mut repl, PRIME)), "fipe> ");
    assert_eq!(written(test_feed(&mut repl, b"p: Prime = 7\n\n")), "fipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b":checks p\n")),
        "p: Prime\nexact 7\nnames Prime\nknown at compile\n\
         compile, once: binding p, exact 7, against Prime \
         (compile budget exhausted)\nfipe> "
    );
}

#[test]
fn a_program_literal_that_faults_is_a_check_error() {
    let mut repl = Repl::new();
    let mask = b"type Mask: Literal { bits: U8 }\n\n\
impl Mask: Literal {\n    literal = {\n        Whole { value, radix: 2, digits: 8 } => Self value,\n        _ => fault \"a Mask is written as eight binary digits\",\n    },\n}\n\n";
    assert_eq!(written(test_feed(&mut repl, mask)), "fipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b"m: Mask = 0b0000_1111\n\nm\n\n")),
        "Mask 15\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"k: Mask = 15\n\n")),
        "1:11: error[CHK009] check.message: the literal Faults reading Mask: a Mask is written as eight \
         binary digits\nk: Mask = 15\n          ^^\nfipe> "
    );
}

#[test]
fn a_compile_demand_is_shown_exact() {
    let mut repl = Repl::new();
    assert_eq!(
        written(test_feed(&mut repl, b"f = n => n * 6\n\n")),
        "fipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"x = Compile (f 7)\n\n")),
        "fipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b":t x\n")),
        "x: Integer\nexact 42\nknown at compile\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"z = Compile (1 / ([0] | head))\n\n")),
        "1:18: error[CHK002] check.divide-by-zero: the value demanded at compile time Faults: division by zero\n\
         z = Compile (1 / ([0] | head))\n                 ^^^^^^^^^^^^\nfipe> "
    );
}

#[test]
fn a_sequence_that_faults_on_its_bracket_is_a_check_error() {
    let mut repl = Repl::new();
    let pos = b"type Pos: Sequence<Integer> { first: Integer }\n\n\
impl Pos: Sequence<Integer> { sequence = xs => if (xs | head) > 0 { Self (xs | head) } else { fault \"not positive\" } }\n\n";
    assert_eq!(written(test_feed(&mut repl, pos)), "fipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b"p: Pos = [0]\n\n")),
        "1:10: error[CHK009] check.message: the sequence of Pos Faults on this bracket: not positive\n\
         p: Pos = [0]\n         ^^^\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"q: Pos = [3]\n\nq\n\n")),
        "Pos 3\nfipe> "
    );
}
