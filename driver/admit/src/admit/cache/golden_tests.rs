use crate::codec::{Codec, Writer};
use crate::decl::Origin;
use crate::mir::shape::HiddenRole;
use crate::token::{Magnitude, Span};
use crate::typed::contract::{ContractUse, Member, SourceContract, UseSite};
use crate::value::copy::Patterns;
use crate::{ast, hir, meter::Charges, mir, resolve, typed, types};
use alloc::{boxed::Box, string::String};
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
    assert_eq!(bytes(&hir::ConversionMode::TryCheck), [0x04]);
}

#[test]
fn lowering_rows() {
    use crate::hir::{Derived, Mode, Projection, Rebuild};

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
            5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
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
        host: crate::capture::Host(crate::typed::contract::host::HostTables {
            targets: vec![crate::typed::contract::host::IndexedTarget {
                origin: Origin::Commands,
                site: span,
                target: hir::Implementation::Declared(3),
            }],
            uses: vec![crate::typed::contract::host::IndexedUse {
                node: 5,
                origin: Origin::This,
                site: UseSite::Callee(span),
                usage: usage.clone(),
                callable: hir::Type::Parameter(7),
                meanings: vec![],
            }],
            rows: vec![crate::typed::contract::host::IndexedRow {
                dispatch: 11,
                row: 13,
                usage,
                callable: hir::Type::Session(17),
                meanings: vec![],
            }],
            checked: vec![typed::DeclaredExpression {
                origin: Origin::Line(19),
                value: ast::ExprId(0),
                resolved: Rc::new(resolved),
                typed: Rc::new(typed::Typed::default()).into(),
            }],
        })
        .into_slot(),
        ..hir::Tables::default()
    };
    let (entry, _) =
        super::encode(&tables, &super::Side::default(), None).unwrap();
    assert_eq!(
        entry,
        [
            // Entry header and shared node count
            5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 3, 2, 0, 0, 1, 102,
            0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0,
            0, // end of shared typed tree, resolution and source contract
            0, // instantiations
            1, 2, 0, 1, 3, 3, // host_targets
            1, 5, 0, 0, 0, 1, 2, 1, 0, 0, 0, 1, 1, 7, 0, // host_uses
            1, 11, 13, 2, 1, 0, 0, 0, 1, 2, 17, 0, // host_rows
            1, 5, 19, 0, 1, 0, // host_checked
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, // remaining table fields
        ]
    );
}

#[test]
fn binary_operator_tags() {
    use ast::BinaryOp;
    assert_eq!(bytes(&BinaryOp::Add), [0x00]);
    assert_eq!(bytes(&BinaryOp::Subtract), [0x01]);
    assert_eq!(bytes(&BinaryOp::Multiply), [0x02]);
    assert_eq!(bytes(&BinaryOp::Divide), [0x03]);
    assert_eq!(bytes(&BinaryOp::Remainder), [0x04]);
    assert_eq!(bytes(&BinaryOp::Concat), [0x05]);
    assert_eq!(bytes(&BinaryOp::Equal), [0x06]);
    assert_eq!(bytes(&BinaryOp::NotEqual), [0x07]);
    assert_eq!(bytes(&BinaryOp::Less), [0x08]);
    assert_eq!(bytes(&BinaryOp::Greater), [0x0a]);
}

#[test]
fn lowering_tags() {
    use hir::{ConversionMode, Derived, Mode, Rebuild};
    assert_eq!(bytes(&Derived::Eq), [0x00]);
    assert_eq!(bytes(&Derived::Show), [0x02]);
    assert_eq!(bytes(&Mode::Bool), [0x00]);
    assert_eq!(bytes(&Rebuild::Direct), [0x00]);
    assert_eq!(bytes(&ConversionMode::Direct), [0x00]);
    assert_eq!(bytes(&ConversionMode::Wrap), [0x01]);
    assert_eq!(bytes(&ConversionMode::Unwrap), [0x02]);
    assert_eq!(bytes(&ConversionMode::Check), [0x03]);
}

