# fipe-host-contract

The crate provides the host provider types `fipe_host_contract::profile::{Entry, Profile, Invocation, CallId, Dispatched, Transport}`, re-exports `fipe_host_contract::{Interface, ProviderMember}`, and holds the standard effect declarations at `fipe_host_contract::declarations::{time,io,env}::DECLARATIONS`.
`fipe-library` re-exports these constants at `fipe_library::library::{time,io,env}::DECLARATIONS`.
`fipe-admit` depends on this crate and re-exports the six provider types at `fipe::admit`.
This crate depends only on `fipe-base`, `fipe-hir`, `fipe-value` and `fipe-semantic`.

## Design note

A provider starts with the checked declarations (`Interface`). One offer
(`Entry`) binds a handler to a declared provider member (`ProviderMember`).
A `Profile` collects everything one host offers. It accepts an
entry only if its interface has the same provider member at that selector
with the same declared contract.

On each call, the handler receives mutable access to the host and an
`Invocation` with the arguments and result type for that call.
`CallId` identifies the call, and `Dispatched` pairs the reply with that
identity. The entry's `Transport` specifies the kind of reply it can carry.
The standard effect declarations live in `declarations`, at
`time::DECLARATIONS`, `io::DECLARATIONS` and `env::DECLARATIONS`. The
machine, admission, the checker and the file store live outside this crate.

A foreign function fits as one more offer, an `Entry` whose handler calls
native code. The checker checks the call against its declaration, and the
program reaches it through `mir::Callee::Host`. Before the run, admission
proves that the host offers the required member. When the call is made,
the host decides whether to grant it. For scalar C functions, `fipe-ffi`
already builds entries whose handlers invoke a C ABI callback. A wider ABI
would add a variant to `Transport`, which is `#[non_exhaustive]`.

An assembly block would fit the same way. The provider would bind an
offer to its declaration and run the block inside the handler. The
program would call the declared member using the existing host call form.

Native code can call back into fipe through the host. The host can use
`CheckedMachine::retain_result` to keep the latest successful result.
If that result is callable, `run_root` uses `begin_root` to check it
against the current profile, then runs it to the next host request or
terminal result.

The offer form needs no change to MIR or the backends. The VM stops with
`Request::Call`, and the checked machine dispatches it to the profile's
entry. The native runtime uses `begin_external` to admit the program and
`dispatch_external` to invoke the admitted handler. A later direct native
call that skipped the round trip through the host would need a new
`Callee` variant. That would change a published type because callers can
match `Callee` exhaustively.

The target for writing a host function (not built) is one Rust function
attached to its declaration. A provider would either write the declaration
in fipe and check it against the Rust signature, or derive it from that
signature. A mismatch would be an error at build or load time. The
function itself would decide whether to grant each call when it runs.
