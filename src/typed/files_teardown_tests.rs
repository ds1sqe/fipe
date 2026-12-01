extern crate std;
use super::*;
use crate::decl::Declarations;

#[test]
fn deeply_nested_cached_file_drops_with_constant_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let (typed, innermost) =
                crate::typed::tests::deep_typed_chain(20_000);
            let module = crate::parse::parse(crate::lex::lex("1")).unwrap();
            let resolved = Rc::new(
                resolve::resolve(&module, &Declarations::new(), &[]).unwrap(),
            );
            let cache = FileCache::default();
            cache.files.borrow_mut().insert(
                String::from("deep"),
                CheckedFile {
                    resolved,
                    typed,
                    resolve_errors: Vec::new(),
                    type_errors: Vec::new(),
                },
            );
            drop(cache);
            assert!(innermost.upgrade().is_none());
        })
        .unwrap()
        .join()
        .unwrap();
}
/// A moved-out clone that becomes the last owner drops without the cache.
#[test]
fn bare_checked_file_drops_a_long_declared_chain_with_constant_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let (typed, innermost) =
                crate::typed::tests::deep_typed_chain(20_000);
            let module = crate::parse::parse(crate::lex::lex("1")).unwrap();
            let file = CheckedFile {
                resolved: Rc::new(
                    resolve::resolve(&module, &Declarations::new(), &[])
                        .unwrap(),
                ),
                typed,
                resolve_errors: Vec::new(),
                type_errors: Vec::new(),
            };
            drop(file);
            assert!(innermost.upgrade().is_none());
        })
        .unwrap()
        .join()
        .unwrap();
}
