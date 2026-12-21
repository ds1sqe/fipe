//! Index the semantic identities already fixed by checking.
//! This file holds the index with its namespaces, meanings and checked
//! shapes, the source, contribution and scope types its children share,
//! literal forms, and the readers of the checked tree and of lowered types
//! they use.
mod calls;
mod defaults;
mod emit;
pub use emit::file_order;
mod expressions;
mod gates;
mod instantiation;
mod patterns;
mod reserve;
mod session;
pub use session::{restore_table, truncate_tables, Journal, Undo};
mod type_input;

use crate::{
    hir,
    resolve::Origin,
    typed::Shape,
    types::{Type, TypeName},
};
use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};
use core::cell::RefCell;

/// Original source order used by every backend declaration ordinal.
pub fn declaration_names(
    module: &crate::ast::Module,
) -> impl Iterator<Item = &crate::ast::Name> {
    use crate::ast::{Entry, ImplMember, ItemKind};
    module.entries.iter().flat_map(|entry| {
        let (single, members): (_, &[ImplMember]) = match entry {
            Entry::Item(item) => match &item.kind {
                ItemKind::Declare { name, .. } => (Some(name), &[]),
                ItemKind::Impl { members, .. } => (None, members),
                _ => (None, &[]),
            },
            Entry::Line(_) => (None, &[]),
        };
        single.into_iter().chain(members.iter().filter_map(
            |member| match member {
                ImplMember::Named {
                    name, value: None, ..
                } => Some(name),
                ImplMember::Named { value: Some(_), .. }
                | ImplMember::Constructor { .. } => None,
            },
        ))
    })
}

#[derive(Clone, Debug, Default)]
pub struct Index {
    instantiation_meter: Option<Rc<crate::meter::RunMeter>>,
    pub fragment_start: Option<usize>,
    pub store: session::Store,
    namespaces: BTreeMap<Origin, usize>,
    pub meanings: BTreeMap<TypeName, usize>,
    parameters: BTreeMap<(Origin, Parameter), usize>,
    definitions: BTreeMap<(Origin, crate::token::Span), usize>,
    gates: BTreeMap<TypeName, Vec<usize>>,
    declarations: BTreeMap<(Origin, crate::token::Span), usize>,
    dispatch: BTreeMap<(String, bool), usize>,
    constant_defaults: Vec<usize>,
    home: Option<Origin>,
    /// A line's own variables that became weak, by slot.
    session_variables: BTreeMap<(Origin, u32), usize>,
    /// How many weak variables each line started with: a variable below
    /// that is the earlier weak variable of that number.
    weak_before: BTreeMap<Origin, usize>,
    weak_slots: Vec<usize>,
    emitted: Vec<(Origin, Vec<crate::ast::ExprId>)>,
}

type InstantiationEvidence =
    (hir::InstantiationTarget, Rc<hir::InstantiationBindings>);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Parameter {
    Variable(u32),
    Rigid(String),
}

impl Index {
    /// The session's tables, for reading.
    #[must_use]
    pub fn tables(&self) -> core::cell::Ref<'_, hir::Tables> {
        self.store.tables()
    }

    pub fn namespace(&mut self, origin: &Origin) -> usize {
        if let Some(index) = self.namespaces.get(origin) {
            return *index;
        }
        let label = match origin {
            Origin::This => String::from("main"),
            Origin::Prelude => String::from("prelude"),
            Origin::Commands => String::from("commands"),
            Origin::Host(name) | Origin::File(name) => name.clone(),
            Origin::Line(line) => alloc::format!("line {}", line + 1),
        };
        let index = self.store.push_namespace(
            label,
            *origin == Origin::Prelude,
            *origin == Origin::This,
        );
        self.namespaces.insert(origin.clone(), index);
        index
    }

    #[must_use]
    pub fn origins(&self) -> Vec<Origin> {
        let mut origins = alloc::vec![Origin::This; self.namespaces.len()];
        for (origin, index) in &self.namespaces {
            origins[*index] = origin.clone();
        }
        origins
    }

    pub fn meaning(&mut self, home: &Origin, name: &TypeName) -> usize {
        let name = TypeName {
            origin: home_origin(home, &name.origin),
            name: name.name.clone(),
        };
        if let Some(index) = self.meanings.get(&name) {
            return *index;
        }
        let namespace = self.namespace(&name.origin);
        let index = self.store.push_meaning(hir::Meaning {
            resource: false,
            parameter_kinds: Vec::new(),
            label: name.name.clone(),
            namespace,
            parameters: Vec::new(),
            constructors: Vec::new(),
        });
        self.meanings.insert(name, index);
        index
    }

    pub fn precharge_shape_roles(
        prepared: &Prepared<'_>,
        meter: &crate::meter::RunMeter,
    ) -> Result<(), crate::meter::RunBound> {
        for source in &prepared.sources {
            meter.work(1)?;
            for shape in &source.typed.shapes {
                meter.work(1)?;
                // Shape retention and physical Meaning completion each copy roles.
                let copies =
                    shape.parameter_kinds.len().checked_mul(2).ok_or_else(
                        || meter.refuse(crate::meter::RunBound::Edges),
                    )?;
                meter.edges(copies)?;
            }
        }
        Ok(())
    }

    pub fn shapes(&mut self, home: &Origin, shapes: &[Shape]) {
        for shape in shapes {
            if let Type::Named { name, .. } = &shape.ty {
                let key = TypeName {
                    origin: home_origin(home, &name.origin),
                    name: name.name.clone(),
                };
                // A checked shape is complete even with no constructors.
                // Keep its first home and generic variable correspondence.
                if self.store.shapes().contains_key(&key) {
                    continue;
                }
                self.store.insert_shape(key, (home.clone(), shape.clone()));
            }
            let Type::Named { name, arguments } = &shape.ty else {
                unreachable!("checked layouts name their declaration")
            };
            let index = self.meaning(home, name);
            if !self.store.tables().meanings[index].constructors.is_empty() {
                continue;
            }
            assert_eq!(
                shape.parameter_kinds.len(),
                arguments.len(),
                "checked declaration roles"
            );
            let parameter_kinds = shape.parameter_kinds.clone();
            let parameters = arguments
                .iter()
                .map(|ty| {
                    let hir::Type::Parameter(parameter) = self.ty(home, ty)
                    else {
                        unreachable!("layout parameters are generic")
                    };
                    parameter
                })
                .collect();
            let constructors = shape
                .constructors
                .iter()
                .map(|constructor| hir::Constructor {
                    label: constructor.name.clone(),
                    fields: constructor
                        .fields
                        .iter()
                        .map(|field| hir::Field {
                            label: field.name.clone(),
                            ty: self.ty(home, &field.ty),
                        })
                        .collect(),
                })
                .collect();
            let mut meaning = self.store.meaning_mut(index);
            meaning.resource = shape.resource;
            meaning.parameters = parameters;
            meaning.parameter_kinds = parameter_kinds;
            meaning.constructors = constructors;
        }
    }
}

