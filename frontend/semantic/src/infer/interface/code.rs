//! Projecting a code site: a checked expression, or parsed code with the
//! decisions its probe supplies, under its binders and scope.
use super::{
    invalid,
    projection::nominal,
    projector::Projector,
    syntax::Syntax,
    written::{code_scope, is_written_body},
};
use crate::{
    ast::{self, Entry, ItemKind},
    infer::Infer,
    meter::interface::Error,
    resolve::{self, Origin},
    token::Span,
    typed::{self, contract::SourceExpression, files::FileCache},
    types::{Type, Var},
};
use alloc::{string::String, vec::Vec};

impl<'a> Projector<'a> {
    pub(super) fn checked_code(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        expression: &typed::DeclaredExpression,
    ) -> Result<(), Error> {
        if !self.code_active.insert((home.clone(), expression.value.0)) {
            self.tag(222)?;
            return Ok(());
        }
        let old_locals = core::mem::take(&mut self.locals);
        let old_variables = core::mem::take(&mut self.variables);
        let old_rigids = core::mem::take(&mut self.rigids);
        let source = SourceExpression {
            origin: home.clone(),
            module: self.arena(home)?,
            value: expression.value,
        };
        self.rigids = self.code_binders(&source)?.0;
        for (_, site) in code_scope(module, expression.value).0 {
            let index = self.locals.len();
            self.locals.insert(site, index);
        }
        self.expr(
            Syntax {
                module,
                home,
                resolved: &expression.resolved,
                typed: Some(&expression.typed),
            },
            expression.value,
        )?;
        self.locals = old_locals;
        self.variables = old_variables;
        self.rigids = old_rigids;
        self.code_active.remove(&(home.clone(), expression.value.0));
        Ok(())
    }
    pub(super) fn code_binders(
        &mut self,
        source: &SourceExpression,
    ) -> Result<(Vec<(String, Var)>, usize), Error> {
        if let Some(contract) = self.contexts.iter().rev().find(|contract| {
            contract.body.as_ref().is_some_and(|body| {
                body.origin == source.origin && body.value == source.value
            }) || contract.places.iter().any(|place| {
                place.default.as_ref().is_some_and(|default| {
                    default.origin == source.origin
                        && default.value == source.value
                })
            })
        }) {
            self.meter.work(
                (source.module.types.len() + source.module.entries.len() + 1)
                    as u64,
            )?;
            let empty = ast::Module::default();
            let resolved = self
                .probes
                .resolved(&empty, self.declarations, self.context)
                .map_err(|()| invalid(0, source.module.span))?;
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
            query.capture_contracts = false;
            let binders = query.source_binders(contract);
            if let Some(error) = query.state.errors.first() {
                return Err(invalid(0, error.span));
            }
            return Ok(binders);
        }
        Ok(self.named_binders(source))
    }
    /// The written parameters, numbered in order, of the first named context
    /// whose predicate or field default is this site.
    fn named_binders(
        &self,
        source: &SourceExpression,
    ) -> (Vec<(String, Var)>, usize) {
        for named in &self.named_contexts {
            let relevant = named.predicates.iter().any(|p| p.origin == source.origin && p.value == source.value)
                || named.shape.constructors.iter().flat_map(|c| &c.fields).any(|f| matches!(&f.default, Some(typed::DefaultValue::Declared {origin,value}) if *origin == source.origin && *value == source.value));
            if relevant {
                if let Some(parameters) = self.type_parameters(&named.shape.ty)
                {
                    return (
                        parameters
                            .iter()
                            .enumerate()
                            .map(|(i, p)| {
                                (super::last(&p.name), Var(super::count(i)))
                            })
                            .collect(),
                        parameters.len(),
                    );
                }
            }
        }
        (Vec::new(), 0)
    }
    /// The written parameters of the type item a nominal type names: the
    /// first type item of its module with that last name.
    fn type_parameters(&self, ty: &Type) -> Option<&'a [ast::TypeParameter]> {
        let name = nominal(ty)?;
        let module = self.module(&name.origin)?;
        module.entries.iter().find_map(|entry| match entry {
            Entry::Item(ast::Item {
                kind:
                    ItemKind::Type {
                        name: found,
                        parameters,
                        ..
                    },
                ..
            }) if super::last(found) == name.name => {
                Some(parameters.as_slice())
            }
            _ => None,
        })
    }
    pub(super) fn code(
        &mut self,
        source: &SourceExpression,
    ) -> Result<(), Error> {
        self.modules.insert(source.origin.clone());
        if !self
            .code_active
            .insert((source.origin.clone(), source.value.0))
        {
            self.tag(222)?;
            return Ok(());
        }
        let old_locals = core::mem::take(&mut self.locals);
        let old_variables = core::mem::take(&mut self.variables);
        let old_rigids = core::mem::take(&mut self.rigids);
        let (binders, _) = self.code_binders(source)?;
        self.rigids.clone_from(&binders);
        let (spots, owner) = code_scope(&source.module, source.value);
        self.number_locals(&spots);
        let checked = self
            .checked
            .iter()
            .find(|c| c.origin == source.origin && c.value == source.value)
            .cloned();
        let is_body = is_written_body(&source.module, source.value)
            || self.sources.iter().any(|s| {
                s.body.as_ref().is_some_and(|b| {
                    b.origin == source.origin && b.value == source.value
                })
            });
        if is_body {
            let checked =
                checked.ok_or_else(|| invalid(0, source.module.span))?;
            self.tag(220)?;
            self.expr(
                Syntax {
                    module: &source.module,
                    home: &source.origin,
                    resolved: &checked.resolved,
                    typed: Some(&checked.typed),
                },
                source.value,
            )?;
        } else {
            self.parsed_code(source, &binders, &spots, owner.as_deref())?;
        }
        self.locals = old_locals;
        self.variables = old_variables;
        self.rigids = old_rigids;
        self.code_active
            .remove(&(source.origin.clone(), source.value.0));
        Ok(())
    }
    /// Walks a site that stays parsed: under its own resolution, then again
    /// under the decisions of the checked body that covers it or of its
    /// probe.
    fn parsed_code(
        &mut self,
        source: &SourceExpression,
        binders: &[(String, Var)],
        spots: &[(String, Span)],
        owner: Option<&str>,
    ) -> Result<(), Error> {
        // The source stays parsed. A disposable real checker query supplies
        // decisions without marking a lazy expression consumed or valid.
        self.tag(221)?;
        let resolved = self.resolved_expression(source, spots, owner)?;
        self.expr(
            Syntax {
                module: &source.module,
                home: &source.origin,
                resolved: &resolved,
                typed: None,
            },
            source.value,
        )?;
        let head_default =
            resolve::declared_pattern_scope(&source.module, source.value)
                .is_some();
        let parent =
            head_default.then(|| self.enclosing_body(source)).flatten();
        let probe = if parent.is_some() {
            parent
        } else {
            self.probe(source, spots)?
        };
        self.boolean(probe.is_some())?;
        if let Some(probe) = probe {
            self.locals.clear();
            self.variables.clear();
            self.rigids.clear();
            self.rigids.extend_from_slice(binders);
            if !head_default {
                let (_, count) = self.code_binders(source)?;
                self.variables.extend(
                    (0..count)
                        .map(|i| (Var(super::count(i)), Var(super::count(i)))),
                );
            }
            self.number_locals(spots);
            self.expr(
                Syntax {
                    module: &source.module,
                    home: &source.origin,
                    resolved: &probe.resolved,
                    typed: Some(&probe.typed),
                },
                source.value,
            )?;
        }
        Ok(())
    }
    /// The checked written body whose typing covers this site.
    fn enclosing_body(
        &self,
        source: &SourceExpression,
    ) -> Option<typed::DeclaredExpression> {
        self.checked
            .iter()
            .find(|c| {
                c.origin == source.origin
                    && is_written_body(&source.module, c.value)
                    && c.typed.expr(source.value).is_some()
            })
            .cloned()
    }
    /// Numbers each scope spot as a local, in order.
    fn number_locals(&mut self, spots: &[(String, Span)]) {
        for (_, site) in spots {
            let index = self.locals.len();
            self.locals.insert(*site, index);
        }
    }
}
