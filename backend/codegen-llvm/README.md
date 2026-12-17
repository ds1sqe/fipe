# fipe-codegen-llvm

Fipe's LLVM backend: a checked program's MIR as textual LLVM IR,
compiled to an object by `clang` and linked against the native
runtime ([`runtime/native`](../../runtime/native/README.md)). This
[optional backend](../../Documentation/README.md) is the second code
generator beside `fipe-codegen-x64-elf`, in a separate package. It
depends on `fipe-codegen-core`, `fipe-hir` and `fipe-mir` and uses no
unsafe code.

```sh
fipe build FILE -o EXE --runtime libfipe_native_runtime.a --llvm
```

## Shape

The IR has the x86-64 backend's shape, so both observe as the VM does
under the same runtime:

- one function per MIR body, `i32 @body_N(ptr args, ptr caps, ptr
  hidden, ptr out)`, whose frame is an array of opaque 16-byte slots,
  locals then scratch; every operation on a slot is a call to the
  runtime's C exports (`rt_assign`, `rt_call`, `rt_charge`, …), a status
  1 going to the epilogue, which drops the slots;
- a call to a body without witnesses is a direct call; a `Switch` and a
  gate's `Test` are LLVM `switch`es on the runtime's answer;
- `@fipe_main` runs each module's init body once, then the main;
  `@fipe_bodies` holds each body's address, `@fipe_unit` the length
  and bytes the runtime uses to rebuild the program. The runtime
  [checks the fingerprints](../../runtime/native/README.md#native-startup-and-the-host-pipe)
  at startup.

`module(program, unit)` gives the IR. `compile(ir, object)` writes it
to a new directory, runs `clang -c -O2 -fPIC -x ir` and removes the
IR and directory. The directory goes under the object's parent. If
the directory or file path is too long, the build tries `TMPDIR`,
then a shorter path to the parent through `/proc` on Linux.
For `sum.o` the IR file keeps the name `sum.ll` that clang records in
the object. A neighbouring `sum.ll` stays in place. Only an IR name
too long on its own becomes `x.ll`. The compiler is `FIPE_CLANG`, else
`clang-23`.

For a compiler diagnostic, use `fipe help error NAT023` for the
temporary IR file, `NAT024` for running clang or obtaining its result,
or `NAT025` for an unsuccessful status. The Rust error retains the I/O
error or compiler text. Its `diagnostic()` method prints one labelled
line with control characters shown as text.

## Stack

LLVM keeps a body's arguments in callee-saved registers, so its frame
is larger than the x86-64 backend's (264 bytes against 232 for a body
of twelve slots): a recursion a million calls deep overflows the
default 256 MiB stack that the x86-64 object just fits in. Overflow is
a resource limit outside the observation
([native](../codegen-x64-elf/README.md) §Running); raise `FIPE_STACK` or bound
the run with `FIPE_BUDGET`.

## Checks

```sh
cargo fmt --check
cargo test --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings \
  -D clippy::all -D clippy::pedantic -D clippy::nursery
RUSTDOCFLAGS="-D warnings" cargo doc --locked --offline --no-deps
(cd ../codegen-x64-elf && FIPE_BACKEND=llvm cargo test --locked --offline \
  --test equivalence)
```

The last runs the native backend's whole equivalence suite on LLVM
objects: the first milestone and its budget cuts, each example against
its trace fixture, every drift fixture, gates and a recursion without
end, each equal to the VM in value or Fault, host calls, output and
units charged.

See the [support policy](../../Documentation/development.md#compatibility-and-support)
for the Rust 1.98.1 floor and platform qualification status.
Executable support is x86_64-unknown-linux-gnu only. Match compiler, generated
artifacts and runtime to the exact Fipe version; this policy does not imply a
mechanical mismatched-version rejection guard.


Native commands, including `--llvm`, check the source program before
emission. Under a marked header, the checker must assess the program's
transport: ordinary, data the std host's data members answer, or carried,
whose resources sit at closed positions; LLVM accepts the same programs as
the x64 backend. An open Host result or function-typed input produces a
located refusal. Lowering, object output, listings, LLVM and
source reconstruction check the same condition. Startup checks before opening
the Host, reading input or calling generated code. The raw MIR APIs, including
`Unit::new` and `Unit::compile`, retain the whole-header refusal.
