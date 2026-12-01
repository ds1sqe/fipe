use super::*;

#[test]
fn declaration_clones_are_independent_across_threads() {
    let expected = declarations();
    let mut edited = declarations();
    edited.prelude.module.entries.clear();
    edited.prelude.values.clear();
    edited.commands.as_mut().unwrap().values.clear();
    edited.modules.clear();
    assert_ne!(edited, expected);
    assert_eq!(expected, declarations());
    assert_eq!(expected, std::thread::spawn(declarations).join().unwrap());
    assert!(core::ptr::eq(
        DECLARATIONS[0].get().unwrap(),
        std::thread::spawn(|| DECLARATIONS[0].get().unwrap())
            .join()
            .unwrap(),
    ));
}
