# fipe-host-contract

`fipe_host_contract::offers` defines `Offer`, `Offers`, `HostCall`, `CallId`,
`Dispatched` and `Transport`. The crate re-exports `CheckedDeclaration` and
`CheckedDeclarations` at its root. `fipe-admit` makes the six types from
`offers` available through `fipe::admit`. The standard effect declarations at
`fipe_host_contract::declarations::{time,io,env}::DECLARATIONS` are also
available at `fipe_library::library::{time,io,env}::DECLARATIONS`.
This crate depends only on `fipe-base`, `fipe-hir`, `fipe-value` and `fipe-semantic`.

## Design note

Start with `CheckedDeclarations` and select a `CheckedDeclaration` for each
operation the host implements. An `Offer` pairs that declaration with a
handler and a `Transport` that specifies what the reply can carry.
`Offers` collects everything one host offers. It accepts each offer only
when its selector identifies the same member with the same contract in the
checked declarations.

On each call, the handler receives mutable access to the host and a
`HostCall` with the arguments and result type. `CallId` identifies the call,
and `Dispatched` pairs the reply with that identity.

The standard effect declarations live in `declarations`, at
`time::DECLARATIONS`, `io::DECLARATIONS` and `env::DECLARATIONS`. The
machine, admission, the checker and the file store live outside this crate.

To offer a foreign function, supply a handler that calls native code.
The checker checks the call against its declaration, and the
program reaches it through `mir::Callee::Host`. Before the run, admission
proves that the host offers the required member. When the call is made,
the host decides whether to grant it. For scalar C functions, `fipe-ffi`
already builds offers whose handlers invoke a C ABI callback. A wider ABI
would add a variant to `Transport`, which is `#[non_exhaustive]`.

An assembly block would fit the same way. The provider would supply
a handler that runs the block for the declared operation. The
program would call the declared member using the existing host call form.

Native code can call back into fipe through the host. The host can use
`CheckedMachine::retain_result` to keep the latest successful result.
If that result is callable, `run_root` uses `begin_root` to check it
against the current offers, then runs it to the next host request or
terminal result.

The offer form needs no change to MIR or the backends. The VM stops with
`Request::Call`, and the checked machine dispatches the call to the
admitted handler. The native runtime uses `begin_external` to admit the program and
`dispatch_external` to invoke the admitted handler. A later direct native
call that skipped the round trip through the host would need a new
`Callee` variant. That would change a published type because callers can
match `Callee` exhaustively.

The target for writing a host function (not built) is one Rust function
attached to its declaration. A provider would either write the declaration
in fipe and check it against the Rust signature, or derive it from that
signature. A mismatch would be an error at build or load time. The
function itself would decide whether to grant each call when it runs.
