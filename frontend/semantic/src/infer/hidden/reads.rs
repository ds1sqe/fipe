//! Types read at a site by casts, test predicates and selected members.

use super::{default_edges, Infer, ReadKey};
use crate::{
    hir::ConversionMode as Mode,
    limits::meanings::meaning,
    resolve::Origin,
    token::Span,
    typed::{Selected, Typed},
    types::Type,
};
use alloc::{collections::BTreeMap, vec::Vec};

/// The same lexical distinction as lowering's contextual type input: a base's
/// formal belongs to its declaration, while a bound actual keeps its caller.
#[derive(Clone, Copy)]
struct PredicateInput<'a> {
    ty: &'a Type,
    home: &'a Origin,
    parameters_home: &'a Origin,
    bindings: &'a [(crate::types::Var, Self)],
}
impl<'a> PredicateInput<'a> {
    const fn child(self, ty: &'a Type) -> Self {
        Self { ty, ..self }
    }
    fn bound(self) -> Option<Self> {
        let Type::Var(var) = self.ty else { return None };
        self.bindings
            .iter()
            .find_map(|(formal, actual)| (formal == var).then_some(*actual))
    }
}
#[derive(Clone, Copy)]
enum PredicateMode {
    Entry,
    Arrows,
    Run,
}
pub(super) struct PredicateRead {
    pub(super) site: Span,
    pub(super) home: Origin,
    pub(super) parameter: Type,
}
#[derive(Default)]
struct PredicateCatalog {
    shapes: BTreeMap<crate::types::TypeName, (Origin, crate::typed::Shape)>,
    tests: alloc::collections::BTreeSet<crate::types::TypeName>,
}
pub(super) struct SourceReads<'a> {
    pub(super) ordinary: Vec<(Span, &'a Type)>,
    pub(super) predicates: Vec<PredicateRead>,
}
fn effective_name(
    home: &Origin,
    name: &crate::types::TypeName,
) -> crate::types::TypeName {
    crate::types::TypeName {
        origin: if name.origin == Origin::This {
            home.clone()
        } else {
            name.origin.clone()
        },
        name: name.name.clone(),
    }
}

/// Project only Parameter syntax that a lowered Test argument materializes.
/// Limited arguments lower their meaning, whereas a predicate follows its name.
fn test_parameters(
    input: PredicateInput<'_>,
    site: Span,
    out: &mut Vec<PredicateRead>,
) {
    if let Some(actual) = input.bound() {
        test_parameters(actual, site, out);
        return;
    }
    match input.ty {
        Type::Var(_) | Type::Rigid(_) => out.push(PredicateRead {
            site,
            home: input.parameters_home.clone(),
            parameter: input.ty.clone(),
        }),
        Type::Named { arguments, .. }
        | Type::Tuple(arguments)
        | Type::Either(arguments)
        | Type::Both(arguments)
        | Type::Sum(arguments) => {
            for part in arguments {
                test_parameters(input.child(part), site, out);
            }
        }
        Type::Function { parameter, result } => {
            test_parameters(input.child(parameter), site, out);
            test_parameters(input.child(result), site, out);
        }
        Type::Array { element, length } => {
            test_parameters(input.child(element), site, out);
            test_parameters(input.child(length), site, out);
        }
        Type::Limited { meaning, .. } => {
            test_parameters(input.child(meaning), site, out);
        }
        Type::Not(inner) => test_parameters(input.child(inner), site, out),
        Type::Unit | Type::Number(_) => (),
    }
}
fn predicate_parameters<'a>(
    input: PredicateInput<'a>,
    mode: PredicateMode,
    site: Span,
    catalog: &'a PredicateCatalog,
    visiting: &mut Vec<crate::types::TypeName>,
    out: &mut Vec<PredicateRead>,
) {
    if let Some(actual) = input.bound() {
        predicate_parameters(actual, mode, site, catalog, visiting, out);
        return;
    }
    if let Type::Limited { name, .. } = input.ty {
        predicate_parameters(
            input.child(name),
            mode,
            site,
            catalog,
            visiting,
            out,
        );
        return;
    }
    if matches!(mode, PredicateMode::Entry | PredicateMode::Arrows) {
        if let Type::Function { parameter, result } = input.ty {
            predicate_parameters(
                input.child(parameter),
                PredicateMode::Entry,
                site,
                catalog,
                visiting,
                out,
            );
            predicate_parameters(
                input.child(result),
                PredicateMode::Arrows,
                site,
                catalog,
                visiting,
                out,
            );
            return;
        }
        if matches!(mode, PredicateMode::Arrows) {
            return;
        }
    }
    match input.ty {
        Type::Both(parts) | Type::Either(parts) => {
            for part in parts {
                predicate_parameters(
                    input.child(part),
                    PredicateMode::Run,
                    site,
                    catalog,
                    visiting,
                    out,
                );
            }
        }
        Type::Not(inner) => predicate_parameters(
            input.child(inner),
            PredicateMode::Run,
            site,
            catalog,
            visiting,
            out,
        ),
        Type::Named { .. } => {
            named_predicate_parameters(input, site, catalog, visiting, out);
        }
        // Run treats a Function as true; record fields are not predicates.
        _ => (),
    }
}

