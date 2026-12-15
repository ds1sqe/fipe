//! Line editing, keyboard input, history and tab completion.

use super::*;
use fipe_repl_core::edit::{Completion, Editor, Event, Key, Keys};
use fipe_repl_core::Repl;

/// An editor after typing `text`.
fn typed(text: &str) -> Editor {
    let mut editor = Editor::new();
    editor.prompt("fipe> ");
    for c in text.chars() {
        assert_eq!(editor.key(Key::Char(c)), Event::Draw);
    }
    editor
}

/// The line and the cursor's column after the prompt.
fn state(editor: &Editor) -> (String, usize) {
    let view = editor.view();
    (view.text, view.cursor - view.prompt.len())
}

#[test]
fn typing_inserts_at_the_cursor() {
    let mut editor = typed("ac");
    editor.key(Key::Left);
    editor.key(Key::Char('b'));
    assert_eq!(state(&editor), ("abc".into(), 2));
    assert_eq!(editor.view().cursor, 8);
}

#[test]
fn enter_submits_and_empties_the_line() {
    let mut editor = typed("1 + 1");
    editor.key(Key::Home);
    assert_eq!(editor.key(Key::Enter), Event::Line("1 + 1".into()));
    assert_eq!(state(&editor), (String::new(), 0));
    assert_eq!(Editor::new().key(Key::Enter), Event::Line(String::new()));
}

#[test]
fn backspace_and_delete_remove_around_the_cursor() {
    let mut editor = typed("abcd");
    editor.key(Key::Left);
    assert_eq!(editor.key(Key::Backspace), Event::Draw);
    assert_eq!(state(&editor), ("abd".into(), 2));
    assert_eq!(editor.key(Key::Delete), Event::Draw);
    assert_eq!(state(&editor), ("ab".into(), 2));
    assert_eq!(editor.key(Key::Delete), Event::None);
    editor.key(Key::Home);
    assert_eq!(editor.key(Key::Backspace), Event::None);
}

#[test]
fn movement_stays_within_the_line() {
    let mut editor = typed("ab");
    assert_eq!(editor.key(Key::Right), Event::None);
    editor.key(Key::Home);
    assert_eq!(state(&editor), ("ab".into(), 0));
    assert_eq!(editor.key(Key::Left), Event::None);
    editor.key(Key::Right);
    assert_eq!(state(&editor), ("ab".into(), 1));
    editor.key(Key::End);
    assert_eq!(state(&editor), ("ab".into(), 2));
}

#[test]
fn kills_delete_to_either_end_or_a_word() {
    let mut editor = typed("one two  three");
    editor.key(Key::KillWord);
    assert_eq!(state(&editor), ("one two  ".into(), 9));
    editor.key(Key::KillWord);
    assert_eq!(state(&editor), ("one ".into(), 4));
    editor.key(Key::Left);
    editor.key(Key::Left);
    editor.key(Key::KillEnd);
    assert_eq!(state(&editor), ("on".into(), 2));
    editor.key(Key::Left);
    editor.key(Key::KillStart);
    assert_eq!(state(&editor), ("n".into(), 0));
}

#[test]
fn multibyte_text_edits_by_char() {
    let mut editor = typed("é→x");
    editor.key(Key::Left);
    editor.key(Key::Backspace);
    assert_eq!(state(&editor), ("éx".into(), 1));
}

#[test]
fn up_and_down_walk_the_history_and_keep_the_draft() {
    let mut editor = typed("first");
    editor.key(Key::Enter);
    for c in "second".chars() {
        editor.key(Key::Char(c));
    }
    editor.key(Key::Enter);
    editor.key(Key::Enter);
    editor.key(Key::Char('d'));
    editor.key(Key::Up);
    assert_eq!(state(&editor), ("second".into(), 6));
    editor.key(Key::Up);
    assert_eq!(state(&editor).0, "first");
    assert_eq!(editor.key(Key::Up), Event::None);
    editor.key(Key::Down);
    assert_eq!(state(&editor).0, "second");
    editor.key(Key::Down);
    assert_eq!(state(&editor), ("d".into(), 1));
    assert_eq!(editor.key(Key::Down), Event::None);
}

