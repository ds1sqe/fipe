extern crate std;
use super::*;
use alloc::{boxed::Box, rc::Rc};

fn deep_frame() -> BodyFrame {
    let mut value = Value::Unit;
    let mut ty = hir::Type::Unit;
    for _ in 0..20_000 {
        value = Value::Tuple(Rc::new(alloc::vec![value]));
        ty = hir::Type::Not(Box::new(ty));
    }
    BodyFrame {
        body: 0,
        block: 0,
        statement: 0,
        locals: alloc::vec![value.clone()],
        captures: alloc::vec![value],
        meanings: alloc::vec![ty],
        back: Return::Continue,
        announced: None,
    }
}

#[test]
fn frames_release_deep_body_frames_with_constant_stack() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            deep_frame().release();
            let mut frames = Frames::new();
            frames.push(Frame::Body(deep_frame()));
            frames.clear();
            assert!(frames.is_empty());
            frames.push(Frame::Body(deep_frame()));
            frames.push(Frame::Body(deep_frame()));
            drop(frames);
        })
        .unwrap()
        .join()
        .unwrap();
}
