use crate::capture::copier::Patterns;
use crate::codec::{Codec, Writer};
use crate::compile::admission::HiddenRole;
use crate::decl::Origin;
use crate::token::{Magnitude, Span};
use crate::typed::contract::{ContractUse, Member, SourceContract, UseSite};
use crate::{ast, hir, meter::Charges, mir, resolve, typed, types};
use alloc::{rc::Rc, vec, vec::Vec};

fn bytes<T: Codec>(value: &T) -> Vec<u8> {
    let mut out = Writer::new();
    value.put(&mut out);
    out.finish().unwrap()
}

#[test]
fn frontend_rows() {
    assert_eq!(bytes(&Span { start: 3, end: 17 }), [0x03, 0x11]);
    assert_eq!(bytes(&Magnitude::from(0x1234)), [0x01, 0xb4, 0x24]);
    assert_eq!(bytes(&ast::BinaryOp::LessEqual), [0x09]);
    assert_eq!(bytes(&ast::BinaryOp::GreaterEqual), [0x0b]);
    assert_eq!(
        bytes(&types::Type::Rigid("T".into())),
        [0x03, 0x00, 0x01, 0x54]
    );
    assert_eq!(
        bytes(&types::Type::function(
            types::Type::Unit,
            types::Type::Tuple(vec![])
        )),
        [0x0c, 0x00, 0x06, 0x00]
    );
    assert_eq!(
        bytes(&UseSite::Access(Span { start: 2, end: 8 }, 3)),
        [0x01, 0x02, 0x08, 0x03]
    );
    assert_eq!(
        bytes(&UseSite::Default(Span { start: 2, end: 8 }, 3)),
        [0x05, 0x02, 0x08, 0x03]
    );
    assert_eq!(
        bytes(&resolve::Target::Variable("v".into())),
        [0x05, 0x00, 0x01, 0x76]
    );
    assert_eq!(bytes(&resolve::Target::Word), [0x09]);
    assert_eq!(
        bytes(&Origin::Host("io".into())),
        [0x03, 0x00, 0x02, 0x69, 0x6f]
    );
    assert_eq!(bytes(&Origin::Line(19)), [0x05, 0x13]);
    assert_eq!(bytes(&typed::lowering::ConversionMode::TryCheck), [0x04]);
}

#[test]
fn lowering_rows() {
    use crate::typed::lowering::{Derived, Mode, Projection, Rebuild};

    assert_eq!(bytes(&Derived::Cmp), [0x01]);
    assert_eq!(bytes(&Derived::Default), [0x03]);
    assert_eq!(bytes(&Mode::Family), [0x01]);
    assert_eq!(bytes(&Mode::Payload), [0x02]);
    assert_eq!(bytes(&Rebuild::Wrap), [0x01]);
    assert_eq!(bytes(&Rebuild::Discard), [0x02]);

    // Projection has a frozen transfer product. Its last wire tag is Element.
    let path = vec![Projection::Payload(7), Projection::Element];
    let (entry, _) =
        super::encode(&path, &super::Side::default(), None).unwrap();
    assert_eq!(
        entry,
        [
            // Header, base and shared node count
            3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            // Path length, Payload(7), Element
            2, 3, 7, 4,
        ]
    );
}

#[test]
fn program_rows() {
    let ty = hir::Type::Meaning {
        index: 5,
        arguments: vec![hir::Type::Parameter(7)],
    };
    assert_eq!(bytes(&ty), [0x04, 0x05, 0x01, 0x01, 0x07]);
    assert_eq!(
        bytes(&hir::Type::Sum(vec![hir::Type::Parameter(7)])),
        [0x0b, 0x01, 0x01, 0x07]
    );
    let predicate = hir::Predicate::Test {
        index: 11,
        meanings: vec![hir::Type::Session(13)],
    };
    assert_eq!(bytes(&predicate), [0x05, 0x0b, 0x01, 0x02, 0x0d]);
    let pattern = hir::Pattern {
        span: Span { start: 2, end: 19 },
        kind: hir::PatternKind::Constructor {
            meaning: 3,
            constructor: 5,
            parts: vec![hir::Pattern {
                span: Span { start: 7, end: 11 },
                kind: hir::PatternKind::Slot(13),
            }],
        },
    };
    assert_eq!(
        bytes(&pattern),
        [0x02, 0x13, 0x03, 0x03, 0x05, 0x01, 0x07, 0x0b, 0x01, 0x0d]
    );
    let patterns = Patterns(vec![hir::Pattern {
        span: Span { start: 3, end: 7 },
        kind: hir::PatternKind::Tuple(vec![]),
    }]);
    assert_eq!(bytes(&patterns), [0x01, 0x03, 0x07, 0x09, 0x00]);
    assert_eq!(bytes(&mir::Operand::Hidden(23)), [0x04, 0x17]);
    assert_eq!(bytes(&hir::host::BodyUse::Row(29)), [0x01, 0x1d]);
    let role = HiddenRole {
        length: false,
        receiver: true,
        callable: false,
    };
    assert_eq!(bytes(&role), [0x00, 0x01, 0x00]);
    let charges = Charges {
        nodes: 2,
        edges: 3,
        members: 5,
        work: 257,
    };
    assert_eq!(bytes(&charges), [0x02, 0x03, 0x05, 0x81, 0x02]);
}

#[test]
fn frozen_tables_with_host_fields() {
    let span = Span { start: 0, end: 1 };
    let usage = ContractUse {
        source: Rc::new(SourceContract {
            member: Member {
                origin: Origin::Commands,
                owner: None,
                name: "f".into(),
                declaration: span,
                claim: None,
                provider: true,
            },
            scheme: types::Scheme::mono(types::Type::Unit),
            places: vec![],
            self_spot: None,
            body: None,
            named: vec![],
        })
        .into(),
        callable: types::Type::Unit,
        meanings: vec![],
        receiver: None,
    };
    let module = crate::parse::parse(crate::lex::lex("1")).unwrap();
    let resolved =
        resolve::resolve(&module, &crate::decl::Declarations::new(), &[])
            .unwrap();
    let tables = hir::Tables {
        host_targets: vec![hir::IndexedTarget {
            origin: Origin::Commands,
            site: span,
            target: hir::Implementation::Declared(3),
        }],
        host_uses: vec![hir::IndexedUse {
            node: 5,
            origin: Origin::This,
            site: UseSite::Callee(span),
            usage: usage.clone(),
            callable: hir::Type::Parameter(7),
            meanings: vec![],
        }],
        host_rows: vec![hir::IndexedRow {
            dispatch: 11,
            row: 13,
            usage,
            callable: hir::Type::Session(17),
            meanings: vec![],
        }],
        host_checked: vec![typed::DeclaredExpression {
            origin: Origin::Line(19),
            value: ast::ExprId(0),
            resolved: Rc::new(resolved),
            typed: Rc::new(typed::Typed::default()).into(),
        }],
        ..hir::Tables::default()
    };
    let (entry, _) =
        super::encode(&tables, &super::Side::default(), None).unwrap();
    assert_eq!(
        entry,
        [
            // Entry header and shared node count
            3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 3, 2, 0, 0, 1, 102,
            0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0,
            0, // end of shared typed tree, resolution and source contract
            0, // instantiations
            1, 2, 0, 1, 3, 3, // host_targets
            1, 5, 0, 0, 0, 1, 2, 1, 0, 0, 0, 1, 1, 7, 0, // host_uses
            1, 11, 13, 2, 1, 0, 0, 0, 1, 2, 17, 0, // host_rows
            1, 5, 19, 0, 1, 0, // host_checked
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, // remaining table fields
        ]
    );
}
