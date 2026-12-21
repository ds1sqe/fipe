# Experimental scalar providers

`fipe-ffi` adapts explicitly registered trusted native providers to Fipe's existing
host request/reply boundary. It is optional and does not depend on Standard.
ABI version 2 is an experimental, target-specific C-compatible layout; version 1's
unpublished structured layout is rejected. The repository proof verifies separately
compiled C and Rust providers through the VM on x86_64-unknown-linux-gnu with
Rust 1.98.1 and GCC 16.2.1. Native/LLVM execution, other targets, dynamic loading
and installed author packages remain separate conformance work.

Only `()`, prelude `Integer`, `F64` and `String` arguments/results are supported.
Integer transport is the signed i64 subset; larger Fipe integers fail before the
provider is called, with no truncation. Source I64 lowers to Integer and uses that
same transport; other erased refinements do not acquire new ABI guarantees.
F64 must be finite. Text is length-delimited UTF-8, including embedded NUL; a null
pointer is accepted only for an empty buffer. Opaque types are rejected from the
checked declaration even when their host-chosen runtime value is text or integer.
There are no structured values, declared Result/Err outcomes, resources or async
callbacks in this proof.

The driver registers the declarations, checks/compiles the source, authorizes each
request and its environment, invokes `Provider::call`, and supplies its result to
`Machine::reply`. Reply validation remains necessary. Registration/type checking
never grants authority. Status 0 carries one scalar; status 1 carries a TEXT host
Fault; unknown statuses, missing/duplicate emissions and invalid scalar metadata
are contract errors.

## Checked path

`Provider::bind(&self, &CheckedDeclarations, &[&str])` builds an offer for
each named member of the provider's module. `fipe_ffi::Offer` specializes
`fipe_host_contract::offers::Offer` (also `fipe::admit::Offer`) for the
provider's reply type. Each handler borrows this exact `Provider` and calls
`Provider::handle(&self, &HostCall)`. It ignores the `H` passed to `dispatch`,
so another provider of the same Rust type cannot serve the call.

Each offer records its member's full contract, including ranges and `where`
refinements. Before any run, `Offers::new` checks the member and contract
at the offer's selector against the checked declarations. Reordering
members, changing a module, arity or scalar tag, or even narrowing `Integer`
to `U8` can cause `RunError::InvalidOffer` before any callback. As an
additional safeguard, each handler checks the label, module and scalar tags
before calling C. A mismatch gives `Error::Mismatch`, though the checks in
`Offers::new` make this unreachable.

If a run reaches a member omitted from the offers, admission returns
`MissingMember` before any callback. `bind` itself rejects duplicate names
and names that do not identify exactly one external declaration in the
module. It also rejects a contract that differs from the provider's own
declarations and any generic or non-scalar parameter or result.
The handler's result is `Result<Value, Error>`; the driver answers the call
with it. A reply of the wrong type (`Text` for an `Integer` result) is refused
by the checked path's reply preflight with `RunError::InvalidReply`, leaving
the call waiting; on the legacy path, `Machine::reply` turns it into a Fault.

Use `error.diagnostic()` to show a provider error to a Rust caller.
For example, selecting the same member twice gives
`Error::RepeatedMember(name)` with id `NAT043`. Run
`fipe help error NAT043` or `fipe help error native.repeated-member`
for the explanation. A declaration check keeps its own id. A list
prints one line per declaration error in order. `error.entry()` and
`error.kind()` describe its first cause, or return `None` for an empty list.

When answering the program, use the original text from `Display`, as in
`Reply::Value(result.map_err(|error| error.to_string()))`. In particular,
a provider's own fault message reaches the program unchanged, including
any line endings. The diagnostic shows those line endings as escapes.

Only statically linked code is qualified. The descriptor and its code
stay in the process image while the handlers borrow them. Dynamic loading and
unloading are not qualified. On the legacy path, the driver passes the
result of `Provider::call` to `Machine::reply`.

`Provider::call` refuses resource-marked parameter and result types, including
container types, before invoking the callback. A genuine `Value::Resource` supplied
to an otherwise valid scalar request is rejected too, directly or inside a
container. Supported scalar calls remain allowed when the registered provider
also declares resource types; there is no provider-wide resource gate. The scalar ABI does not
transport resources or define their ownership. The driver must still
authorize the call and validate its reply through `Machine::reply`.

