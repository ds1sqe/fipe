# fipe-native-runtime

The runtime linked by Fipe's native and LLVM backends on x86-64 Linux.
It supplies the `rt_*` operations and uses `fipe-host` for filesystem,
arguments, environment and output.

From the Fipe workspace:

```sh
cargo build -p fipe-native-runtime --release --locked
fipe build hello.fipe -o hello --runtime target/release/libfipe_native_runtime.a
```

This is a library package, not a command installed by `cargo install`.
To build the archive in another Cargo project, depend on the exact same
version of `fipe-native-runtime` as the compiler, and run:

```sh
cargo rustc -p fipe-native-runtime --release --lib --crate-type staticlib -- -C panic=abort
```

Cargo places the archive at `target/release/libfipe_native_runtime.a` by
default. Pass its path with `--runtime`. Set `panic = "abort"` in the
consuming project's release profile. The Fipe workspace sets this in
release only. Development builds unwind by default. See the separate
[Linux REPL instructions](../../Documentation/development.md#platform-checks)
for its development build override.

Native formats must match the compiler version. Rust APIs are experimental
during the prerelease. Final `0.2.x` patch compatibility follows the
support policy below.

See the [support policy](../../Documentation/development.md#compatibility-and-support)
for the Rust 1.98.1 floor and platform qualification status.
Executable support is x86_64-unknown-linux-gnu only. Match compiler, generated
artifacts and runtime to the exact Fipe version; this policy does not imply a
mechanical mismatched-version rejection guard.

## Native startup and the host pipe

Startup checks the stored program or envelope fingerprint before
opening the host. An envelope includes source text, even comments.
For an in-process run, the runtime also compares the admitted and
rebuilt program fingerprints after admission. Either disagreement
gives `NAT014` and status 2. Neither comparison reads the generated
machine code.

The builder checks the program before emission. When the host declares
resources, the route can use ordinary values, data supplied by supported
host members or resources at closed positions. An open resource position
can prevent native output. Raw MIR, `Unit::new` and `Unit::compile` refuse
the entire header when it declares resources. A checked executable can
run with resources such as an `Instant` from the admitted in-process host.
The runtime accounts for their use at the full price.

The pipe refuses a program that requires that route before sending any
frame. It cannot carry a resource value, including one inside a container
or function. Use exactly the same Fipe revision for the compiler, runtime
and pipe reader. A `Done` frame carries no version. A different revision
may read it as another fault without detecting the difference.

A pipe read, write or codec error ends the exchange with the first
diagnostic and status 2. The runtime attempts no later frame. A complete
reply with a host error string gives a `RUN008` fault and a `Done` frame
with that exact text, then status 1.

Under the Standard Host, earlier main output is flushed before the next request
has an effect, and request output is flushed before generated code continues.
A write/flush error stops execution with a Host Fault; earlier effects remain.
Final output failure cannot return success (exit1); existing execution Faults
remain failures and pre-run input refusal keeps exit2. Standard poisons the whole
writer pair after its first error, discards unwritten/unattempted tails and never
replays an accepted prefix. No byte delivery/recovery or effect rollback is
promised. The host pipe continues to reject genuine resource values.
