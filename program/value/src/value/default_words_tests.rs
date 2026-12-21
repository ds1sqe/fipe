use super::no_default;
use crate::{
    hir::{Meaning, Module, Tables, Type},
    token::Magnitude,
};
use alloc::{boxed::Box, string::String, vec, vec::Vec};

fn meaning(label: &str, namespace: usize, parameters: Vec<usize>) -> Meaning {
    Meaning {
        resource: false,
        parameter_kinds: parameters.iter().map(|_| false).collect(),
        label: label.into(),
        namespace,
        parameters,
        constructors: vec![],
    }
}

fn item(index: usize) -> Type {
    Type::Meaning {
        index,
        arguments: vec![],
    }
}

fn function(input: Type, output: Type) -> Type {
    Type::Function {
        parameter: Box::new(input),
        result: Box::new(output),
    }
}

fn number(n: u64) -> Type {
    Type::Number(Magnitude::from(n))
}

/// Meanings: 0 Integer, 1 String, 2 fruit.Point, 3 seed.Point, 4 Bowl<_>.
fn tables(sessions: Vec<Option<Type>>) -> Tables {
    Tables {
        namespaces: vec!["prelude".into(), "fruit".into(), "seed".into()],
        meanings: vec![
            meaning("Integer", 0, vec![]),
            meaning("String", 0, vec![]),
            meaning("Point", 1, vec![]),
            meaning("Point", 2, vec![]),
            meaning("Bowl", 1, vec![4]),
        ],
        session_meanings: sessions,
        ..Tables::default()
    }
}

fn words(ty: &Type, tables: &Tables) -> String {
    no_default(ty, tables)
}

#[test]
fn a_function_is_written_with_the_arrows_of_the_language() {
    let t = tables(vec![]);
    let ty = function(function(item(0), item(1)), function(item(0), item(1)));
    assert_eq!(
        words(&ty, &t),
        "no default for the type (Integer -> String) -> Integer -> String"
    );
}

#[test]
fn groups_follow_the_precedence_of_the_checker() {
    let t = tables(vec![]);
    let pair = Type::Tuple(vec![item(0), item(1)]);
    let ty =
        function(Type::Not(Box::new(Type::All(vec![item(0), item(2)]))), pair);
    assert_eq!(
        words(&ty, &t),
        "no default for the type !(Integer & Point) -> Integer * String"
    );
    let either = Type::Packed(vec![item(0), Type::All(vec![item(1), item(4)])]);
    assert_eq!(
        words(&either, &t),
        "no default for the type Integer | String & Bowl"
    );
    let array = Type::Array {
        element: Box::new(Type::Unit),
        length: Box::new(Type::Parameter(4)),
    };
    assert_eq!(words(&array, &t), "no default for the type [(); _]");
}

#[test]
fn two_modules_with_one_name_are_told_apart() {
    let t = tables(vec![]);
    let alone = item(2);
    assert_eq!(words(&alone, &t), "Point has no default");
    let both = function(item(2), item(3));
    assert_eq!(
        words(&both, &t),
        "no default for the type fruit.Point -> seed.Point"
    );
}

/// Adds a `Point` of the entry (meaning 5), a `Point` of session line 3
/// (meaning 6), a `Point` of a file that is named `main` (meaning 7) and a
/// `Point` of a host module that is named `main` (meaning 8).
fn with_entry_and_line() -> Tables {
    let mut t = tables(vec![]);
    t.namespaces.extend([
        "main".into(),
        "line 3".into(),
        "main".into(),
        "main".into(),
    ]);
    t.entry_namespace = Some(3);
    t.modules.push(Module {
        namespace: 5,
        label: "main".into(),
        lines: vec![],
    });
    t.meanings.push(meaning("Point", 3, vec![]));
    t.meanings.push(meaning("Point", 4, vec![]));
    t.meanings.push(meaning("Point", 5, vec![]));
    t.meanings.push(meaning("Point", 6, vec![]));
    t
}

#[test]
fn a_name_of_the_entry_is_written_with_no_module() {
    let t = with_entry_and_line();
    assert_eq!(
        words(&function(item(5), item(2)), &t),
        "no default for the type Point -> fruit.Point"
    );
    assert_eq!(
        words(&function(item(5), item(7)), &t),
        "no default for the type Point -> main.Point"
    );
}

