use super::*;
use fipe_check::check;
use fipe_lex::lex;
use fipe_native::codec::{NativeInput, Unit};
use fipe_parse::parse;
use fipe_semantic::decl;
use std::sync::atomic::{AtomicUsize, Ordering};

// Each module needs its own counter when startup tests run in parallel.
macro_rules! counted_generated {
    () => {
        static CALLS: AtomicUsize = AtomicUsize::new(0);

        fn generated(out: &mut Value) -> u32 {
            CALLS.fetch_add(1, Ordering::SeqCst);
            *out = Value::Int(1);
            0
        }
    };
}
pub(super) use counted_generated;

counted_generated!();

fn raw_unit(source: &str, header: &str) -> Unit {
    let mut declarations = decl::Declarations::new();
    declarations.module("private", header).unwrap();
    let main = parse::parse(lex::lex(source)).unwrap();
    let checked =
        check::check(&main, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&checked);
    Unit {
        sources: vec![
            ("main".into(), source.into()),
            ("private".into(), header.into()),
        ],
        files: vec![],
        fingerprint: codec::fingerprint(&program),
    }
}

#[test]
fn resource_reconstruction_refuses_a_matching_fingerprint_before_generated_code(
) {
    CALLS.store(0, Ordering::SeqCst);
    let source = "use private\nprivate.get ()";
    let header = "pub type resource Table\npub get: () -> Table";
    let marked = raw_unit(source, header);
    let decoded = Unit::decode(&marked.encode()).unwrap();
    assert_eq!(decoded, marked);
    assert_eq!(decoded.fingerprint, raw_unit(source, header).fingerprint);
    // A carried program checks; the recorded fingerprint is the raw
    // program's, not the join's, so startup refuses it.
    assert!(decoded.compile_checked().is_ok());
    assert_eq!(started(&decoded.encode(), generated), 2);
    assert_eq!(CALLS.load(Ordering::SeqCst), 0);
    let ordinary = raw_unit("1", "type resource Table");
    assert_eq!(
        ordinary
            .compile_checked()
            .unwrap()
            .with_native_transport(codec::fingerprint),
        Ok(ordinary.fingerprint)
    );
    assert_eq!(started(&ordinary.encode(), generated), 0);
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
}
