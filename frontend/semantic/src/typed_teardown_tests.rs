extern crate std;
use super::*;
use crate::typed::known::Known;
use alloc::{boxed::Box, rc::Rc, vec};
fn deep() -> Type {
    let mut ty = Type::Unit;
    for _ in 0..20_000 {
        ty = Type::Not(Box::new(ty));
    }
    ty
}
#[test]
fn public_fields_move_out_of_typed() {
    // Compiles only while `Typed` has no `Drop` (E0509 otherwise).
    let Typed { checks, main, .. } = Typed::default();
    assert!(checks.is_empty() && main.is_none());
}
#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn deep_metadata_drop_uses_original_owners_without_recursive_destruction() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let module =
                Rc::new(crate::parse::parse(crate::lex::lex("1")).unwrap());
            let resolved = Rc::new(
                crate::resolve::resolve(
                    &module,
                    &crate::decl::Declarations::new(),
                    &[],
                )
                .unwrap(),
            );
            let expression = |typed: Rc<Typed>| DeclaredExpression {
                origin: crate::hir::origin::Origin::This,
                value: ExprId(0),
                resolved: Rc::clone(&resolved),
                typed: typed.into(),
            };
            let mut child = Rc::new(Typed::default());
            let weak_child = Rc::downgrade(&child);
            for _ in 0..20_000 {
                let mut typed = Typed::default();
                typed.declared.push(expression(child));
                child = Rc::new(typed);
            }
            let mut default =
                DefaultValue::Expression(Box::new(expression(child)));
            let mut known = Known::default();
            known.function = Some(Box::new(crate::typed::known::Function {
                parameters: vec![Some(deep())],
                result: Known::default(),
                feeds: None,
                takes: Vec::new(),
            }));
            for _ in 0..20_000 {
                default = DefaultValue::Array {
                    ty: Type::Unit,
                    element: Box::new(default),
                };
                known = Known {
                    element: Some(Box::new(known)),
                    ..Known::default()
                };
            }
            let mut typed = Typed::default();
            typed.derived_defaults.insert((0, 0), default);
            typed.known.push(known);
            typed.main = Some(deep());
            typed.weak = Subst::from_bindings(vec![Some(deep())]);
            let mut scheme = Scheme::mono(deep());
            scheme.literals.push((
                deep(),
                crate::types::Lit::Text,
                crate::token::Span::default(),
            ));
            scheme.obligations.push(Obligation::Claim {
                head: deep(),
                class: deep(),
                dot: crate::token::Span::default(),
            });
            let source = Rc::new(crate::typed::contract::SourceContract {
                member: crate::typed::contract::Member {
                    origin: crate::hir::origin::Origin::This,
                    owner: Some(deep()),
                    name: "cleanup-only".into(),
                    declaration: crate::token::Span::default(),
                    claim: Some(deep()),
                    provider: false,
                },
                scheme,
                places: Vec::new(),
                self_spot: None,
                body: None,
                named: vec![crate::typed::contract::Named {
                    module: Rc::clone(&module),
                    shape: Shape {
                        resource: false,
                        parameter_kinds: Vec::new(),
                        ty: deep(),
                        bases: vec![deep()],
                        constructors: vec![ConstructorShape {
                            name: "cleanup-only".into(),
                            fields: vec![FieldShape {
                                name: "value".into(),
                                ty: deep(),
                                default: Some(DefaultValue::Type(deep())),
                                public: false,
                            }],
                        }],
                    },
                    parameters: vec![(false, vec![deep()], Some(deep()))],
                    members: Vec::new(),
                    predicates: Vec::new(),
                }],
            });
            let weak_source = Rc::downgrade(&source);
            typed.host_uses.insert(
                crate::typed::contract::UseSite::Callee(
                    crate::token::Span::default(),
                ),
                crate::typed::contract::ContractUse {
                    source: source.into(),
                    callable: deep(),
                    meanings: vec![deep()],
                    receiver: Some(deep()),
                },
            );
            let typed = Rc::new(typed);
            let weak_typed = Rc::downgrade(&typed);
            drain_expressions(&mut vec![expression(typed)]);
            assert!(
                weak_typed.upgrade().is_none()
                    && weak_child.upgrade().is_none()
                    && weak_source.upgrade().is_none()
            );
        })
        .unwrap()
        .join()
        .unwrap();
}
/// Each default or host-constant instance mints a new `Typed`, so the
/// declared chain grows with the source, not with expression depth.
#[test]
fn bare_typed_drops_a_long_declared_chain_with_constant_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let module =
                Rc::new(crate::parse::parse(crate::lex::lex("1")).unwrap());
            let resolved = Rc::new(
                crate::resolve::resolve(
                    &module,
                    &crate::decl::Declarations::new(),
                    &[],
                )
                .unwrap(),
            );
            let mut child = Rc::new(Typed::default());
            let innermost = Rc::downgrade(&child);
            for i in 0..20_000 {
                let origin = || crate::hir::origin::Origin::This;
                let mut typed = Typed::default();
                // Every holder of a checked supplied expression is a link.
                if i % 5 == 4 {
                    typed.constructors.push(DeclaredConstructor {
                        dependencies: Vec::new(),
                        home: origin(),
                        roots: Vec::new(),
                        resolved: Rc::clone(&resolved),
                        typed: child.into(),
                    });
                    child = Rc::new(typed);
                    continue;
                }
                let expression = DeclaredExpression {
                    origin: origin(),
                    value: ExprId(0),
                    resolved: Rc::clone(&resolved),
                    typed: child.into(),
                };
                match i % 5 {
                    0 => typed.declared.push(expression),
                    1 => {
                        typed.default_instances.insert((i, 0, 0), expression);
                    }
                    2 => typed.tests.push(Test {
                        origin: origin(),
                        owner: Type::Unit,
                        self_site: crate::token::Span::default(),
                        value: ExprId(0),
                        expression: Some(expression),
                    }),
                    _ => {
                        typed.derived_defaults.insert(
                            (i, 0),
                            DefaultValue::Expression(Box::new(expression)),
                        );
                    }
                }
                child = Rc::new(typed);
            }
            let Ok(typed) = Rc::try_unwrap(child) else {
                unreachable!("the chain head has one owner")
            };
            drop(typed);
            assert!(innermost.upgrade().is_none());
        })
        .unwrap()
        .join()
        .unwrap();
}
fn contract(
    default: Option<DefaultValue>,
) -> crate::typed::contract::SourceContract {
    let module = Rc::new(crate::parse::parse(crate::lex::lex("1")).unwrap());
    crate::typed::contract::SourceContract {
        member: crate::typed::contract::Member {
            origin: crate::hir::origin::Origin::This,
            owner: None,
            name: "link".into(),
            declaration: crate::token::Span::default(),
            claim: None,
            provider: false,
        },
        scheme: Scheme::mono(Type::Unit),
        places: Vec::new(),
        self_spot: None,
        body: None,
        named: vec![crate::typed::contract::Named {
            module,
            shape: Shape {
                resource: false,
                parameter_kinds: Vec::new(),
                ty: Type::Unit,
                bases: Vec::new(),
                constructors: vec![ConstructorShape {
                    name: "link".into(),
                    fields: vec![FieldShape {
                        name: "value".into(),
                        ty: Type::Unit,
                        default,
                        public: false,
                    }],
                }],
            },
            parameters: Vec::new(),
            members: Vec::new(),
            predicates: Vec::new(),
        }],
    }
}
#[test]
fn public_fields_move_out_of_source_contract() {
    // Compiles only while `SourceContract` has no `Drop` (E0509 otherwise).
    let crate::typed::contract::SourceContract { member, named, .. } =
        contract(None);
    assert!(member.owner.is_none() && named.len() == 1);
}
/// A contract's prepared field default holds a use of another
/// contract, so source contracts chain across declarations.
#[test]
fn bare_source_contract_drops_a_long_use_chain_with_constant_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut child = Rc::new(contract(None));
            let innermost = Rc::downgrade(&child);
            for _ in 0..20_000 {
                child = Rc::new(contract(Some(DefaultValue::Prepared {
                    contract: Some(crate::typed::contract::ContractUse {
                        source: child.into(),
                        callable: Type::Unit,
                        meanings: Vec::new(),
                        receiver: None,
                    }),
                    selected: Box::new(Selected::Value {
                        origin: crate::hir::origin::Origin::This,
                        site: crate::token::Span::default(),
                    }),
                    meanings: Vec::new(),
                    ty: Type::Unit,
                })));
            }
            let Ok(source) = Rc::try_unwrap(child) else {
                unreachable!("the chain head has one owner")
            };
            drop(source);
            assert!(innermost.upgrade().is_none());
        })
        .unwrap()
        .join()
        .unwrap();
}
