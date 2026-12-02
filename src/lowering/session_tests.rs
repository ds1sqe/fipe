extern crate std;
use super::*;

#[test]
fn deeply_nested_captured_sources_drop_with_constant_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let (typed, innermost) =
                crate::typed::tests::deep_typed_chain(20_000);
            let mut store = Store::default();
            store.captured_sources.push(typed);
            drop(store);
            assert!(innermost.upgrade().is_none());
        })
        .unwrap()
        .join()
        .unwrap();
}
