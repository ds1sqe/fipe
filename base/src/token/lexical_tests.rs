use super::{lex, Kind, Reason};

#[test]
fn reasons_keep_their_codes_in_catalogue_order() {
    let cases = [
        (Reason::UnterminatedQuote, "lex.unterminated-quote"),
        (Reason::BadEscape, "lex.bad-escape"),
        (Reason::InvalidUtf8, "lex.invalid-utf8"),
        (Reason::Stray('\0'), "lex.stray"),
    ];
    assert_eq!(cases.len(), lex::ALL.len());
    for ((reason, code), &entry) in cases.into_iter().zip(lex::ALL) {
        assert_eq!(reason.entry(), entry);
        assert_eq!(entry.code, code);
        assert_eq!(reason.kind(), Kind::Syntax);
    }
}
