//! Metered copies and iterative teardown of resolved targets.
use super::{Alias, Definition, Export, Import, Reference, Resolved, Target};
use crate::{
    decl::origin::origin,
    meter::transfer::{TransferBound, TransferError, TransferMeter},
    token::Span,
};
use alloc::{boxed::Box, string::String, vec::Vec};

impl Resolved {
    /// Only the authenticated transfer snapshot may copy these checked arenas.
    /// This copies original resolution; it does not resolve new source or mint
    /// checked authority from caller-supplied fields.
    #[doc(hidden)]
    pub fn transfer_copy(
        &self,
        meter: &mut crate::meter::transfer::TransferMeter,
    ) -> Result<Self, crate::meter::transfer::TransferError> {
        meter.node()?;
        meter.add(TransferBound::Bytes, 1)?;
        let mut staged = TransferResolution(Some(Self {
            context_owner: self
                .context_owner
                .as_deref()
                .map(|name| meter.text(name))
                .transpose()?,
            documentation_links: Vec::new(),
            references: Vec::new(),
            expressions: Targets(Vec::new()),
            patterns: Targets(Vec::new()),
            types: Targets(Vec::new()),
            exports: Vec::new(),
            imports: Vec::new(),
            definitions: Vec::new(),
        }));
        let copied = staged.0.as_mut().expect("staged resolution");
        self.copy_arenas(copied, meter)?;
        self.copy_references(copied, meter)?;
        self.copy_exports(copied, meter)?;
        self.copy_imports(copied, meter)?;
        self.copy_definitions(copied, meter)?;
        Ok(staged.0.take().expect("staged resolution"))
    }

    fn copy_arenas(
        &self,
        copied: &mut Self,
        meter: &mut TransferMeter,
    ) -> Result<(), TransferError> {
        for (source, target) in [
            (&self.expressions.0, &mut copied.expressions.0),
            (&self.patterns.0, &mut copied.patterns.0),
            (&self.types.0, &mut copied.types.0),
        ] {
            meter.payload::<Option<Target>>(source.len())?;
            meter.add(TransferBound::Bytes, 8)?;
            meter.grow(target, source.len())?;
            for entry in source {
                meter.work(1)?;
                meter.add(TransferBound::Bytes, 1)?;
                target.push(
                    entry
                        .as_ref()
                        .map(|target| transfer_target(target, meter))
                        .transpose()?,
                );
            }
        }
        Ok(())
    }

    fn copy_references(
        &self,
        copied: &mut Self,
        meter: &mut TransferMeter,
    ) -> Result<(), TransferError> {
        meter.payload::<Reference>(self.references.len())?;
        meter.grow(&mut copied.references, self.references.len())?;
        for reference in &self.references {
            meter.node()?;
            meter.add(TransferBound::Bytes, 17)?;
            copied.references.push(Reference {
                span: reference.span,
                target: transfer_target(&reference.target, meter)?,
                alias: reference
                    .alias
                    .as_ref()
                    .map(|alias| {
                        meter.add(TransferBound::Bytes, 16)?;
                        Ok::<_, crate::meter::transfer::TransferError>(Alias {
                            origin: origin(meter, &alias.origin)?,
                            site: alias.site,
                        })
                    })
                    .transpose()?,
            });
        }
        Ok(())
    }

    fn copy_exports(
        &self,
        copied: &mut Self,
        meter: &mut TransferMeter,
    ) -> Result<(), TransferError> {
        meter.payload::<Export>(self.exports.len())?;
        meter.grow(&mut copied.exports, self.exports.len())?;
        for export in &self.exports {
            meter.node()?;
            meter.add(TransferBound::Bytes, 16)?;
            copied.exports.push(Export {
                name: meter.text(&export.name)?,
                target: transfer_target(&export.target, meter)?,
                span: export.span,
            });
        }
        Ok(())
    }

    fn copy_imports(
        &self,
        copied: &mut Self,
        meter: &mut TransferMeter,
    ) -> Result<(), TransferError> {
        meter.payload::<Import>(self.imports.len())?;
        meter.grow(&mut copied.imports, self.imports.len())?;
        for import in &self.imports {
            meter.node()?;
            meter.add(
                TransferBound::Bytes,
                34 + usize::from(import.name_span.is_some()) * 16
                    + usize::from(import.alias_span.is_some()) * 16,
            )?;
            let mut spans = Vec::new();
            meter.payload::<Span>(import.module_spans.len())?;
            meter.grow(&mut spans, import.module_spans.len())?;
            for span in &import.module_spans {
                meter.work(1)?;
                meter.add(TransferBound::Bytes, 16)?;
                spans.push(*span);
            }
            copied.imports.push(Import {
                root: origin(meter, &import.root)?,
                module: origin(meter, &import.module)?,
                module_span: import.module_span,
                module_spans: spans,
                name_span: import.name_span,
                alias_span: import.alias_span,
                targets: Vec::new(),
            });
            let targets =
                &mut copied.imports.last_mut().expect("copied import").targets;
            meter.payload::<Target>(import.targets.len())?;
            meter.grow(targets, import.targets.len())?;
            for target in &import.targets {
                targets.push(transfer_target(target, meter)?);
            }
        }
        Ok(())
    }

    fn copy_definitions(
        &self,
        copied: &mut Self,
        meter: &mut TransferMeter,
    ) -> Result<(), TransferError> {
        meter.payload::<Definition>(self.definitions.len())?;
        meter.grow(&mut copied.definitions, self.definitions.len())?;
        for definition in &self.definitions {
            meter.node()?;
            meter.add(TransferBound::Bytes, 17)?;
            copied.definitions.push(Definition {
                name: meter.text(&definition.name)?,
                ty: definition.ty,
                target: transfer_target(&definition.target, meter)?,
                site: definition.site,
            });
        }
        Ok(())
    }