fn home_origin(home: &Origin, origin: &Origin) -> Origin {
    if *origin == Origin::This {
        home.clone()
    } else {
        origin.clone()
    }
}

fn form(literal: &crate::ast::Literal) -> hir::Form {
    use crate::ast::Literal;
    match literal {
        Literal::Unit => hir::Form::Unit,
        Literal::Int {
            negative,
            magnitude,
            radix,
            digits,
        } => hir::Form::Whole {
            negative: *negative,
            magnitude: magnitude.clone(),
            radix: *radix,
            digits: *digits,
        },
        Literal::Float(text) => fraction(text),
        Literal::Str { value, .. } => hir::Form::Text(value.clone()),
        Literal::Affixed(value) => hir::Form::Bytes(
            crate::resolve::bytes(value)
                .expect("checked byte literal")
                .to_vec(),
        ),
    }
}

fn fraction(text: &str) -> hir::Form {
    use crate::{token::Magnitude, typed::known::Integer};
    let (mantissa, exponent) =
        text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let negative = mantissa.starts_with('-');
    let mantissa = mantissa.trim_start_matches(['-', '+']);
    let places = mantissa.split_once('.').map_or(0, |(_, part)| {
        part.bytes().filter(|byte| *byte != b'_').count()
    });
    let digits: String = mantissa.chars().filter(|ch| *ch != '.').collect();
    let exponent = Integer::new(
        exponent.starts_with('-'),
        Magnitude::parse(exponent.trim_start_matches(['-', '+']), 10)
            .expect("checked fractional exponent"),
    )
    .add(&Integer::new(
        true,
        Magnitude::from(u64::try_from(places).expect("source length fits u64")),
    ));
    hir::Form::Fraction {
        negative,
        digits: Magnitude::parse(&digits, 10)
            .expect("checked fractional digits"),
        exponent_negative: exponent.negative,
        exponent: exponent.magnitude,
    }
}

#[derive(Clone, Copy)]
struct TypeInput<'a> {
    ty: &'a Type,
    home: &'a Origin,
    parameters_home: &'a Origin,
    bindings: &'a [(crate::types::Var, Self)],
}

impl<'a> TypeInput<'a> {
    const fn child(self, ty: &'a Type) -> Self {
        Self { ty, ..self }
    }

    fn bound(self) -> Option<Self> {
        let Type::Var(var) = self.ty else {
            return None;
        };
        self.bindings
            .iter()
            .find_map(|(formal, actual)| (formal == var).then_some(*actual))
    }
}

#[derive(Clone)]
pub struct Source<'a> {
    pub initializes_file: bool,
    pub declarations: &'a crate::decl::Declarations,
    pub files: &'a [(String, crate::ast::Module)],
    pub module: Rc<crate::ast::Module>,
    pub resolved: Rc<crate::resolve::Resolved>,
    pub typed: Rc<crate::typed::Typed>,
    pub home: Origin,
    pub parameters_home: Origin,
    /// The origin a `This` type name in `typed` denotes: `home`, except
    /// in a written default instantiated from another module, whose
    /// solved types name the caller's declarations as the caller does.
    pub type_home: Origin,
    pub roots: Vec<crate::ast::ExprId>,
}

