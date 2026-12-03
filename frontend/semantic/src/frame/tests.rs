use super::Frame;
use crate::{
    decl::Declarations, infer::infer, lex::lex, parse::parse, resolve::resolve,
};

#[test]
fn accept_and_withdraw_keep_lines_and_modules_paired() {
    let declarations = Declarations::new();
    let accept = |frame: &mut Frame, text: &str| {
        let module = parse(lex(text)).unwrap();
        let resolved = resolve(&module, &declarations, &[]).unwrap();
        let typed = infer(&module, &resolved, &declarations, &[]).unwrap();
        frame.accept(module, resolved, &typed)
    };
    let check = |frame: &Frame, expected| {
        assert_eq!(frame.lines().len(), frame.accepted.modules().len());
        assert_eq!(frame.lines().len(), expected);
    };
    let mut frame = Frame::default();
    check(&frame, 0);
    let first = accept(&mut frame, "1");
    check(&frame, 1);
    let second = accept(&mut frame, "2");
    check(&frame, 2);
    frame.withdraw(second);
    check(&frame, 1);
    frame.withdraw(first.clone());
    check(&frame, 0);
    frame.withdraw(first);
    check(&frame, 0);
}
