//! `:undo`: the session, machine, loaded files and host after lines are
//! taken back.

use super::*;

/// What `input` writes, without the prompts.
fn typed(repl: &mut Repl, input: &str) -> String {
    unprompted(test_feed(repl, input.as_bytes()))
}

#[test]
fn undo_takes_back_the_last_lines_and_their_names_are_free() {
    let mut repl = Repl::new();
    typed(&mut repl, "a = 1\n\nb = a + 1\n\nc = b + 1\n\n");
    assert_eq!(typed(&mut repl, ":undo\n"), "took back: c = b + 1\n");
    assert_eq!(
        typed(&mut repl, ":undo 2\n"),
        "took back: a = 1\ntook back: b = a + 1\n"
    );
    assert!(typed(&mut repl, "a\n\n").contains("unknown name"));
    assert_eq!(typed(&mut repl, "a = \"text\"\n\na\n\n"), "\"text\"\n");
    assert!(typed(&mut repl, ":t\n").contains("String"));
}

#[test]
fn ast_shows_the_line_that_stands_after_an_undo() {
    let mut repl = Repl::new();
    typed(&mut repl, "a = 1\n\n");
    let tree = typed(&mut repl, ":ast\n");
    typed(&mut repl, "b = \"two\"\n\n");
    assert_ne!(typed(&mut repl, ":ast\n"), tree);
    typed(&mut repl, ":undo\n");
    assert_eq!(typed(&mut repl, ":ast\n"), tree);
}

#[test]
fn undo_after_a_failed_line_takes_back_the_line_before_it() {
    let mut repl = Repl::new();
    typed(&mut repl, "a = 1\n\nb = 2\n\n");
    // A run that ends in a Fault, and a line the checker refuses.
    let text = typed(&mut repl, "c: Integer = fault \"stop\"\n\nnosuch\n\n");
    assert!(
        text.contains("stop") && text.contains("unknown name"),
        "{text}"
    );
    assert_eq!(typed(&mut repl, ":undo\n"), "took back: b = 2\n");
    assert_eq!(typed(&mut repl, "a\n\n"), "1\n");
}

#[test]
fn undo_of_more_than_is_kept_changes_nothing() {
    let mut repl = Repl::new();
    assert_eq!(
        typed(&mut repl, ":undo\n"),
        "error[REP023] repl.undo: can take back 0 lines, not 1\n"
    );
    typed(&mut repl, "n = 0\n\n");
    for n in 1..=20 {
        typed(&mut repl, &format!("n = {n}\n\n"));
    }
    assert_eq!(
        typed(&mut repl, ":undo 21\n"),
        "error[REP023] repl.undo: can take back 20 lines, not 21\n"
    );
    assert_eq!(typed(&mut repl, "n\n\n"), "20\n");
    // `n` above was a line too: 19 assignments and it.
    assert_eq!(typed(&mut repl, ":undo 20\n").lines().count(), 20);
    assert_eq!(typed(&mut repl, "n\n\n"), "1\n");
    for argument in ["0", "-1", "two"] {
        let text = typed(&mut repl, &format!(":undo {argument}\n"));
        assert!(text.contains("expects a count of 1 or more"), "{text}");
    }
}

#[test]
fn an_undone_load_asks_for_its_file_again() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":load a/m\n");
    let id = file_request(&outs, "a/m.fipe");
    test_file(&mut repl, &id, "a/m.fipe", Some("pub a = 1\n")).unwrap();
    assert_eq!(typed(&mut repl, ":undo\n"), "took back: use m\n");
    assert!(typed(&mut repl, "m.a\n\n").contains("unknown name"));
    let outs = test_feed(&mut repl, b":load b/m\n");
    let id = file_request(&outs, "b/m.fipe");
    test_file(&mut repl, &id, "b/m.fipe", Some("pub a = 2\n")).unwrap();
    assert_eq!(typed(&mut repl, "m.a\n\n"), "2\n");
}

#[test]
fn undo_keeps_the_budget_and_strict_that_are_set_now() {
    const HEAVY: &str = "sum (map (n => n * n) [1, 2, 3, 4, 5, 6, 7, 8])\n\n";
    let mut repl = Repl::new();
    repl.budget(20);
    typed(&mut repl, "a = 1\n\n");
    assert!(typed(&mut repl, HEAVY).contains("budget"));
    typed(&mut repl, ":undo\n");
    assert!(typed(&mut repl, HEAVY).contains("budget"));
    assert_eq!(typed(&mut repl, "a = 1\n\na\n\n"), "1\n");
    // Set after the line that `:undo` goes back before.
    repl.budget(1_000);
    repl.strict(true);
    typed(&mut repl, ":undo 2\n");
    assert_eq!(typed(&mut repl, HEAVY), "204\n");
    let open = typed(&mut repl, "half = n => n / 2\n\n:checks\n");
    let mut strict = Repl::new();
    strict.strict(true);
    assert_eq!(open, typed(&mut strict, "half = n => n / 2\n\n:checks\n"));
}

#[test]
fn undo_says_that_a_host_call_stays_done_and_does_not_repeat_it() {
    let mut repl = hosted();
    let outs = test_feed(&mut repl, b":host\n");
    host(&mut repl, outs);
    test_feed(&mut repl, b"use text\n\n");
    let outs = test_feed(&mut repl, b"x = text.trim \" a \"\n\n");
    let id = call_request(&outs);
    test_answer(&mut repl, &id, |_| Reply::Value(Ok(Value::text("a"))))
        .unwrap();
    test_feed(&mut repl, b"y = 2\n\n");
    let text = written(test_feed(&mut repl, b":undo\n"));
    assert_eq!(text, "took back: y = 2\nfipe> ");
    let text = written(test_feed(&mut repl, b":undo\n"));
    assert_eq!(
        text,
        "took back: x = text.trim \" a \"\n\
         What a line that was taken back did outside stays done.\nfipe> "
    );
    assert_eq!(repl.host_mut().calls, 1);
}

#[test]
fn a_host_reload_leaves_no_line_to_take_back() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b"a = 1\n\n:host\n");
    host(&mut repl, outs);
    assert!(typed(&mut repl, ":undo\n").contains("can take back 0 lines"));
    assert_eq!(typed(&mut repl, "a\n\n"), "1\n");
}