#[test]
fn source_type_tags() {
    use types::{Type, TypeName, Var};
    let unit = || Box::new(Type::Unit);
    assert_eq!(bytes(&Type::Number(Magnitude::default())), [0x01, 0x00]);
    assert_eq!(bytes(&Type::Var(Var(0))), [0x02, 0x00]);
    assert_eq!(
        bytes(&Type::Named {
            name: TypeName {
                origin: Origin::This,
                name: String::new()
            },
            arguments: vec![]
        }),
        [0x04, 0x00, 0x00, 0x00, 0x00]
    );
    assert_eq!(bytes(&Type::Sum(vec![])), [0x05, 0x00]);
    assert_eq!(bytes(&Type::Either(vec![])), [0x07, 0x00]);
    assert_eq!(bytes(&Type::Both(vec![])), [0x08, 0x00]);
    assert_eq!(bytes(&Type::Not(unit())), [0x09, 0x00]);
    assert_eq!(
        bytes(&Type::Limited {
            name: unit(),
            meaning: unit()
        }),
        [0x0a, 0x00, 0x00]
    );
    assert_eq!(
        bytes(&Type::Array {
            element: unit(),
            length: unit()
        }),
        [0x0b, 0x00, 0x00]
    );
}

#[test]
fn resolution_tags() {
    use resolve::Target;
    let span = Span::default();
    assert_eq!(bytes(&UseSite::Pattern(span)), [0x02, 0x00, 0x00]);
    assert_eq!(bytes(&UseSite::Cast(span)), [0x03, 0x00, 0x00]);
    assert_eq!(bytes(&UseSite::Member(span, 0)), [0x04, 0x00, 0x00, 0x00]);
    assert_eq!(bytes(&Origin::Prelude), [0x01]);
    assert_eq!(bytes(&Origin::File(String::new())), [0x04, 0x00, 0x00]);
    assert_eq!(bytes(&Target::Local { site: span }), [0x00, 0x00, 0x00]);
    assert_eq!(
        bytes(&Target::Value {
            origin: Origin::This,
            name: String::new()
        }),
        [0x01, 0x00, 0x00, 0x00]
    );
    assert_eq!(
        bytes(&Target::Constructor {
            origin: Origin::This,
            ty: String::new(),
            name: String::new()
        }),
        [0x02, 0x00, 0x00, 0x00, 0x01]
    );
    assert_eq!(
        bytes(&Target::Type {
            origin: Origin::This,
            name: String::new()
        }),
        [0x03, 0x00, 0x00, 0x00]
    );
    assert_eq!(bytes(&Target::Module(Origin::This)), [0x04, 0x00]);
    assert_eq!(bytes(&Target::SelfType), [0x06]);
    assert_eq!(
        bytes(&Target::Members {
            head: Box::new(Target::Word),
            members: vec![]
        }),
        [0x07, 0x09, 0x00]
    );
    assert_eq!(
        bytes(&Target::TypeMember {
            ty: Box::new(Target::Word),
            member: String::new()
        }),
        [0x08, 0x09, 0x00, 0x00]
    );
}

#[test]
fn hir_type_tags() {
    use hir::Type;
    let unit = || Box::new(Type::Unit);
    assert_eq!(bytes(&Type::Unit), [0x00]);
    assert_eq!(bytes(&Type::Number(Magnitude::default())), [0x03, 0x00]);
    assert_eq!(bytes(&Type::Tuple(vec![])), [0x05, 0x00]);
    assert_eq!(
        bytes(&Type::Array {
            element: unit(),
            length: unit()
        }),
        [0x06, 0x00, 0x00]
    );
    assert_eq!(
        bytes(&Type::Function {
            parameter: unit(),
            result: unit()
        }),
        [0x07, 0x00, 0x00]
    );
    assert_eq!(bytes(&Type::Packed(vec![])), [0x08, 0x00]);
    assert_eq!(bytes(&Type::All(vec![])), [0x09, 0x00]);
    assert_eq!(bytes(&Type::Not(unit())), [0x0a, 0x00]);
}