impl Source<'_> {
    /// [`Self::type_home`] of the instance of a written default from
    /// `origin` (as this source names it) called here. A Prelude, Host
    /// or Commands default is typed with its own declarations named
    /// absolutely, so a remaining `This` is the caller's. A file's
    /// default is typed as the file names it, so `This` is the file.
    fn instance_type_home(&self, origin: &Origin) -> Origin {
        match origin {
            Origin::File(_) => origin.clone(),
            _ => self.type_home.clone(),
        }
    }
}

/// A source closure prepared without changing the session's runtime index.
pub struct Prepared<'a> {
    pub sources: Vec<Source<'a>>,
    definitions: Vec<Vec<DefinitionInput>>,
    contributions: Vec<Contribution>,
}

pub struct Contribution {
    nodes: crate::infer::SourceNodes,
    pub owned: alloc::collections::BTreeSet<crate::token::Span>,
    lexical: bool,
    pub replay: bool,
}

struct Readiness<'a, 'module> {
    sources: &'a [Source<'module>],
    contributions: &'a [Contribution],
    owned: &'a alloc::collections::BTreeSet<(Origin, crate::token::Span)>,
    definitions: &'a alloc::collections::BTreeSet<(Origin, crate::token::Span)>,
}

pub struct DefinitionInput {
    site: crate::token::Span,
    body_span: crate::token::Span,
    label: String,
    expression: Option<crate::ast::ExprId>,
    arms: Vec<crate::ast::Arm>,
    fill: bool,
}

pub struct Scope {
    receiving_calls: RefCell<BTreeMap<crate::token::Span, usize>>,
    payload_casts: BTreeMap<usize, (crate::token::Span, crate::ast::ExprId)>,
    receivers: RefCell<BTreeMap<crate::token::Span, usize>>,
    nodes: Vec<Option<usize>>,
    pub slots: BTreeMap<crate::token::Span, usize>,
}

impl Scope {
    fn expression(&self, id: crate::ast::ExprId) -> usize {
        self.nodes[id.0].expect("executable expression was checked")
    }
}

struct Body {
    definition: usize,
    expression: Option<crate::ast::ExprId>,
    arms: Vec<crate::ast::Arm>,
}

fn lines(module: &crate::ast::Module) -> Vec<crate::ast::ExprId> {
    module
        .entries
        .iter()
        .filter_map(|entry| match entry {
            crate::ast::Entry::Line(id) => Some(*id),
            crate::ast::Entry::Item(_) => None,
        })
        .collect()
}

/// The names a pattern binds, in written order.
fn pattern_names<'m>(
    module: &'m crate::ast::Module,
    pattern: crate::ast::PatternId,
    names: &mut Vec<&'m crate::ast::Name>,
) {
    use crate::ast::PatternKind as P;
    match &module.patterns[pattern.0].kind {
        P::Name(name) => names.push(name),
        P::Wildcard | P::Literal(_) | P::Default { .. } => (),
        P::Constructor { payload, .. } | P::Group(payload) => {
            pattern_names(module, *payload, names);
        }
        P::Tuple(parts) | P::List(parts) => {
            for part in parts {
                pattern_names(module, *part, names);
            }
        }
        P::Outcome { payload, .. } => {
            if let Some(payload) = payload {
                pattern_names(module, *payload, names);
            }
        }
        P::Record { fields, .. } => {
            for field in fields {
                match field.pattern {
                    Some(part) => pattern_names(module, part, names),
                    None => names.push(&field.name),
                }
            }
        }
    }
}

fn owner<'a>(
    declarations: &'a crate::decl::Declarations,
    files: &'a [(String, crate::ast::Module)],
    origin: &Origin,
) -> &'a crate::ast::Module {
    match origin {
        Origin::Prelude => &declarations.prelude.module,
        Origin::Commands => {
            &declarations
                .commands
                .as_ref()
                .expect("command namespace")
                .module
        }
        Origin::Host(name) => {
            &declarations
                .get_module(name)
                .expect("checked namespace")
                .module
        }
        Origin::File(name) => {
            &files
                .iter()
                .find(|(stem, _)| stem == name)
                .expect("checked file")
                .1
        }
        _ => unreachable!("supplied expression owner"),
    }
}

fn free_parameters(ty: &hir::Type, parameters: &mut Vec<usize>) {
    match ty {
        hir::Type::Parameter(index) => {
            if !parameters.contains(index) {
                parameters.push(*index);
            }
        }
        hir::Type::Meaning {
            arguments: parts, ..
        }
        | hir::Type::Tuple(parts)
        | hir::Type::Packed(parts)
        | hir::Type::All(parts)
        | hir::Type::Sum(parts) => {
            for ty in parts {
                free_parameters(ty, parameters);
            }
        }
        hir::Type::Function { parameter, result }
        | hir::Type::Array {
            element: parameter,
            length: result,
        } => {
            free_parameters(parameter, parameters);
            free_parameters(result, parameters);
        }
        hir::Type::Not(inner) => free_parameters(inner, parameters),
        _ => (),
    }
}

#[cfg(test)]
mod source_binding_tests;

#[cfg(test)]
mod declaration_order_tests;
