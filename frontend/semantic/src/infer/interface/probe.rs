//! The detached queries for parsed code (its resolution, its typing probe) and
//! the memo that keeps both for one check.
use super::{
    check::file_bindings, invalid, projection::nominal, projector::Projector,
};
#[cfg(test)]
use crate::meter::interface::Limits;
use crate::{
    ast,
    decl::Declarations,
    infer::Infer,
    limits::meanings::meaning,
    meter::interface::Error,
    resolve::{self, sources::SourceContext, Origin, Resolved},
    token::Span,
    typed::{
        self,
        contract::{self, Named, SourceExpression},
        files::FileCache,
    },
    types::Type,
};
use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};

/// Completed [`Projector::probe`] queries of one interface check.
///
/// A probe's checking remainder reads only its inputs, the declarations and
/// the files, and those are fixed for the whole check. Equal inputs therefore
/// give the same result and the same checked decisions, which a hit replays.
/// The memo lives only as long as one check, so it can never go stale.
#[derive(Default)]
pub(super) struct Probes {
    /// The empty unit resolved against the declarations and files.
    pub(super) empty: Option<Result<Rc<Resolved>, ()>>,
    /// Resolution reads these inputs plus this check's fixed declarations/files.
    pub(super) expressions: BTreeMap<ExpressionInput, Rc<Resolved>>,
    /// Keyed by the probed expression.
    pub(super) done: BTreeMap<(Origin, usize), Vec<Probed>>,
    #[cfg(test)]
    pub(super) usage: Option<Limits>,
    /// Test-only bypass that re-runs every probe, for equality tests.
    pub(super) bypass: bool,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ExpressionInput {
    origin: Origin,
    expression: usize,
    spots: Vec<(String, Span)>,
    owner: Option<String>,
}

impl Probes {
    pub(super) fn resolved(
        &mut self,
        empty: &ast::Module,
        declarations: &Declarations,
        context: SourceContext<'_>,
    ) -> Result<Rc<Resolved>, ()> {
        let resolve = || {
            resolve::resolve_sources(empty, declarations, context)
                .map(Rc::new)
                .map_err(|_| ())
        };
        if self.bypass {
            return resolve();
        }
        self.empty.get_or_insert_with(resolve).clone()
    }
}

/// Everything a probe's query reads besides the expression, the
/// declarations and the files.
#[derive(PartialEq)]
struct ProbeInput {
    ty: Type,
    earlier: Vec<SlotInput>,
    owner: Option<Type>,
    predicate: bool,
    spots: Vec<(String, Span)>,
    reserve: usize,
}

/// A context slot's fields, in declaration order.
type SlotInput = (
    typed::Place,
    Option<String>,
    Type,
    bool,
    Option<usize>,
    Span,
);

/// One completed probe: its result and the decisions it appended to
/// `checked`.
pub(super) struct Probed {
    input: ProbeInput,
    result: Option<typed::DeclaredExpression>,
    appended: Vec<typed::DeclaredExpression>,
}

impl Projector<'_> {
    pub(super) fn resolved_expression(
        &mut self,
        source: &SourceExpression,
        spots: &[(String, Span)],
        owner: Option<&str>,
    ) -> Result<Rc<Resolved>, Error> {
        let input = ExpressionInput {
            origin: source.origin.clone(),
            expression: source.value.0,
            spots: spots.to_vec(),
            owner: owner.map(String::from),
        };
        if !self.probes.bypass {
            if let Some(resolved) = self.probes.expressions.get(&input) {
                return Ok(Rc::clone(resolved));
            }
        }
        let (resolved, _) = resolve::resolve_declared_expression_in_sources(
            self.module(&source.origin)
                .ok_or_else(|| invalid(0, source.module.span))?,
            self.declarations,
            &source.origin,
            source.value,
            spots,
            owner,
            self.context,
        );
        let resolved = Rc::new(resolved);
        if !self.probes.bypass {
            self.probes.expressions.insert(input, Rc::clone(&resolved));
        }
        Ok(resolved)
    }
    pub(super) fn probe(
        &mut self,
        source: &SourceExpression,
        spots: &[(String, Span)],
    ) -> Result<Option<typed::DeclaredExpression>, Error> {
        let context = self
            .place_context(source, spots)
            .or_else(|| self.named_context(source, spots));
        let Some((ty, mut earlier, owner, predicate)) = context else {
            return Ok(None);
        };
        self.meter.work(
            (source.module.expressions.len()
                + source.module.types.len()
                + source.module.patterns.len()
                + 1) as u64,
        )?;
        let empty = ast::Module::default();
        let resolved = self
            .probes
            .resolved(&empty, self.declarations, self.context)
            .map_err(|()| invalid(0, source.module.span))?;
        let reserve =
            self.reserved_variables(source, &ty, &earlier, owner.as_ref())?;
        // Charges above are paid on a hit too, so metering is unchanged. The
        // origin names the module (`Projector::module`), so the expression
        // key is complete.
        let key = (source.origin.clone(), source.value.0);
        let input = ProbeInput {
            ty: ty.clone(),
            earlier: earlier.iter().map(slot_input).collect(),
            owner: owner.clone(),
            predicate,
            spots: spots.to_vec(),
            reserve,
        };
        if !self.probes.bypass {
            if let Some(probed) = self
                .probes
                .done
                .get(&key)
                .and_then(|done| done.iter().find(|p| p.input == input))
            {
                self.checked.extend(probed.appended.iter().cloned());
                return Ok(probed.result.clone());
            }
        }
        let checked_before = self.checked.len();
        let cache = FileCache::fresh(self.context);
        let mut query = Infer::new(
            &empty,
            &resolved,
            self.declarations,
            self.context.files,
            None,
            &[],
            &cache,
        );
        query.capture_contracts = true;
        for _ in 0..reserve {
            query.fresh();
        }
        if let Some(owner) = owner.as_ref().filter(|_| predicate) {
            let limited = query.limited(owner.clone());
            earlier.push(self_slot(meaning(&limited).clone(), spots));
        }
        let slot = result_slot(source, ty);
        let (_, valid) = query.declared_context(
            &source.origin,
            &slot,
            &earlier,
            slot.site,
            true,
            owner.as_ref(),
        );
        if valid.is_err() {
            return if predicate {
                Err(invalid(0, slot.site))
            } else {
                Ok(None)
            };
        }
        let result = cache
            .expressions
            .borrow()
            .get(&(source.origin.clone(), source.value.0))
            .cloned();
        self.cached_expressions(&cache);
        let appended = self.checked[checked_before..].to_vec();
        self.probes.done.entry(key).or_default().push(Probed {
            input,
            result: result.clone(),
            appended,
        });
        Ok(result)
    }
    /// The slot of the innermost contract place whose default is this site.
    fn place_context(
        &self,
        source: &SourceExpression,
        spots: &[(String, Span)],
    ) -> Option<(Type, Vec<super::Slot>, Option<Type>, bool)> {
        for contract in self.contexts.iter().rev() {
            for (index, place) in contract.places.iter().enumerate() {
                if place.default.as_ref().is_some_and(|d| {
                    d.origin == source.origin && d.value == source.value
                }) {
                    let earlier =
                        parameter_slots(&contract.places[..index], spots);
                    return Some((
                        place.ty.clone(),
                        earlier,
                        contract.member.owner.clone(),
                        false,
                    ));
                }
            }
        }
        None
    }
    /// The slot of the first named context, from the last, whose predicate
    /// or a constructor field default is this site.
    fn named_context(
        &self,
        source: &SourceExpression,
        spots: &[(String, Span)],
    ) -> Option<(Type, Vec<super::Slot>, Option<Type>, bool)> {
        for named in self.named_contexts.iter().rev() {
            if named
                .predicates
                .iter()
                .any(|d| d.origin == source.origin && d.value == source.value)
            {
                return Some((
                    super::prelude("Bool"),
                    Vec::new(),
                    Some(named.shape.ty.clone()),
                    true,
                ));
            }

            if let Some(context) = field_context(named, source, spots) {
                return Some(context);
            }
        }
        None
    }
    /// The fresh variables a probe's query reserves: the code's binder count,
    /// or one past the highest variable the slot types name if that is more.
    fn reserved_variables(
        &mut self,
        source: &SourceExpression,
        ty: &Type,
        earlier: &[super::Slot],
        owner: Option<&Type>,
    ) -> Result<usize, Error> {
        let mut variables = Vec::new();
        ty.variables(&mut variables);
        for slot in earlier {
            slot.ty.variables(&mut variables);
        }
        if let Some(owner) = owner {
            owner.variables(&mut variables);
        }
        let (_, binder_count) = self.code_binders(source)?;
        Ok(binder_count.max(
            variables
                .iter()
                .map(|v| v.0 as usize + 1)
                .max()
                .unwrap_or(0),
        ))
    }
    /// Adds the checked decisions the file cache made and the written bindings
    /// of each file it checked.
    fn cached_expressions(&mut self, cache: &FileCache) {
        self.checked
            .extend(cache.expressions.borrow().values().cloned());
        for (stem, file) in cache.files.borrow().iter() {
            let origin = Origin::File(stem.clone());
            if let Some(module) = self.module(&origin) {
                file_bindings(&mut self.checked, &origin, module, file);
            }
        }
    }
}