#[test]
fn a_host_module_named_main_is_told_from_the_entry() {
    let t = with_entry_and_line();
    assert_eq!(
        words(&function(item(8), item(5)), &t),
        "no default for the type main.Point -> Point"
    );
    assert_eq!(
        words(&function(item(5), item(8)), &t),
        "no default for the type Point -> main.Point"
    );
}

#[test]
fn tables_with_no_mark_have_no_entry() {
    let mut t = with_entry_and_line();
    t.entry_namespace = None;
    assert_eq!(
        words(&function(item(5), item(2)), &t),
        "no default for the type main.Point -> fruit.Point"
    );
}

#[test]
fn a_name_of_a_session_line_is_written_with_the_line() {
    let t = with_entry_and_line();
    assert_eq!(
        words(&function(item(6), item(3)), &t),
        "no default for the type session[3].Point -> seed.Point"
    );
}

#[test]
fn a_meaning_with_arguments_shows_them() {
    let t = tables(vec![]);
    let bowl = Type::Meaning {
        index: 4,
        arguments: vec![item(0)],
    };
    assert_eq!(words(&bowl, &t), "Bowl<Integer> has no default");
}

#[test]
fn a_number_and_a_parameter_are_not_shown_as_table_entries() {
    let t = tables(vec![]);
    assert_eq!(words(&number(21), &t), "no default for the number 21");
    assert_eq!(
        words(&number(u64::MAX), &t),
        "no default for the number 18446744073709551615"
    );
    assert_eq!(
        words(&Type::Parameter(4), &t),
        "no default for a type that is still a parameter"
    );
    let sum = Type::Sum(vec![number(34), Type::Parameter(4)]);
    assert_eq!(words(&sum, &t), "no default for the type 34 + _");
}

#[test]
fn an_index_past_the_tables_reads_as_a_blank() {
    let t = tables(vec![]);
    let ty = function(item(777), item(1));
    assert_eq!(words(&ty, &t), "no default for the type _ -> String");
}

#[test]
fn a_module_past_the_tables_leaves_the_name_alone() {
    let mut t = tables(vec![]);
    t.meanings.push(meaning("Point", 99, vec![]));
    let ty = function(item(2), item(5));
    assert_eq!(
        words(&ty, &t),
        "no default for the type fruit.Point -> Point"
    );
}

#[test]
fn a_session_names_the_refused_operation_and_the_type_it_stands_for() {
    let t = tables(vec![
        None,
        Some(item(1)),
        Some(Type::Session(1)),
        Some(Type::Session(4)),
        Some(Type::Session(3)),
        Some(Type::Session(5)),
    ]);
    assert_eq!(
        words(&Type::Session(0), &t),
        "no default for a session type that is not fixed yet"
    );
    for slot in [1, 2] {
        assert_eq!(
            words(&Type::Session(slot), &t),
            "a default is not made for a session type; this one stands for \
             String"
        );
    }
    assert_eq!(
        words(&Type::Session(77), &t),
        "no default for a session type that is not fixed yet"
    );
    for slot in [3, 4, 5] {
        assert_eq!(
            words(&Type::Session(slot), &t),
            "no default for a session type that leads round a ring of \
             session types"
        );
    }
}

#[test]
fn a_session_inside_a_type_is_written_by_what_it_stands_for() {
    let t = tables(vec![
        None,
        Some(item(1)),
        Some(Type::Meaning {
            index: 4,
            arguments: vec![Type::Session(2)],
        }),
    ]);
    let ty = function(Type::Session(1), Type::Session(2));
    assert_eq!(words(&ty, &t), "no default for the type String -> Bowl<_>");
    assert_eq!(
        words(&function(Type::Session(0), item(0)), &t),
        "no default for the type _ -> Integer"
    );
}

#[test]
fn a_label_with_a_line_break_is_kept_for_the_printer_to_escape() {
    let mut t = tables(vec![]);
    t.meanings.push(meaning("One\ntwo", 1, vec![]));
    assert_eq!(
        words(&function(item(0), item(5)), &t),
        "no default for the type Integer -> One\ntwo"
    );
}
