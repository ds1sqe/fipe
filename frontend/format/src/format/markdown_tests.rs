use super::{requirement, words, wrap};

#[test]
fn unsafe_breaks_form_shared_width_units() {
    let prose = "alpha *beta #gamma ___ - 123 end\\ next";
    assert_eq!(words(prose), ["alpha *beta #gamma ___ - 123", "end\\ next"]);
    assert_eq!(requirement(prose), 28);
    assert_eq!(
        wrap(prose, 28, 0),
        "alpha *beta #gamma ___ - 123\nend\\ next"
    );
    assert_eq!(wrap("alpha *beta gamma", 12, 0), "alpha *beta\ngamma");
    assert_eq!(
        wrap("alpha beta\\ gamma delta", 12, 0),
        "alpha\nbeta\\ gamma\ndelta"
    );
}