/// The slot of a constructor field whose default is this site. When fields of
/// several constructors match, the last constructor wins; within one
/// constructor, the first matching field.
fn field_context(
    named: &Named,
    source: &SourceExpression,
    spots: &[(String, Span)],
) -> Option<(Type, Vec<super::Slot>, Option<Type>, bool)> {
    let mut context = None;
    for constructor in &named.shape.constructors {
        for field in &constructor.fields {
            if matches!(&field.default,Some(typed::DefaultValue::Declared{origin,value}) if *origin==source.origin && *value==source.value)
            {
                let earlier = field_slots(named, &constructor.fields, spots);
                context = Some((
                    field.ty.clone(),
                    earlier,
                    Some(named.shape.ty.clone()),
                    false,
                ));
                break;
            }
        }
    }
    context
}

/// The named parameters among `places` that have a spot, as slots at their
/// spots.
fn parameter_slots(
    places: &[contract::Place],
    spots: &[(String, Span)],
) -> Vec<super::Slot> {
    places
        .iter()
        .filter_map(|p| {
            let typed::Place::Parameter(Some(name)) = &p.place else {
                return None;
            };
            let site = spots.iter().find(|(n, _)| n == name)?.1;
            Some(super::Slot {
                place_kind: p.place.clone(),
                name: Some(name.clone()),
                ty: p.ty.clone(),
                default: false,
                value: None,
                site,
            })
        })
        .collect()
}

