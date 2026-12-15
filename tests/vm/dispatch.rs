//! Member dispatch on the machine, including host calls and defaults.
use super::run::{session, shown};
use super::{check, lex, parse, run, Declarations, Machine, Outcome, Value};

#[path = "dispatch/bound_members.rs"]
mod bound_members;
#[path = "dispatch/declared_calls.rs"]
mod declared_calls;
#[path = "dispatch/default_bindings.rs"]
mod default_bindings;
#[path = "dispatch/default_snapshots.rs"]
mod default_snapshots;
#[path = "dispatch/fields.rs"]
mod fields;
#[path = "dispatch/file_defaults.rs"]
mod file_defaults;
#[path = "dispatch/host_defaults.rs"]
mod host_defaults;
#[path = "dispatch/inherited_predicates.rs"]
mod inherited_predicates;
#[path = "dispatch/packed.rs"]
mod packed;
#[path = "dispatch/prelude.rs"]
mod prelude;
#[path = "dispatch/receiver_adapters.rs"]
mod receiver_adapters;
#[path = "dispatch/reentry.rs"]
mod reentry;
#[path = "dispatch/written_members.rs"]
mod written_members;
