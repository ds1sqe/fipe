//! Facts and entry checks for container elements, lengths and payloads.

use super::*;

#[test]
fn entries_reach_container_parts_and_payloads() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "xs: Vec<Integer> = [1, 300]").diagnostics,
        []
    );
    assert_ne!(line(&mut session, "ys: Vec<U8> = xs").diagnostics, []);
    assert_eq!(line(&mut session, "m = Just 300").diagnostics, []);
    assert_ne!(line(&mut session, "n: Maybe<U8> = m").diagnostics, []);
    assert_eq!(line(&mut session, "empty: Vec<U8> = []").checks, []);
    session.strict(true);
    let empty = line(&mut session, "nothing: Maybe<U8> = Nothing");
    assert_eq!(empty.diagnostics, []);
    assert_eq!(empty.checks, []);
}

#[test]
fn text_length_counts_utf8_bytes_and_branches_join() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "type Tiny: String where self.len <= 2").diagnostics,
        []
    );
    assert_ne!(line(&mut session, "t: Tiny = \"éa\"").diagnostics, []);
    assert_eq!(line(&mut session, "flag = True").diagnostics, []);
    let report = line(&mut session, "n: U8 = if flag { 2 } else { 200 }");
    assert_eq!(report.diagnostics, []);
    assert_eq!(report.checks, []);
}

#[test]
fn sequence_literals_enter_limited_elements() {
    for text in [
        "xs: Vec<U8> = [1, 2, 300]",
        "xs: Deque<U8> = [300]",
        "xs: Vec<Vec<U8>> = [[300]]",
    ] {
        let mut session =
            fipe::session::Session::new(fipe::decl::Declarations::new());
        assert_ne!(line(&mut session, text).diagnostics, [], "{text}");
    }
}

#[test]
fn bound_tuples_enter_each_limited_part() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(line(&mut session, "t = (1, 300)").diagnostics, []);
    assert_ne!(line(&mut session, "ends: U8 * U8 = t").diagnostics, []);
}

#[test]
fn known_array_length_does_not_make_elements_exact() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "is_sorted = v => True",
        "type Sorted3: [Integer; 3] where Compile (is_sorted self)",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, []);
    }
    assert_ne!(
        line(&mut session, "f: [Integer; 3] -> Sorted3 = xs => xs").diagnostics,
        []
    );
}

#[test]
fn fact_printer_distinguishes_unknown_empty_and_exact_parts() {
    use fipe::typed::known::{End, Known, Range};
    let mut unknown = Known::default();
    unknown.range = Some(Range::unknown());
    assert_eq!(unknown.to_string(), "");
    let empty = Known {
        range: Some(Range {
            lo: End::Finite(1.into()),
            hi: End::Finite(0.into()),
        }),
        ..Known::default()
    };
    assert_eq!(empty.to_string(), "range empty\n");
    let mut text = Known::default();
    let part = Known {
        exact: Some("\"fipe\"".into()),
        ..Known::default()
    };
    text.parts.push(("name".into(), part));
    assert_eq!(text.to_string(), "parts name: \"fipe\"\n");
}

#[test]
fn brackets_receive_places_through_operators_pipes_and_payloads() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "v: Vec<Integer> = [1, 2, 3]",
        "fv: Vec<Integer> -> Integer = xs => 1",
        "v ++ [4]",
        "v == [1, 2, 3]",
        "[4] | fv",
        "m: Maybe<Vec<Integer>> = Just [1]",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, [], "{text}");
    }
}

#[test]
fn arbitrary_sequence_places_enter_elements_before_calling_sequence() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type Buf<T>: Sequence<T> { len: Integer }",
        "impl Buf<T>: Sequence<T> { sequence = slots => Self 1000 }",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, []);
    }
    assert_ne!(line(&mut session, "b: Buf<U8> = [300]").diagnostics, []);
}

#[test]
fn unknown_sum_payload_limits_remain_open() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "type Choice<A> { Pick(value: A), Empty }")
            .diagnostics,
        []
    );
    let report =
        line(&mut session, "f: Choice<Integer> -> Choice<U8> = x => x");
    assert_eq!(report.diagnostics, []);
    assert_ne!(report.checks, []);
}