/// A constructor's fields that have a spot, as slots of the named type at
/// their spots.
fn field_slots(
    named: &Named,
    fields: &[typed::FieldShape],
    spots: &[(String, Span)],
) -> Vec<super::Slot> {
    fields
        .iter()
        .filter_map(|f| {
            let site = spots.iter().find(|(n, _)| *n == f.name)?.1;
            Some(super::Slot {
                place_kind: typed::Place::Field {
                    owner: nominal(&named.shape.ty)?.name,
                    name: f.name.clone(),
                },
                name: Some(f.name.clone()),
                ty: f.ty.clone(),
                default: false,
                value: None,
                site,
            })
        })
        .collect()
}

fn slot_input(slot: &super::Slot) -> SlotInput {
    (
        slot.place_kind.clone(),
        slot.name.clone(),
        slot.ty.clone(),
        slot.default,
        slot.value.map(|value| value.0),
        slot.site,
    )
}

/// The `self` parameter a predicate's query sees, of type `ty`, at the first
/// spot.
fn self_slot(ty: Type, spots: &[(String, Span)]) -> super::Slot {
    super::Slot {
        place_kind: typed::Place::Parameter(Some(String::from("self"))),
        name: Some(String::from("self")),
        ty,
        default: false,
        value: None,
        site: spots.first().map_or_else(Span::default, |(_, site)| *site),
    }
}

/// The slot the default fills: the result, of type `ty`, at the default.
fn result_slot(source: &SourceExpression, ty: Type) -> super::Slot {
    super::Slot {
        place_kind: typed::Place::Result,
        name: None,
        ty,
        default: true,
        value: Some(source.value),
        site: source
            .module
            .expr(source.value)
            .map_or_else(Span::default, |e| e.span),
    }
}