fn named_predicate_parameters<'a>(
    input: PredicateInput<'a>,
    site: Span,
    catalog: &'a PredicateCatalog,
    visiting: &mut Vec<crate::types::TypeName>,
    out: &mut Vec<PredicateRead>,
) {
    let Type::Named { name, arguments } = input.ty else {
        unreachable!("named predicate input")
    };
    let name = effective_name(input.home, name);
    if visiting.contains(&name) {
        return;
    }
    visiting.push(name.clone());
    if let Some((home, shape)) = catalog.shapes.get(&name) {
        let Type::Named {
            arguments: formals, ..
        } = &shape.ty
        else {
            unreachable!("named shape")
        };
        let bindings: Vec<_> = formals
            .iter()
            .zip(arguments)
            .filter_map(|(formal, actual)| {
                let Type::Var(var) = formal else { return None };
                Some((*var, input.child(actual)))
            })
            .collect();
        for base in &shape.bases {
            predicate_parameters(
                PredicateInput {
                    ty: base,
                    home,
                    parameters_home: home,
                    bindings: &bindings,
                },
                PredicateMode::Run,
                site,
                catalog,
                visiting,
                out,
            );
        }
    }
    if catalog.tests.contains(&name) {
        for argument in arguments {
            test_parameters(input.child(argument), site, out);
        }
    }
    visiting.pop();
}

