//! Checker imports for casts and the declarations that supply them.

use super::{check, ty};
use fipe::{
    check as checker, decl::Declarations, lex::lex, parse::parse,
    typed::CastRow,
};

#[path = "casts/automatic.rs"]
mod automatic;
#[path = "casts/claims.rs"]
mod claims;
#[path = "casts/constructors.rs"]
mod constructors;
#[path = "casts/host.rs"]
mod host;
#[path = "casts/marked.rs"]
mod marked;
#[path = "casts/places.rs"]
mod places;
#[path = "casts/resources.rs"]
mod resources;