#[test]
fn a_repeated_line_is_kept_once() {
    let mut editor = typed("x");
    editor.key(Key::Enter);
    editor.key(Key::Char('x'));
    editor.key(Key::Enter);
    editor.key(Key::Up);
    editor.key(Key::Up);
    assert_eq!(state(&editor).0, "x");
    assert_eq!(editor.key(Key::Up), Event::None);
}

#[test]
fn ctrl_c_clears_and_ctrl_d_ends_only_an_empty_line() {
    let mut editor = typed("ab");
    editor.key(Key::Home);
    assert_eq!(editor.key(Key::Eof), Event::Draw);
    assert_eq!(state(&editor), ("b".into(), 0));
    assert_eq!(editor.key(Key::Interrupt), Event::Interrupt);
    assert_eq!(state(&editor), (String::new(), 0));
    assert_eq!(editor.key(Key::Eof), Event::End);
}

#[test]
fn bytes_decode_to_keys() {
    let mut keys = Keys::new();
    assert_eq!(
        keys.push(b"a\x1b[A\x1b[B\x1b[C\x1b[D\x1b[H\x1b[F\x1bOH\x1b[3~"),
        [
            Key::Char('a'),
            Key::Up,
            Key::Down,
            Key::Right,
            Key::Left,
            Key::Home,
            Key::End,
            Key::Home,
            Key::Delete,
        ]
    );
    assert_eq!(
        keys.push(b"\x01\x05\x0b\x15\x17\x03\x04\x7f\r\n\x09\x1b[1;5C"),
        [
            Key::Home,
            Key::End,
            Key::KillEnd,
            Key::KillStart,
            Key::KillWord,
            Key::Interrupt,
            Key::Eof,
            Key::Backspace,
            Key::Enter,
            Key::Tab,
        ]
    );
}

#[test]
fn cr_lf_is_one_enter_even_across_reads() {
    let mut keys = Keys::new();
    assert_eq!(
        keys.push(b"a\r\nb\n\n"),
        [
            Key::Char('a'),
            Key::Enter,
            Key::Char('b'),
            Key::Enter,
            Key::Enter,
        ]
    );
    assert_eq!(keys.push(b"\r"), [Key::Enter]);
    assert_eq!(
        keys.push(b"\nc\r\r"),
        [Key::Char('c'), Key::Enter, Key::Enter,]
    );
}

#[test]
fn an_invalid_utf8_byte_drops_only_itself() {
    let mut keys = Keys::new();
    assert_eq!(keys.push(b"\xc3A"), [Key::Char('A')]);
    assert_eq!(keys.push(b"\xe2B\xffC"), [Key::Char('B'), Key::Char('C')]);
    assert_eq!(keys.push(b"\xc0\x80D"), [Key::Char('D')]);
}

#[test]
fn a_split_sequence_or_char_waits_for_its_rest() {
    let mut keys = Keys::new();
    assert_eq!(keys.push(b"\x1b["), []);
    assert_eq!(keys.push(b"D\xc3"), [Key::Left]);
    assert_eq!(keys.push(b"\xa9"), [Key::Char('é')]);
}

#[test]
fn the_prompt_follows_the_entry_and_interrupt_drops_it() {
    let mut repl = Repl::new();
    test_feed(&mut repl, &[]);
    assert_eq!(repl.prompt(), "fipe> ");
    assert_eq!(super::written(test_feed(&mut repl, b"(1 +\n")), "....> ");
    assert_eq!(repl.prompt(), "....> ");
    assert_eq!(super::written(repl.interrupt()), "fipe> ");
    assert_eq!(super::written(test_feed(&mut repl, b"2\n\n")), "2\nfipe> ");
}

/// The candidates for the line typed so far.
fn candidates(repl: &mut Repl, before: &str) -> (String, Vec<String>) {
    let completion = repl.complete(before);
    (completion.partial, completion.candidates)
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| String::from(*name)).collect()
}

#[test]
fn tab_completes_a_host_module_member() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":host\n");
    super::host(&mut repl, outs);
    let found = candidates(&mut repl, "fs.li");
    assert_eq!(found, ("li".into(), names(&["list"])));
    assert!(candidates(&mut repl, "f").1.contains(&"fs".into()));
}

