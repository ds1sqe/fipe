use super::*;
use crate::admission::transfer;
use crate::{admission::TransferLimits, infer, typed};

#[test]
fn deep_diagnostic_causes_are_omitted_from_the_packet() {
    let mut reason = infer::Reason::TypeDepth;
    for _ in 0..10_000 {
        reason = infer::Reason::Default {
            name: String::new(),
            cause: Some(Box::new(reason)),
        };
    }
    let mut typed = typed::Typed::default();
    typed.documentation.push(typed::DocumentationLink {
        span: crate::token::Span::default(),
        members: Vec::new(),
        issues: alloc::vec![typed::DocumentationIssue::Inference(
            infer::Error {
                span: crate::token::Span::default(),
                reason,
            }
        )],
    });
    let mut meter = transfer::new(TransferLimits::default()).unwrap();
    let mut out = Export::new(&mut meter);
    let mut frozen = typed.freeze(&mut out).unwrap();
    let mut input = Import {
        meter: &mut meter,
        locals: Vec::new(),
        depth: 0,
        moving: false,
    };
    assert!(typed::Typed::thaw(&mut frozen, &mut input)
        .unwrap()
        .documentation
        .is_empty());
    let issue = typed.documentation.pop().unwrap().issues.pop().unwrap();
    let typed::DocumentationIssue::Inference(error) = issue else {
        unreachable!()
    };
    let mut reason = error.reason;
    while let infer::Reason::Default {
        cause: Some(next), ..
    } = reason
    {
        reason = *next;
    }
}
