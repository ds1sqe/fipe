//! Default values known from claims, built-in types and record fields.
use super::{Infer, DERIVE_RIGID};
use crate::{token::Span, types::Type};
use alloc::vec::Vec;

impl Infer<'_> {
    pub(in super::super) fn default_available(&mut self, ty: &Type) -> bool {
        self.type_default(ty).is_some()
    }

    pub(in super::super) fn type_default(
        &mut self,
        ty: &Type,
    ) -> Option<crate::typed::known::Known> {
        use crate::typed::known::{Integer, Known, Range};
        let length_fact = |length| Known {
            parts: alloc::vec![(
                "len".into(),
                Known {
                    range: Some(Range::exact(Integer::new(false, length))),
                    ..Known::default()
                }
            )],
            ..Known::default()
        };
        if let Type::Limited { meaning, .. } = ty {
            let known = self.type_default(meaning)?;
            return crate::limits::default_proved(
                &self.limit_inputs(),
                ty,
                &known,
            )
            .then_some(known);
        }
        if !matches!(ty, Type::Named { name, .. } if name.origin == crate::resolve::Origin::Prelude)
            && self.claim_member_count(
                ty,
                &super::prelude("Default"),
                "default",
            ) > 0
        {
            return Some(Known::default());
        }
        match ty {
            // A bounded parameter defaults only inside its owner's proof.
            // Elsewhere, such as a generic function's `Default a`, there is
            // no dictionary to carry the argument's default at run time.
            Type::Rigid(name)
                if name.starts_with(DERIVE_RIGID)
                    && self
                        .claim_candidates(ty)
                        .contains(&super::prelude("Default")) =>
            {
                Some(Known::default())
            }
            Type::Unit => Some(Known::default()),
            Type::Named { name, .. }
                if name.origin == crate::resolve::Origin::Prelude
                    && matches!(
                        name.name.as_str(),
                        "Bool" | "Vec" | "Deque" | "Maybe"
                    ) =>
            {
                if matches!(name.name.as_str(), "Vec" | "Deque") {
                    return Some(Known {
                        meaning: Some(name.clone()),
                        ..length_fact(0.into())
                    });
                }
                Some(Known {
                    boolean: (name.name == "Bool").then_some(false),
                    constructor: (name.name == "Maybe")
                        .then(|| "Nothing".into()),
                    ..Known::default()
                })
            }
            Type::Named { name, arguments } => {
                self.record_type_default(ty, name, arguments)
            }
            Type::Array { element, length } => {
                self.type_default(element)?;
                Some(match length.as_ref() {
                    Type::Number(length) => length_fact(length.clone()),
                    _ => Known::default(),
                })
            }
            _ => None,
        }
    }

    fn record_type_default(
        &mut self,
        ty: &Type,
        name: &crate::types::TypeName,
        arguments: &[Type],
    ) -> Option<crate::typed::known::Known> {
        use crate::typed::known::Known;
        if (name.origin == crate::resolve::Origin::Prelude
            && name.name == "String")
            || self.state.lowering.contains(name)
        {
            return None;
        }
        if !arguments.is_empty() {
            let class = super::prelude("Default");
            if self.claims(ty, false).contains(&class)
                && self.generic_derivation_ready(
                    ty,
                    &class,
                    "default",
                    Span::default(),
                ) == Some(false)
            {
                return None;
            }
        }
        self.state.lowering.push(name.clone());
        // The loop below finds each field's default. Finding it here as well
        // doubles the work with each level of nested records.
        let fields = self.lower_fields(ty, false);
        let result = fields.and_then(|fields| {
            let module = self.owner(&name.origin)?;
            let (_, members) = self.type_item(module, &name.name)?;
            let mut parts = Vec::new();
            for field in fields {
                let value = members?.iter().find_map(|m| match m {
                    crate::ast::Member::Field(f)
                        if super::last(&f.name) == field.name =>
                    {
                        f.default
                    }
                    _ => None,
                });
                let known = match value {
                    Some(id) => crate::limits::default_fact(module, id),
                    None => self.type_default(&field.ty)?,
                };
                parts.push((field.name, known));
            }
            Some(Known {
                parts,
                constructor: Some(name.name.clone()),
                ..Known::default()
            })
        });
        self.state.lowering.pop();
        result
    }
}
