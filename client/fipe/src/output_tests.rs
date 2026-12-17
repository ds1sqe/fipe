use super::*;

#[test]
fn standard_output_error_keeps_the_writers_detail_on_one_line() {
    let error = io::Error::other("café\tfirst\nsecond\u{2028}last");
    assert_eq!(
        write_error(&error),
        "fipe: error[CLI026] cli.stdout: cannot write standard output: \
         café\\tfirst\\nsecond\\u{2028}last"
    );
    assert_eq!(error.to_string(), "café\tfirst\nsecond\u{2028}last");
}