impl Infer<'_> {
    /// Types read by casts, with their expression's span, by start.
    fn read_casts_at<'a>(
        module: &crate::ast::Module,
        decisions: &'a Typed,
    ) -> Vec<(Span, &'a Type)> {
        let mut reads: Vec<_> = decisions
            .casts
            .iter()
            .enumerate()
            .flat_map(|(index, cast)| {
                let Some(cast) = cast.as_ref() else {
                    return [None, None];
                };
                let span = module
                    .expressions
                    .get(index)
                    .expect("cast belongs to its declared source")
                    .span;
                match cast.row {
                    crate::typed::CastRow::Read => {
                        [Some((span, &cast.to)), None]
                    }
                    crate::typed::CastRow::Pack => {
                        [Some((span, &cast.from)), Some((span, &cast.to))]
                    }
                    _ => [None, None],
                }
            })
            .flatten()
            .collect();
        reads.sort_by_key(|(span, _)| span.start);
        reads
    }

    /// Checked layouts and actual registered test owners, not source predicates
    /// guessed from a type name. Each snapshot retains its effective home.
    fn predicate_catalog(&self, decisions: &Typed) -> PredicateCatalog {
        let home = self.declared_home.clone().unwrap_or(Origin::This);
        let files = self.file_cache.files.borrow();
        let mut pending = alloc::vec![(decisions, home)];
        pending.extend(files.iter().map(|(stem, file)| {
            (file.typed.as_ref(), Origin::File(stem.clone()))
        }));
        if let Some(frame) = self.frame {
            pending.extend(
                frame
                    .lines()
                    .iter()
                    .enumerate()
                    .map(|(index, line)| (&line.typed, Origin::Line(index))),
            );
        }
        let mut seen = alloc::collections::BTreeSet::new();
        let mut catalog = PredicateCatalog::default();
        while let Some((typed, home)) = pending.pop() {
            if !seen.insert((core::ptr::from_ref(typed) as usize, home.clone()))
            {
                continue;
            }
            for shape in &typed.shapes {
                if let Type::Named { name, .. } = &shape.ty {
                    catalog
                        .shapes
                        .entry(effective_name(&home, name))
                        .or_insert_with(|| (home.clone(), shape.clone()));
                }
            }
            for test in &typed.tests {
                if let Type::Named { name, .. } = &test.owner {
                    catalog.tests.insert(effective_name(&home, name));
                }
            }
            pending.extend(default_edges(typed).into_iter().map(
                |(_, instance)| {
                    let child = if instance.origin == Origin::This {
                        home.clone()
                    } else {
                        instance.origin.clone()
                    };
                    (instance.typed.as_ref(), child)
                },
            ));
            pending.extend(typed.declared.iter().map(|instance| {
                let child = if instance.origin == Origin::This {
                    home.clone()
                } else {
                    instance.origin.clone()
                };
                (instance.typed.as_ref(), child)
            }));
            pending.extend(typed.constructors.iter().map(|source| {
                let child = if source.home == Origin::This {
                    home.clone()
                } else {
                    source.home.clone()
                };
                (source.typed.as_ref(), child)
            }));
        }
        catalog
    }

    fn predicate_reads_at(
        module: &crate::ast::Module,
        resolved: &crate::resolve::Resolved,
        typed: &Typed,
        home: &Origin,
        parameters_home: &Origin,
        catalog: &PredicateCatalog,
    ) -> Vec<PredicateRead> {
        let mut reads = Vec::new();
        let mut collect = |ty: &Type, site, mode| {
            predicate_parameters(
                PredicateInput {
                    ty,
                    home,
                    parameters_home,
                    bindings: &[],
                },
                mode,
                site,
                catalog,
                &mut Vec::new(),
                &mut reads,
            );
        };
        for check in &typed.checks {
            if check.role == crate::typed::plan::CheckRole::CallerReport
                || check.gate
                || check.place_origin != Origin::This
            {
                continue;
            }
            let Some(target) = &check.target else {
                continue;
            };
            // Match gates::entries' producing expression, not a diagnostic span
            // or an imported check's foreign expression index.
            for (index, expression) in module.expressions.iter().enumerate() {
                let id = crate::ast::ExprId(index);
                let Some(actual) = typed.expr(id) else {
                    continue;
                };
                if !check
                    .value
                    .map_or(expression.span == check.place, |value| value == id)
                {
                    continue;
                }
                let mode = if check.path.is_empty()
                    || matches!(
                        meaning(actual),
                        Type::Function { .. } | Type::Var(_)
                    ) {
                    PredicateMode::Entry
                } else {
                    PredicateMode::Run
                };
                collect(target, expression.span, mode);
            }
        }
        for (site, conversion) in &typed.conversions {
            let target = match conversion.mode {
                Mode::Check | Mode::TryCheck => &conversion.to,
                _ => &conversion.parameter,
            };
            collect(
                target,
                Span {
                    start: site.0,
                    end: site.1,
                },
                PredicateMode::Run,
            );
        }
        for (index, pattern) in module.patterns.iter().enumerate() {
            let id = crate::ast::PatternId(index);
            let Some(input) = typed.pattern(id) else {
                continue;
            };
            if matches!(meaning(input), Type::Either(_)) {
                continue;
            }
            let Some(crate::resolve::Target::Type { origin, name }) =
                resolved.pattern(id)
            else {
                continue;
            };
            // named_pattern deliberately lowers this gate with no actual args.
            let owner = Type::named(origin.clone(), name, Vec::new());
            collect(&owner, pattern.span, PredicateMode::Run);
        }
        reads
    }

    /// Actual read associations once per source owner in this hidden pass.
    pub(super) fn source_reads<'b>(
        &'b self,
        decisions: &'b Typed,
    ) -> BTreeMap<ReadKey, SourceReads<'b>> {
        let current_home = self.declared_home.clone().unwrap_or(Origin::This);
        let catalog = self.predicate_catalog(decisions);
        let mut pending = alloc::vec![(
            decisions,
            current_home.clone(),
            current_home.clone(),
            self.resolved
        )];
        let mut result = BTreeMap::new();
        while let Some((typed, home, parameters_home, resolved)) = pending.pop()
        {
            let key = (
                core::ptr::from_ref(typed) as usize,
                home.clone(),
                parameters_home.clone(),
            );
            if result.contains_key(&key) {
                continue;
            }
            let module = if home == current_home {
                self.module
            } else {
                self.owner(&home)
                    .expect("default source owner is available")
            };
            let mut reads = Self::read_casts_at(module, typed);
            reads.extend(Self::member_reads(typed));
            reads.sort_by_key(|(site, _)| site.start);
            let mut predicates = Self::predicate_reads_at(
                module,
                resolved,
                typed,
                &home,
                &parameters_home,
                &catalog,
            );
            predicates.sort_by_key(|read| read.site.start);
            result.insert(
                key,
                SourceReads {
                    ordinary: reads,
                    predicates,
                },
            );
            pending.extend(default_edges(typed).into_iter().map(
                |(_, instance)| {
                    let child_home = if instance.origin == Origin::This {
                        home.clone()
                    } else {
                        instance.origin.clone()
                    };
                    (
                        instance.typed.as_ref(),
                        child_home,
                        parameters_home.clone(),
                        instance.resolved.as_ref(),
                    )
                },
            ));
        }
        result
    }

    /// Actual selected member-node and dispatch-result types, indexed once.
    /// A chain's root is no such read: it selects a type's member or a
    /// constructor statically, and its binding applies no operand.
    fn member_reads(decisions: &Typed) -> Vec<(Span, &Type)> {
        let mut reads = Vec::new();
        for (site, steps) in &decisions.accesses {
            let span = Span {
                start: site.0,
                end: site.1,
            };
            for (index, step) in steps.iter().enumerate() {
                if !matches!(step.selected, Selected::Member { .. }) {
                    continue;
                }
                let ty = if index + 1 == steps.len() {
                    decisions.callee_types.get(site).unwrap_or(&step.callee)
                } else {
                    &step.callee
                };
                // The compiler can read this callable before applying supplies.
                reads.push((span, ty));
                if let Some(bound) = &step.bound {
                    reads.push((span, &step.result));
                    reads
                        .extend(bound.applied.iter().map(|(ty, _)| (span, ty)));
                }
            }
        }
        // A direct dynamic operation passes its actual checked callable to
        // dispatch. A selected row may consume only a prefix of these inputs,
        // leaving the remaining arrows in its protocol result.
        for (site, selected) in &decisions.selected {
            if matches!(selected, Selected::Member { .. }) {
                if let Some(ty) = decisions.callee_types.get(site) {
                    reads.push((
                        Span {
                            start: site.0,
                            end: site.1,
                        },
                        ty,
                    ));
                }
            }
        }
        reads
    }
}
