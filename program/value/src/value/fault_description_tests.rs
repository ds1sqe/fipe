use super::Reason;
use crate::hir::Tables;
use alloc::{format, string::ToString};

#[test]
fn labelled_faults_keep_tabs_and_leave_the_original_detail_available() {
    let tables = Tables::default();
    let text =
        "Sam's \"π\"\\name\tfirst\nnext\r\n\u{b}\u{c}\u{85}\u{2028}é\u{2029}";
    let shown = "Sam's \"π\"\\name\tfirst\\nnext\\r\\n\\u{b}\\u{c}\\u{85}\\u{2028}é\\u{2029}";
    let message = Reason::Message(text.into());
    assert_eq!(
        message.labelled(&tables),
        format!("error[RUN009] run.message: {shown}")
    );
    assert_eq!(message.describe(&tables), text);
    assert_eq!(message.to_string(), text);

    let host = Reason::Host(text.into());
    assert_eq!(
        host.labelled(&tables),
        format!("error[RUN008] run.host: host: {shown}")
    );
    assert_eq!(host.describe(&tables), format!("host: {text}"));
}
