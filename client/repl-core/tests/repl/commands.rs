//! Prompts, help, command parsing and how type queries echo expressions.

use super::*;

#[test]
fn help_lists_every_command_on_one_line() {
    let text = written(test_feed(&mut Repl::new(), b":help\n"));
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 11, "{text}");
    for command in [":ast", ":r", ":t", ":ir", ":mir", ":load", ":checks"] {
        assert!(lines.iter().any(|line| line.starts_with(command)), "{text}");
    }
    assert!(lines[8].starts_with(":help [name]"), "{text}");
    assert!(lines[9].starts_with(":q "), "{text}");
    let text = written(test_feed(&mut Repl::new(), b":help :t\n:help :zz\n"));
    assert!(text.starts_with(":t [line]"), "{text}");
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(text.contains("unknown command :zz\n"), "{text}");
}

#[test]
fn help_on_a_name_prints_its_doc_and_type_as_t_does() {
    let mut repl = Repl::new();
    let help = written(test_feed(&mut repl, b":help len\n"));
    let types = written(test_feed(&mut repl, b":t len\n"));
    assert_eq!(help, types);
    assert!(help.contains("len: "), "{help}");
    let text =
        written(test_feed(&mut repl, b"## The answer.\nx = 42\n\n:help x\n"));
    assert!(text.contains("The answer.\nx: Integer\n"), "{text}");
    let text = written(test_feed(&mut repl, b":help nosuch\n:help 1 + 2\n"));
    assert_eq!(
        text,
        "no name `nosuch` in scope\n\
         usage: :help [name or :command]\nfipe> "
    );
}

#[test]
fn the_first_feed_prompts() {
    assert_eq!(
        test_feed(&mut Repl::new(), &[]),
        [Out::Write(b"fipe> ".to_vec())]
    );
}

#[test]
fn t_shows_the_last_binding_s_scheme() {
    let text =
        written(test_feed(&mut Repl::new(), b"add = a b => a + b\n:t\n"));
    let line = text.lines().next().unwrap();
    assert!(line.starts_with("add: "), "{text}");
    assert!(line.contains("->"), "{text}");
}

#[test]
fn t_queries_an_expression_s_type() {
    let text = written(test_feed(&mut Repl::new(), b":t 1 + 2\n"));
    assert_eq!(text, "1 + 2: Integer\nexact 3\nknown at compile\nfipe> ");
}

#[test]
fn type_echo_preserves_quote_bytes() {
    let text = written(test_feed(&mut Repl::new(), b":t 'a\n  b'\n"));
    assert!(text.contains("'a\n  b': String"), "{text}");
}

#[test]
fn t_reports_a_type_mismatch() {
    let text = written(test_feed(&mut Repl::new(), b"n = 1\n:t n + \"a\"\n"));
    let line = text.lines().next().unwrap();
    assert!(line.contains("expected"), "{text}");
    assert!(line.contains("found"), "{text}");
}

#[test]
fn q_exits() {
    assert_eq!(test_feed(&mut Repl::new(), b":q\nx\n"), [Out::Exit]);
}

#[test]
fn commands_use_words() {
    let text =
        written(test_feed(&mut Repl::new(), b"x = 1\n:r x\n:load\nSelf\n\n"));
    assert!(
        !text.contains("Local {") && !text.contains("Span {"),
        "{text}"
    );
    assert!(
        text.contains("<stem or path>") && text.contains("`Self` outside"),
        "{text}"
    );
}

#[test]
fn commands_accept_tabs_and_reject_extra_arguments() {
    let mut repl = Repl::new();
    assert!(written(test_feed(&mut repl, b":t\t1\n")).contains("1: Integer"));
    assert!(written(test_feed(&mut repl, b":q extra\n"))
        .contains("unknown command"));
    assert!(
        written(test_feed(&mut repl, b":ast extra\n")).contains("usage: :ast")
    );
    let outs = test_feed(&mut repl, b":host\tdirectory\n");
    file_request(&outs, "directory/commands.fipe");
}