#[test]
fn predicate_tags() {
    use hir::Predicate;
    let nonzero = || {
        Box::new(Predicate::Nonzero {
            when_integer: false,
        })
    };
    assert_eq!(
        bytes(&Predicate::Nonzero {
            when_integer: false
        }),
        [0x00, 0x00]
    );
    assert_eq!(
        bytes(&Predicate::Function {
            parameter: nonzero(),
            result: nonzero()
        }),
        [0x01, 0x00, 0x00, 0x00, 0x00]
    );
    assert_eq!(bytes(&Predicate::All(vec![])), [0x02, 0x00]);
    assert_eq!(bytes(&Predicate::Any(vec![])), [0x03, 0x00]);
    assert_eq!(bytes(&Predicate::Not(nonzero())), [0x04, 0x00, 0x00]);
}

#[test]
fn pattern_tags() {
    use hir::PatternKind;
    let any = || {
        Box::new(hir::Pattern {
            span: Span::default(),
            kind: PatternKind::Any,
        })
    };
    assert_eq!(bytes(&PatternKind::Any), [0x00]);
    assert_eq!(
        bytes(&PatternKind::Literal {
            value: 0,
            equality: 0,
            self_spot: 0
        }),
        [0x02, 0x00, 0x00, 0x00]
    );
    assert_eq!(
        bytes(&PatternKind::Record {
            meaning: 0,
            constructor: 0,
            fields: vec![]
        }),
        [0x04, 0x00, 0x00, 0x00]
    );
    assert_eq!(
        bytes(&PatternKind::Side {
            good: false,
            payload: None
        }),
        [0x05, 0x00, 0x00]
    );
    assert_eq!(
        bytes(&PatternKind::Gate {
            predicate: hir::Predicate::Nonzero {
                when_integer: false
            },
            payload: any()
        }),
        [0x06, 0x00, 0x00, 0x00, 0x00, 0x00]
    );
    assert_eq!(
        bytes(&PatternKind::Tag {
            meaning: 0,
            payload: any()
        }),
        [0x07, 0x00, 0x00, 0x00, 0x00]
    );
    assert_eq!(bytes(&PatternKind::List(vec![])), [0x08, 0x00]);
}

#[test]
fn operand_and_body_use_tags() {
    use mir::Operand;
    assert_eq!(bytes(&Operand::Local(0)), [0x00, 0x00]);
    assert_eq!(bytes(&Operand::Const(0)), [0x01, 0x00]);
    assert_eq!(bytes(&Operand::Capture(0)), [0x02, 0x00]);
    assert_eq!(bytes(&Operand::Global(0)), [0x03, 0x00]);
    assert_eq!(bytes(&hir::host::BodyUse::Node(0)), [0x00, 0x00]);
}

#[test]
fn option_tag() {
    assert_eq!(bytes(&Some(())), [0x01]);
}

#[test]
fn projection_tags() {
    use hir::Projection;
    let path = vec![
        Projection::CaseField {
            constructor: 0,
            field: 0,
        },
        Projection::Field(0),
        Projection::Part(0),
    ];
    let (entry, _) =
        super::encode(&path, &super::Side::default(), None).unwrap();
    assert_eq!(
        entry,
        [
            // Header, base and shared node count
            5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            // Path length, CaseField(0, 0), Field(0), Part(0)
            3, 0, 0, 0, 1, 0, 2, 0,
        ]
    );
}

#[test]
fn implementation_tags() {
    use hir::Implementation;
    let targets = vec![
        Implementation::Definition {
            index: 0,
            meanings: vec![],
        },
        Implementation::Derived {
            kind: hir::Derived::Eq,
            ty: hir::Type::Unit,
        },
        Implementation::Field(0),
    ];
    let (entry, _) =
        super::encode(&targets, &super::Side::default(), None).unwrap();
    assert_eq!(
        entry,
        [
            // Header, base and shared node count
            5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            // Target count, Definition(0, []), Derived(Eq, Unit), Field(0)
            3, 0, 0, 0, 1, 0, 1, 0, 2, 0,
        ]
    );
}

fn shared_node_tag(entry: &[u8]) -> u8 {
    use crate::codec::Reader;
    let mut input = Reader::new(entry);
    assert_eq!(input.uint().unwrap(), crate::codec::FORMAT);
    super::Side::get(&mut input).unwrap();
    input.size().unwrap();
    assert_eq!(input.size().unwrap(), 1);
    input.byte().unwrap()
}

