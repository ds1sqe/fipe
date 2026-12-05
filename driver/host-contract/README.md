# fipe-host-contract

The crate provides the host provider types `fipe_host_contract::profile::{Entry, Profile, Invocation, CallId, Dispatched, Transport}`, re-exports `fipe_host_contract::{Interface, ProviderMember}`, and holds the standard effect declarations at `fipe_host_contract::declarations::{time,io,env}::DECLARATIONS`.
`fipe-library` re-exports these constants at `fipe_library::library::{time,io,env}::DECLARATIONS`.
`fipe-admit` depends on this crate and re-exports the six provider types at `fipe::admit`.
This crate depends only on `fipe-base`, `fipe-hir`, `fipe-value` and `fipe-semantic`.