## Native safety contract

The descriptor, its code and metadata buffers remain immutable and valid for the
Provider borrow. All nonempty buffers must designate valid, initialized, aligned
storage within one live allocation, with a length fitting Rust's isize/PTRDIFF_MAX;
metadata checks cannot prove pointer provenance or allocation liveness. Initialize
every FipeValue field, including inactive ones (for C, start with
`FipeValue reply = {0};` then set tag/payload). Padding need not be initialized.
Backing storage for a pointer field is required only when its tag selects it;
inactive pointer fields may be null. Providers validate function labels, argument
counts and tags before accessing arguments.

Inputs, function-name bytes, context and emitter are borrowed only during Call;
retain none of them. Emit exactly once, synchronously on the invoking thread,
without overlap or reentrancy. Emitted Value/text storage remains valid until
emit returns; text is copied then. Never unwind Rust panics or C++ exceptions
across either callback boundary. Provider state must be stateless/safely reentrant
across independent wrappers, or every call sharing mutable state must be
externally serialized. Provider being neither Send nor Sync alone does not protect
state shared by multiple wrappers.

Native providers have process privileges. Fipe budgets cannot bound their time or
memory, and invalid native pointers or aborts cannot be recovered by validation.
The header is [include/fipe.h](include/fipe.h). Explicit selected `.fipi` inputs
and atomic offline reload are available in the [LSP](../../../language-support/lsp/README.md#offline-declaration-file-inputs);
they read declarations without loading providers. Runtime artifact discovery and
CPU/GPU build capability selection remain separate planned work. This crate does
not load libraries or define a resource model or scheduler.

## Repository C/Rust proof

This isolated fixture workspace was verified with Rust 1.98.1 and `cc` (GCC 16.2.1)
on x86_64-unknown-linux-gnu. It requires a C11 compiler accepting the listed GCC-style
flags and refuses cross compilation and unqualified
targets; a missing compiler fails explicitly. From the repository root:

```sh
proof_target="$PWD/tmp/ffi-provider-proof/target"
proof_build="$PWD/tmp/ffi-provider-proof/build"
RUSTC_WRAPPER= cargo +1.98.1 test --manifest-path adaptor/host/ffi/tests/providers/Cargo.toml --test c_rust --locked --offline --target-dir "$proof_target" --config "build.build-dir=\"$proof_build\""
```

The `c_rust` binary runs four tests. They share the `SERIAL` mutex so
only one uses the C call counter at a time. The tests compare ABI sizes,
alignments, field offsets and tags, then exercise C and separately compiled
Rust callbacks through VM requests and replies. They check i64 endpoints,
signed zero, UTF-8 with NUL, empty text, argument order, copying C reply
text before its local buffer is overwritten, located host faults, replies
of another type, ABI differences and duplicate registration. They also
check which provider a handler calls and when a change of declaration
or a driver refusal prevents a callback.

The workspace package tests run neither this separate test project nor
the linked author example below. Normal adapter builds do not compile the
C fixture. These repository fixtures are excluded from the published
adapter package and do not prove a self-contained installed author example.

See the [support policy](../../../Documentation/development.md#compatibility-and-support)
for the Rust 1.98.1 floor and platform qualification status.
The three-OS VM/tooling selection does not expand this experimental target-specific
scalar proof to other targets, resources or native/LLVM execution.

## Linked author example

[examples/linked-provider](examples/linked-provider/README.md) supplies a small C
object and separately compiled Rust crate, selected explicitly by a custom VM host.
The host compares a saved `.fipi` module/source snapshot with the descriptor before
fresh registration, then runs the script through `CheckedMachine` using the
selected provider's offers. It uses the existing public API
and the actual shipped header. Both manifest templates must be copied/materialized
outside this package so Cargo does not exclude the author assets as subpackages.

The example has a serial test of both providers and a command test
of the exit status when the stderr reader closes. The guide also runs
the command once per provider. The source checks on Rust 1.98.1/x86_64 GNU Linux
covered the adapter archive contents, including the Cargo-generated
nested lock. Running with fresh external archive dependencies remains a
separate check. Before publication, select matching source or archive
paths for the exact versions in the templates.
No dynamic loader, resource/native ABI support or expanded target promise follows.