// Put the dependencies in the base so the only new node is the Rc itself.
macro_rules! node_tag {
    ($node:expr) => {{
        let node = &$node;
        let side = super::Side::default();
        let (_, base) = super::encode(&**node, &side, None).unwrap();
        let (entry, _) = super::encode(node, &side, Some(&base)).unwrap();
        shared_node_tag(&entry)
    }};
}

#[test]
fn shared_program_tags() {
    use crate::admit::{Executable, Limits, ProducerLimits};
    use crate::hir::owned::Forest;
    use crate::mir::shape::BodyShape;

    let declarations = crate::decl::Declarations {
        prelude: crate::decl::Namespace::parse("prelude", "").unwrap(),
        commands: None,
        modules: vec![],
    };
    assert_eq!(
        node_tag!(Rc::new(declarations.prelude.module.clone())),
        0x00
    );
    let bindings = Rc::new(hir::InstantiationBindings::default());
    assert_eq!(node_tag!(bindings), 0x04);
    let shape = Rc::new(BodyShape {
        source_node: 0,
        owner: None,
        parameters: vec![],
        creator: 0,
        captures: Forest(vec![]),
        callable: Forest(vec![]),
        roles: vec![],
        calls: vec![],
        creations: vec![],
    });
    assert_eq!(node_tag!(shape), 0x06);
    assert_eq!(node_tag!(crate::capture::Requirements::empty()), 0x07);

    let executable = Executable::check_script(
        "()",
        "",
        vec![],
        &declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap();
    let code = &executable.0;
    let catalog = &code.catalog;
    let checked_declarations = &catalog.checked_declarations;
    assert_eq!(node_tag!(checked_declarations.members), 0x09);
    assert_eq!(node_tag!(checked_declarations.projections), 0x0a);
    assert_eq!(node_tag!(checked_declarations.checked), 0x0b);
    assert_eq!(node_tag!(catalog.checked_declarations), 0x08);
    assert_eq!(node_tag!(catalog.tables), 0x0c);
    assert_eq!(node_tag!(code.catalog), 0x0d);
    assert_eq!(node_tag!(code.owner), 0x0e);
    assert_eq!(node_tag!(executable.0), 0x0f);
    assert_eq!(node_tag!(Rc::new(code.program.clone())), 0x10);
}

#[test]
fn shared_value_tags() {
    use crate::value::{
        BigInt, Closure, Meaning, PackAssociation, Packed, Record, Value,
    };

    let meaning = Rc::new(Meaning::new(hir::Type::Unit));
    assert_eq!(node_tag!(meaning), 0x05);
    let big = Rc::new(BigInt {
        negative: false,
        magnitude: Magnitude::from(1_u64 << 63),
    });
    assert_eq!(node_tag!(big), 0x11);
    assert_eq!(node_tag!(Rc::new(String::new())), 0x12);
    assert_eq!(node_tag!(Rc::new(Vec::<Value>::new())), 0x13);
    let record = Rc::new(Record {
        meaning: 0,
        constructor: 0,
        fields: vec![],
    });
    assert_eq!(node_tag!(record), 0x14);
    let closure = Rc::new(Closure {
        body: 0,
        captures: vec![],
        meanings: vec![],
        filled: vec![],
        guards: vec![],
    });
    assert_eq!(node_tag!(closure), 0x15);
    let packed =
        Packed::from_data(hir::Type::Unit, hir::Type::Unit, &Value::Unit)
            .unwrap();
    assert_eq!(node_tag!(Rc::new(packed)), 0x16);
    let association = Rc::new(PackAssociation { bindings: vec![] });
    assert_eq!(node_tag!(association), 0x17);
    assert_eq!(node_tag!(Rc::new(())), 0x18);
    let witnesses: Rc<[(usize, Rc<Meaning>)]> = Rc::from([]);
    let (entry, _) =
        super::encode(&witnesses, &super::Side::default(), None).unwrap();
    assert_eq!(shared_node_tag(&entry), 0x19);
}
