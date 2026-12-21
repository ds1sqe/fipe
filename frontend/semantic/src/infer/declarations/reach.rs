//! What one member's contract refers to, asked of the checker's projector.
//!
//! The same walk that builds a member's projection also visits every other
//! member its contract names: the nominal types of its scheme, defaults and
//! predicates, and the members its code calls. This reads that walk's
//! result without keeping its atoms.
use super::{
    check::check_with, contract::type_names, probe::Probes,
    projection::nominal, projector::Projector,
};
use crate::{
    decl::Declarations,
    infer::catalog::CheckedDeclarations,
    meter::declarations::{DeclarationMeter, Error, Limits},
    resolve::{sources::SourceContext, Origin},
    token::Span,
    typed::contract::{Named, SourceContract},
    types::{Obligation, Type, TypeName},
};
use alloc::{collections::BTreeSet, vec::Vec};

/// The member whose contract is asked about.
#[derive(Clone, Copy, Debug)]
pub enum Subject<'a> {
    /// A value or impl member, by the span of its declared name.
    Member { origin: &'a Origin, site: Span },
    /// A value with no written type: its body fixes its type, so what the
    /// body calls is part of its contract. Named by its binding's span.
    Inferred { origin: &'a Origin, site: Span },
    /// A type, by its original name.
    Type(&'a TypeName),
}

/// The members one contract refers to, other than itself, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reached {
    /// Members called by code, by origin and the span of their name.
    pub sites: Vec<(Origin, Span)>,
    /// Nominal types the contract names, directly or through a schema.
    pub types: Vec<TypeName>,
}

/// One check of the declarations, kept to answer many contract queries
/// under a single meter.
pub struct Reach<'a> {
    declarations: &'a Declarations,
    context: SourceContext<'a>,
    checked: CheckedDeclarations,
    meter: DeclarationMeter,
    probes: Probes,
}

impl<'a> Reach<'a> {
    /// Checks `declarations` with the prelude's own members included.
    pub fn new(
        declarations: &'a Declarations,
        context: SourceContext<'a>,
        limits: Limits,
    ) -> Result<Self, Error> {
        let mut probes = Probes::default();
        let checked =
            check_with(declarations, context, limits, true, None, &mut probes)?;
        Ok(Self {
            declarations,
            context,
            checked,
            meter: DeclarationMeter::new(limits),
            probes,
        })
    }

    /// The members `subject`'s contract refers to.
    pub fn reached(&mut self, subject: Subject<'_>) -> Result<Reached, Error> {
        let mut projector = Projector::new(
            self.declarations,
            self.context,
            &self.checked.members,
            &self.checked.checked,
            &mut self.meter,
            &mut self.probes,
        );
        let mut types = Vec::new();
        let own = match subject {
            Subject::Member { origin, site }
            | Subject::Inferred { origin, site } => {
                let source = projector.source(origin, site)?;
                projector.contract(&source)?;
                if matches!(subject, Subject::Inferred { .. }) {
                    if let Some(body) = &source.body {
                        projector.code(body)?;
                    }
                }
                projector.drain()?;
                member_types(&source, &mut types);
                Some((origin.clone(), site))
            }
            Subject::Type(name) => {
                let ty = Type::Named {
                    name: name.clone(),
                    arguments: Vec::new(),
                };
                projector.code_types(&ty, &name.origin)?;
                projector.drain()?;
                if let Some(schema) =
                    projector.named_contexts.iter().find(|schema| {
                        nominal(&schema.shape.ty).as_ref() == Some(name)
                    })
                {
                    schema_types(schema, &mut types);
                }
                None
            }
        };
        let skip = match subject {
            Subject::Type(name) => Some(name),
            Subject::Member { .. } | Subject::Inferred { .. } => None,
        };
        let types: BTreeSet<TypeName> = types
            .into_iter()
            .filter(|name| Some(name) != skip)
            .collect();
        Ok(Reached {
            sites: projector
                .dependencies
                .iter()
                .filter(|site| Some(*site) != own.as_ref())
                .cloned()
                .collect(),
            types: types.into_iter().collect(),
        })
    }
}

/// The nominal types a member's own contract names: its scheme, owner,
/// claim and places, and the types its constraints name.
fn member_types(source: &SourceContract, found: &mut Vec<TypeName>) {
    type_names(&source.scheme.ty, found);
    for ty in [&source.member.owner, &source.member.claim]
        .into_iter()
        .flatten()
    {
        type_names(ty, found);
    }
    for place in &source.places {
        type_names(&place.ty, found);
    }
    obligation_types(&source.scheme.obligations, found);
}

/// The nominal types a type's own declaration names: its bases, the
/// types of its fields, its parameters' bounds and defaults, and the
/// types its constraints name.
fn schema_types(schema: &Named, found: &mut Vec<TypeName>) {
    for ty in &schema.shape.bases {
        type_names(ty, found);
    }
    for constructor in &schema.shape.constructors {
        for field in &constructor.fields {
            type_names(&field.ty, found);
        }
    }
    for (_, bound, default) in &schema.parameters {
        for ty in bound.iter().chain(default) {
            type_names(ty, found);
        }
    }
    obligation_types(&schema.members, found);
}

fn obligation_types(obligations: &[Obligation], found: &mut Vec<TypeName>) {
    for obligation in obligations {
        match obligation {
            Obligation::Claim { head, class, .. } => {
                type_names(head, found);
                type_names(class, found);
            }
            Obligation::Member { head, ty, .. } => {
                type_names(head, found);
                type_names(ty, found);
            }
        }
    }
}
