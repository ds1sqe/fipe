use super::*;

#[test]
fn conflicting_edits_are_still_refused() {
    for spans in [
        [Span { start: 0, end: 3 }, Span { start: 2, end: 4 }],
        [Span { start: 0, end: 4 }, Span { start: 1, end: 2 }],
    ] {
        let edits = spans
            .into_iter()
            .map(|span| (span, String::new(), Vec::new()))
            .collect();
        assert_eq!(
            apply("abcd", edits),
            Err((
                &cli::FORMAT_OVERLAP,
                "documentation placement edits overlap"
            ))
        );
    }
}
