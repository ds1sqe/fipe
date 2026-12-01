use crate::{
    ast::ExprId,
    resolve::Origin,
    token::Span,
    types::{Scheme, Type},
};
use alloc::{string::String, vec::Vec};

/// A lexical binding's scheme; a session's frame keeps its accepted
/// lines' bindings in this form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Local {
    pub(crate) owner: Option<Type>,
    pub(crate) scheme: Scheme,
    /// The spot list of a binding whose value is an arm list.
    pub(crate) heads: Option<Vec<Head>>,
}

/// One head position of an arm list: its name, and whether it defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub(crate) name: Option<String>,
    pub(crate) default: bool,
    pub(crate) value: Option<ExprId>,
    pub(crate) site: Span,
}
crate::codec::codec_struct!(Head {
    name,
    default,
    value,
    site
});

impl Head {
    /// Only the authenticated transfer snapshot may copy this checked head.
    /// This preserves source evidence; it grants no construction or run permit.
    pub(crate) fn transfer_copy(
        &self,
        meter: &mut crate::meter::transfer::TransferMeter,
    ) -> Result<Self, crate::meter::transfer::TransferError> {
        use crate::meter::transfer::TransferBound;
        meter.node()?;
        meter.add(
            TransferBound::Bytes,
            19 + usize::from(self.value.is_some()) * 8,
        )?;
        Ok(Self {
            name: self
                .name
                .as_deref()
                .map(|name| meter.text(name))
                .transpose()?,
            default: self.default,
            value: self.value,
            site: self.site,
        })
    }
}

/// What fills a spot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpotSupply {
    Expr(ExprId),
    Collected(Vec<ExprId>),
    Default(crate::typed::known::Known),
    /// A bare Bool flag.
    True(Span),
    /// A value typed already: the pipe's input or a dot's head.
    Typed(Type, Span),
    /// A spot left to its declared default, in the callee's home: what
    /// the default's expression says, read with the spots before it.
    Declared(Origin, ExprId),
}

#[cfg(test)]
mod transfer_head_tests;