    /// Release only a private copied product, including the non-arena target
    /// chains which otherwise have an ordinary recursive field destructor.
    #[doc(hidden)]
    pub fn transfer_release(mut self) {
        for link in &mut self.documentation_links {
            if let Some(target) = link.target.take() {
                drain_target(target);
            }
        }
        for reference in &mut self.references {
            drain_target(core::mem::replace(
                &mut reference.target,
                Target::Word,
            ));
        }
        for export in &mut self.exports {
            drain_target(core::mem::replace(&mut export.target, Target::Word));
        }
        for import in &mut self.imports {
            for target in import.targets.drain(..) {
                drain_target(target);
            }
        }
    }
}

struct TransferResolution(Option<Resolved>);
impl Drop for TransferResolution {
    fn drop(&mut self) {
        if let Some(resolved) = self.0.take() {
            resolved.transfer_release();
        }
    }
}

struct TransferTarget(Option<Target>);
impl Drop for TransferTarget {
    fn drop(&mut self) {
        if let Some(target) = self.0.take() {
            drain_target(target);
        }
    }
}

fn transfer_target(
    source: &Target,
    meter: &mut crate::meter::transfer::TransferMeter,
) -> Result<Target, crate::meter::transfer::TransferError> {
    use crate::meter::transfer::{TransferBound, TransferError};
    let mut source = source;
    let mut chain = Vec::new();
    loop {
        meter.node()?;
        meter.depth(chain.len().checked_add(1).ok_or_else(|| {
            TransferError::LimitExceeded {
                bound: TransferBound::Depth,
                at: crate::meter::Locator::default(),
            }
        })?)?;
        meter.add(TransferBound::Bytes, 1)?;
        let next = match source {
            Target::Members { head, .. } => head,
            Target::TypeMember { ty, .. } => ty,
            _ => break,
        };
        meter.grow(&mut chain, 1)?;
        chain.push(source);
        source = next;
    }
    let mut copied = TransferTarget(Some(match source {
        Target::Local { site } => {
            meter.add(TransferBound::Bytes, 16)?;
            Target::Local { site: *site }
        }
        Target::Value { origin, name } => Target::Value {
            origin: self::origin(meter, origin)?,
            name: meter.text(name)?,
        },
        Target::Type { origin, name } => Target::Type {
            origin: self::origin(meter, origin)?,
            name: meter.text(name)?,
        },
        Target::Constructor { origin, ty, name } => Target::Constructor {
            origin: self::origin(meter, origin)?,
            ty: meter.text(ty)?,
            name: meter.text(name)?,
        },
        Target::Module(origin) => Target::Module(self::origin(meter, origin)?),
        Target::Variable(name) => Target::Variable(meter.text(name)?),
        Target::Word => Target::Word,
        Target::SelfType => Target::SelfType,
        Target::Members { .. } | Target::TypeMember { .. } => {
            unreachable!("chain stopped at leaf")
        }
    }));
    while let Some(parent) = chain.pop() {
        meter.payload::<Target>(1)?;
        meter.allocation::<Target>(1)?;
        let target = match parent {
            Target::Members { members, .. } => {
                let mut names = Vec::new();
                meter.payload::<String>(members.len())?;
                meter.add(TransferBound::Bytes, 8)?;
                meter.grow(&mut names, members.len())?;
                for member in members {
                    names.push(meter.text(member)?);
                }
                Target::Members {
                    head: Box::new(copied.0.take().expect("child")),
                    members: names,
                }
            }
            Target::TypeMember { member, .. } => Target::TypeMember {
                member: meter.text(member)?,
                ty: Box::new(copied.0.take().expect("child")),
            },
            _ => unreachable!("chain contains links"),
        };
        copied.0 = Some(target);
    }
    Ok(copied.0.take().expect("copied target"))
}

/// The resolved node arenas: the private owner of node targets.
///
/// `Resolved` keeps no `Drop`, so its public fields can still be moved
/// out; this storage drains its member chains iteratively instead.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Targets(pub(super) Vec<Option<Target>>);
// A copied resolution keeps no documentation links; see `transfer_copy`.
crate::codec::codec_struct!(Resolved {
    context_owner,
    references,
    expressions,
    patterns,
    types,
    exports,
    imports,
    definitions;
    documentation_links
});
crate::codec::codec_struct!(Targets { 0 });
crate::codec::codec_struct!(Alias { origin, site });
crate::codec::codec_struct!(Reference {
    span,
    target,
    alias
});
crate::codec::codec_struct!(Export { name, target, span });
crate::codec::codec_struct!(Import {
    root,
    module,
    module_span,
    module_spans,
    name_span,
    alias_span,
    targets
});
crate::codec::codec_struct!(Definition {
    name,
    ty,
    target,
    site
});
crate::codec::codec_enum!(Target {
    Local { site },
    Value { origin, name },
    Constructor { origin, ty, name },
    Type { origin, name },
    Module(a),
    Variable(a),
    SelfType,
    Members { head, members },
    TypeMember { ty, member },
    Word,
});
impl core::ops::Deref for Targets {
    type Target = Vec<Option<Target>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl core::ops::DerefMut for Targets {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl core::fmt::Debug for Targets {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&self.0, f)
    }
}
impl Drop for Targets {
    fn drop(&mut self) {
        for target in self.0.drain(..).flatten() {
            drain_target(target);
        }
    }
}
fn drain_target(mut target: Target) {
    loop {
        target = match target {
            Target::Members { head, .. } => *head,
            Target::TypeMember { ty, .. } => *ty,
            _ => break,
        };
    }
}
