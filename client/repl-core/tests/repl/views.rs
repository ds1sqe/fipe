//! AST, IR and MIR displays for accepted lines and queries.

use super::*;

#[test]
fn ast_shows_the_last_accepted_line_as_a_tree() {
    let text = written(test_feed(&mut Repl::new(), b"f = x => x + 1\n:ast\n"));
    assert_eq!(
        text,
        "Bind\n  Name f\n  Arms\n    Arm\n      Name x\n      Binary +\n\
         \x20       Name x\n        Int 1\nfipe> "
    );
}

#[test]
fn ast_shows_a_checked_tuple() {
    let text = written(test_feed(&mut Repl::new(), b"pair = (1, 2)\n:ast\n"));
    assert_eq!(
        text,
        "Bind\n  Name pair\n  Tuple\n    Int 1\n    Int 2\nfipe> "
    );
}

#[test]
fn ast_shows_impl_claim() {
    let text = written(test_feed(
        &mut Repl::new(),
        b"impl Vec2: Mul<F64> { mul = k self => self }\n:ast\n",
    ));
    assert!(text.contains("Claim"), "{text}");
    assert!(text.contains("Mul"), "{text}");
    assert!(text.contains("F64"), "{text}");
}

#[test]
fn ir_shows_collected_supplies_modes_and_rebuilds() {
    let mut repl = Repl::new();
    let text = written(test_feed(
        &mut repl,
        b"g: Vec<Integer> -> Integer = xs => len xs\n\n:ir g 1 2 3\n",
    ));
    assert!(text.contains("collected into spot 0"), "{text}");
    let text = written(test_feed(&mut repl, b":ir Nothing || 4\n"));
    assert!(text.contains("or values"), "{text}");
    assert!(text.contains("by payload"), "{text}");
    let text = written(test_feed(&mut repl, b":ir Just 1 && Just 2\n"));
    assert!(text.contains("by family"), "{text}");
    let text = written(test_feed(
        &mut repl,
        b"m: Maybe<Integer> = Just 1\n\n:ir m |: (x => x + 1)\n",
    ));
    assert!(text.contains("good side of value"), "{text}");
    assert!(text.contains("rebuilt by wrapping"), "{text}");
}

#[test]
fn ir_queries_show_checked_operations_without_accepting() {
    let mut repl = Repl::new();
    let text = written(test_feed(&mut repl, b"x = 1\n:ir x + 2\n:ir\n"));
    assert!(text.contains("checked unit:"), "{text}");
    assert!(text.contains("call value"), "{text}");
    assert!(!text.contains("Span"), "{text}");
    assert!(!text.contains("start:"), "{text}");
    let text = written(test_feed(&mut repl, b":t x\n"));
    assert!(text.contains("Integer"), "{text}");
}

#[test]
fn ast_shows_visibility_imports_and_member_annotations() {
    let mut repl = Repl::new();
    written(test_feed(&mut repl, b"pub type P { pub x: Integer }\n"));
    let text = written(test_feed(&mut repl, b":ast\n"));
    assert!(
        text.contains("Type P pub") && text.contains("Field pub x"),
        "{text}"
    );
    written(test_feed(
        &mut repl,
        b"impl P { pub f: Integer -> Integer = n => n }\n",
    ));
    let text = written(test_feed(&mut repl, b":ast\n"));
    assert!(
        text.contains("Member pub f") && text.contains("Function"),
        "{text}"
    );
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b"use text\n\n");
    let id = file_request(&outs, "text.fipe");
    let text = written(
        test_file(&mut repl, &id, "text.fipe", Some("pub x = 1\n")).unwrap(),
    );
    assert_ne!(text, "");
    assert!(written(test_feed(&mut repl, b":ast\n")).contains("Use text"));
}

#[test]
fn mir_shows_bodies_locals_blocks_and_charges_in_words() {
    let mut repl = Repl::new();
    let text = written(test_feed(
        &mut repl,
        b"f = (w = 80) (c = (w / 8)) => c\n\n:mir f 16\n",
    ));
    assert!(text.contains("body 0: definition f"), "{text}");
    assert!(text.contains("constant 0 = 16"), "{text}");
    assert!(text.contains("_1 = constant 0"), "{text}");
    assert!(text.contains("call native prelude.div"), "{text}");
    assert!(
        text.contains("call body 0 (_1, _2) with meanings (Integer) into _0"),
        "{text}"
    );
    assert!(text.contains("block 0 charges"), "{text}");
    assert!(!text.contains("Span"), "{text}");
    let text =
        written(test_feed(&mut repl, b":mir if 1 == 1 { 2 } else { 3 }\n"));
    assert!(
        text.contains("switch _3: True to block 2, False to block 3"),
        "{text}"
    );
    assert!(text.contains("call native prelude.eq"), "{text}");
    let text = written(test_feed(&mut repl, b":mir with cwd /tmp { 1 }\n"));
    assert!(text.contains("push cwd = constant 0"), "{text}");
    assert!(text.contains("    pop\n"), "{text}");
}

#[test]
fn mir_without_an_argument_shows_the_last_accepted_line() {
    let mut repl = Repl::new();
    assert_eq!(
        written(test_feed(&mut repl, b":mir\n")),
        "error[REP007] repl.no-accepted-line: no accepted line\nfipe> "
    );
    let text = written(test_feed(&mut repl, b"x = 2.5\n:mir\n"));
    assert!(text.contains("constant 0 = 2.5"), "{text}");
    assert!(text.contains("global x = constant 0"), "{text}");
    let text = written(test_feed(&mut repl, b":mir (x, \"a\")\n"));
    assert!(text.contains("constant 0 = \"a\""), "{text}");
    assert!(text.contains("tuple (global x, constant 0)"), "{text}");
}

#[test]
fn ir_shows_literals_and_resolution_says_when_nothing_is_named() {
    let mut repl = Repl::new();
    let text = written(test_feed(&mut repl, b":ir 7 - 2\n"));
    assert!(text.contains("= literal 7 prepared by"), "{text}");
    assert!(text.contains("= literal 2 prepared by"), "{text}");
    let text = written(test_feed(&mut repl, b":r 1 + 2\n"));
    assert!(text.starts_with("no names to resolve"), "{text}");
}
