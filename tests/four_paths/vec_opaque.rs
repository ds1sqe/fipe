//! Vectors of opaque host values and their selected rows.

use super::*;

// A `Vec` of a host opaque type runs alike on every path: an opaque
// value holds no callable code can apply, so a reader needs no source.
// A walk over it still selects its row by the tag the Host built, so the
// checked paths keep refusing one.
fn header(rows: &str) -> Declarations {
    crate::common::host::header(&format!(
        "pub type P\n\
             impl P: Read {{ read: String -> Result<Self, ParseError> }}\n\
             {rows}\n\
             pub take: P -> String\npub mk: Integer -> P"
    ))
}

const SHOW: &str = "impl P: Show { show: (self: Self) -> String }";
const WRITTEN_ORD: &str = "impl P: Eq { eq: Self -> (self: Self) -> Bool \
                               = other self => True }\n\
                               impl P: Ord { cmp: Self -> (self: Self) \
                               -> Ordering = other self => Equal }";

#[test]
fn a_vec_of_a_host_opaque_type_runs_on_every_path() {
    let p = r#"p: host.P = "a""#;
    for (entries, value, calls) in [
        (vec![p, "[p] | len"], int(1), 1),
        (
            vec![p, "f: host.P -> Integer = q => [q] | len", "f p"],
            int(1),
            1,
        ),
        (
            vec![p, "[p] | map host.take"],
            Value::Seq(Rc::new(vec![Value::text("a")])),
            2,
        ),
    ] {
        for (path, end) in
            ["script", "checked script", "session", "checked session"]
                .iter()
                .zip(ends_counted_with_header(&entries, None, || header(SHOW)))
        {
            assert_eq!(
                end,
                (End::Value(value.clone()), calls),
                "{path}: {entries:?}"
            );
        }
    }
}

#[test]
fn a_walk_into_a_host_opaque_type_stays_refused() {
    let p = r#"p: host.P = "a""#;
    let written_show =
        "impl P: Show { show: (self: Self) -> String = self => take self }";
    let written_sum = "impl P: Add { add: Self -> (self: Self) -> Self \
                           = other self => self }\n\
                           impl P: Zero { zero: Self = mk 0 }";
    // `len` selects its written row by the tag too.
    let written_len =
        "impl P: Len { len: (self: Self) -> Natural = self => 7 }";
    // `sort` orders its keys by their tags, not by `P`'s `cmp` row.
    let written_ord = WRITTEN_ORD;
    for (rows, walk) in [
        (SHOW, vec![p, "[p] | show"]),
        (SHOW, vec![p, "[p] | map show"]),
        (written_show, vec![p, "[p] | show"]),
        (written_show, vec![p, "[p] | map show"]),
        (written_sum, vec![p, "s = [p] | sum", "1"]),
        (written_len, vec![p, "len p"]),
        (written_len, vec![p, "[p] | map len"]),
        (written_ord, vec![p, "[host.mk 2, host.mk 1] | sort | len"]),
        // A derived walk meets whatever the Host built at `Q`.
        (
            "pub type Q: Show\npub launder: a -> Q",
            vec![p, "[host.launder [1]] | show"],
        ),
    ] {
        let [script, checked_script, session, checked_session] =
            ends_counted_with_header(&walk, None, || header(rows));
        for (path, (end, _)) in [("script", script), ("session", session)] {
            assert!(
                matches!(end, End::Value(_)),
                "{path}: {walk:?} {rows:?}: {end:?}"
            );
        }
        for (path, (end, calls), expected) in [
            ("checked script", checked_script, 0),
            ("checked session", checked_session, 1),
        ] {
            assert!(
                matches!(&end, End::Refused(refusal)
                    if refusal.starts_with("Incomplete")),
                "{path}: {walk:?} {rows:?}: {end:?}"
            );
            assert_eq!(calls, expected, "{path}: {walk:?} {rows:?}");
        }
    }
}

