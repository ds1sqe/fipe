use super::*;
use crate::codec::Envelope;
use fipe_host::SourceProfile;
use std::sync::atomic::{AtomicUsize, Ordering};

static CALLS: AtomicUsize = AtomicUsize::new(0);

fn generated(out: &mut Value) -> u32 {
    CALLS.fetch_add(1, Ordering::SeqCst);
    *out = Value::Int(1);
    0
}

#[test]
fn every_envelope_tamper_is_refused_before_generated_code() {
    let main = "use std.path\nuse helper\n\
            path.parse helper.text | { Ok p => path.components p, Err _ => [] }";
    let files = vec![("helper".into(), "pub text = \"a/b\"".into())];
    let (envelope, _) =
        Envelope::new_checked(SourceProfile::None, main, files).unwrap();
    let bytes = envelope.encode();
    assert_eq!(Envelope::decode(&bytes).as_ref(), Ok(&envelope));
    // One byte of a doc comment: the program is the same, the seal is not.
    let mut comment = envelope.clone();
    let (_, text, _) = comment
        .prepared
        .iter_mut()
        .find(|(name, _, _)| name == "std.path")
        .unwrap();
    let at = text.find("## ").unwrap() + 3;
    text.replace_range(at..=at, "Q");
    let mut version = bytes.clone();
    version[8] = 2;
    let trailing = [&bytes[..], &[0]].concat();
    let mut redirected = envelope.clone();
    redirected.bindings.push((
        "std.path".into(),
        "helper".into(),
        "helper".into(),
    ));
    let mut fingerprint = envelope.clone();
    fingerprint.fingerprint ^= 1;
    let mut file = envelope;
    file.files[0].1 = "pub text = \"a/c\"".into();
    CALLS.store(0, Ordering::SeqCst);
    for tampered in [
        comment.encode(),
        version,
        trailing,
        redirected.encode(),
        fingerprint.encode(),
        file.encode(),
    ] {
        assert_eq!(started(&tampered, generated), 2);
    }
    assert_eq!(CALLS.load(Ordering::SeqCst), 0);
    assert_eq!(started(&bytes, generated), 0);
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
}