#[test]
fn tab_completes_commands_at_a_line_s_start() {
    let mut repl = Repl::new();
    assert_eq!(
        candidates(&mut repl, " :ho"),
        (":ho".into(), names(&[":host"]))
    );
    assert_eq!(candidates(&mut repl, ":").1.len(), 10);
    assert_eq!(candidates(&mut repl, ":he").1, names(&[":help"]));
}

#[test]
fn a_dot_after_nothing_or_a_dot_offers_no_member() {
    let mut repl = Repl::new();
    test_feed(&mut repl, b"x = \"a\"\n\n");
    assert_eq!(candidates(&mut repl, "..").1, names(&[]));
    assert_eq!(candidates(&mut repl, "x..").1, names(&[]));
    assert_eq!(candidates(&mut repl, "1 + .").1, names(&[]));
}

#[test]
fn tab_completes_session_names_and_prelude_names() {
    let mut repl = Repl::new();
    test_feed(
        &mut repl,
        b"zeta_one = 1\nzeta_two = 2\n\ntype Zed { Zork }\n\n",
    );
    let found = candidates(&mut repl, "1 + zeta_");
    assert_eq!(found.1, names(&["zeta_one", "zeta_two"]));
    assert_eq!(candidates(&mut repl, "Zo").1, names(&["Zork"]));
    assert!(candidates(&mut repl, "le").1.contains(&"len".into()));
    assert_eq!(candidates(&mut repl, "\"zeta_").1, names(&[]));
    assert_eq!(candidates(&mut repl, "1 + ").1, names(&[]));
}

#[test]
fn tab_completes_a_value_s_fields_and_impl_members() {
    let mut repl = Repl::new();
    test_feed(
        &mut repl,
        b"type Pt { px: Integer, py: Integer }\n\
          impl Pt { pnorm = self => self.px + self.py }\n\
          \n\
          here = Pt { px: 1, py: 2 }\n\n",
    );
    let found = candidates(&mut repl, "here.p");
    assert_eq!(found, ("p".into(), names(&["pnorm", "px", "py"])));
}

#[test]
fn one_candidate_inserts_several_insert_their_prefix_then_list() {
    let mut editor = typed("x = fs.li");
    assert_eq!(editor.key(Key::Tab), Event::Complete("x = fs.li".into()));
    let one = Completion {
        partial: "li".into(),
        candidates: names(&["list"]),
    };
    assert_eq!(editor.complete(one), Event::Draw);
    assert_eq!(state(&editor), ("x = fs.list".into(), 11));
    let mut editor = typed("ze");
    let several = Completion {
        partial: "ze".into(),
        candidates: names(&["zeta_one", "zeta_two"]),
    };
    editor.key(Key::Tab);
    assert_eq!(editor.complete(several.clone()), Event::Draw);
    assert_eq!(state(&editor), ("zeta_".into(), 5));
    editor.key(Key::Tab);
    let rest = Completion {
        partial: "zeta_".into(),
        ..several.clone()
    };
    assert_eq!(
        editor.complete(rest.clone()),
        Event::List(several.candidates)
    );
    editor.key(Key::Char('o'));
    editor.key(Key::Backspace);
    editor.key(Key::Tab);
    assert_eq!(editor.complete(rest), Event::None);
    assert_eq!(editor.complete(Completion::default()), Event::None);
}

#[test]
fn the_view_classes_the_line_by_token() {
    use fipe_repl_core::highlight::Class;
    let editor = typed("if é | Just 1.5 ++ \"a\" # note");
    let view = editor.view();
    let spelled: Vec<(String, Class)> = view
        .classes
        .iter()
        .map(|(range, class)| {
            (
                view.text
                    .chars()
                    .skip(range.start)
                    .take(range.len())
                    .collect(),
                *class,
            )
        })
        .collect();
    assert_eq!(
        spelled,
        [
            ("if".into(), Class::Keyword),
            ("é".into(), Class::String),
            ("|".into(), Class::Operator),
            ("Just".into(), Class::Constructor),
            ("1.5".into(), Class::Number),
            ("++".into(), Class::Operator),
            ("\"a\"".into(), Class::String),
            ("# note".into(), Class::Comment),
        ]
    );
    let open = typed("x = 'abc");
    let last = open.view().classes.last().cloned();
    assert_eq!(last, Some((4..8, Class::String)));
}