/// A Host may not hand a script's record back as its opaque `P`,
/// bare or packed to a claim other than `P`: the reply fit refuses
/// it, so no walk can select the record's rows by its tag where `P`
/// names none. The ordinary machine Faults at the call, the checked
/// one refuses the reply, each after the one call, on the plain fit
/// and on the resource-charging one alike.
#[test]
fn a_script_record_does_not_fit_a_host_opaque_reply() {
    for resource in ["", "pub type resource Handle\npub h: Handle\n"] {
        a_script_record_does_not_fit_a_host_opaque_reply_under(resource);
    }
}

fn a_script_record_does_not_fit_a_host_opaque_reply_under(resource: &str) {
    let rows = format!(
        "{resource}{SHOW}\n{WRITTEN_ORD}\n\
             impl P: Len {{ len: (self: Self) -> Natural = self => 7 }}\n\
             pub type R {{ pub x: Integer }}\n\
             pub launder: a -> P\npub secret: Integer -> Integer"
    );
    let k = "type K: Ord & Show & Len { n: Integer }\n\
                 impl K: Eq { eq = other self => True }\n\
                 impl K: Ord { cmp = other self => { x = host.secret 8\nEqual } }\n\
                 impl K: Show { show = self => \"k\" }\n\
                 impl K: Len { len = self => 9 }";
    let laundered = "q = host.launder (K 1)";
    // A checked script still refuses a walk over `P` before it runs.
    for (entries, walk) in [
        (vec![k, laundered], false),
        (vec![k, "q = host.launder (2, [K 1])"], false),
        // Script and session disagreed here: K's row by tag, or a
        // Fault for a row the session's `P` lacks.
        (vec![k, laundered, "[q] | show"], true),
        (vec![k, laundered, "len q"], true),
        // The checked session admitted this sort at another fuel.
        (vec![k, laundered, "[q, q] | sort | len"], true),
        // Packed to a Prelude claim first, the record ran its own
        // rows at `P` on the ordinary paths.
        (vec![k, "x: Show = K 1", "q = host.launder x"], false),
        (
            vec![k, "x: Show = K 1", "q = host.launder x", "show q"],
            true,
        ),
        (vec![k, "x: Len = K 1", "q = host.launder x", "len q"], true),
        (
            vec![
                k,
                "x: Ord = K 1",
                "q = host.launder x",
                "[q, q] | sort | len",
            ],
            true,
        ),
    ] {
        let ends = super::gate_g::ends_with(&entries, None, || header(&rows));
        for (path, (end, calls, _)) in
            ["script", "checked script", "session", "checked session"]
                .iter()
                .zip(ends)
        {
            let (refused, made) = match *path {
                "checked script" if walk => (
                    matches!(&end, End::Refused(r)
                        if r.starts_with("Incomplete")),
                    0,
                ),
                "checked script" | "checked session" => {
                    (matches!(&end, End::Refused(r) if r == "InvalidReply"), 1)
                }
                _ => (
                    matches!(&end, End::Fault(f)
                        if f.contains("the reply is not a P")),
                    1,
                ),
            };
            assert!(refused, "{path}: {entries:?}: {end:?}");
            assert_eq!(calls, made, "{path}: {entries:?}");
        }
    }
    // What the Host can build still fits: a Prelude record, its own
    // record, a scalar.
    for value in ["Just 1", "host.R 1", "3"] {
        let entries = [format!("q = host.launder ({value})"), "1".into()];
        let entries: Vec<&str> = entries.iter().map(String::as_str).collect();
        let ends = super::gate_g::ends_with(&entries, None, || header(&rows));
        for (path, end) in
            ["script", "checked script", "session", "checked session"]
                .iter()
                .zip(&ends)
        {
            assert_eq!(end.0, End::Value(int(1)), "{path}: {entries:?}");
            assert_eq!(end.1, 1, "{path}: {entries:?}");
        }
        assert_eq!(ends[0].2, ends[1].2, "{entries:?}");
        assert_eq!(ends[2].2, ends[3].2, "{entries:?}");
    }
}
