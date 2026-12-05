# fipe-host-contract

The host provider types are `fipe_host_contract::profile::{Entry, Profile, Invocation, CallId, Dispatched, Transport}`, and the crate re-exports `fipe_host_contract::{Interface, ProviderMember}`.
`fipe-admit` depends on this crate and re-exports the six provider types at `fipe::admit`.
This crate depends only on `fipe-base`, `fipe-hir`, `fipe-value` and `fipe-semantic`.
