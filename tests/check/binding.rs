//! Shared checker imports for call bindings and their recorded meanings.

use super::{check, ty};
use crate::common::host::host as fixture_host;
use fipe::{decl::Declarations, infer::Reason, typed::Supply};

#[path = "binding/defaults.rs"]
mod defaults;
#[path = "binding/dispatch.rs"]
mod dispatch;
#[path = "binding/generic.rs"]
mod generic;
#[path = "binding/owners.rs"]
mod owners;
#[path = "binding/spots.rs"]
mod spots;
