# Examples

## Run a first script

From the repository root:

```sh
cargo run -p fipe -- run Documentation/examples/hello.fipe
```

The result is `12`. Once installed, use
`fipe run Documentation/examples/hello.fipe` instead.

The [tour](../tour/README.md) walks through complete scripts. The practical
scripts in [dogfood](../dogfood/) include word counting, a calculator, CSV
summation and filesystem reports; each file's opening comment gives its input
and invocation. For example:

```sh
cargo run -p fipe -- run Documentation/dogfood/calc.fipe \
  < Documentation/dogfood/input/sums.txt
```

## Embed in a Rust application

From the repository root:

```sh
cargo run -p fipe --example embed_checked
cargo run -p fipe --example custom_host_checked
cargo run -p fipe --example custom_host_at_call
cargo run -p fipe --example checkpoint
```

[`embed_checked.rs`](../../examples/embed_checked.rs) checks and admits a pure pipeline.
[`custom_host_checked.rs`](../../examples/custom_host_checked.rs) declares
`greet` and handles a refusal when the host omits it. The host then offers
`greet`, dispatches the call and replies. Both examples assert the expected
result. [`custom_host_at_call.rs`](../../examples/custom_host_at_call.rs) runs one
script under the three
[times of the check](../runtime-admission.md#when-host-calls-are-checked).
Replace the literal source with your application's input and handle
syntax/check errors and Faults instead of using `expect`.
[`checkpoint.rs`](../../examples/checkpoint.rs) goes back with checkpoints: it
undoes what a script did to the host's own text buffer, and answers a call that
waits for review in two ways. [Going back](../embedding.md#going-back)
explains it.
The legacy [`embed.rs`](../../examples/embed.rs) and
[`custom_host.rs`](../../examples/custom_host.rs) document the trusted path
without admission or bound dispatch.

## Explore the language

The numbered `.fipe` files in this directory demonstrate syntax and semantics,
including the conformance host. They are checked by the core test suite;
their filesystem paths and host assumptions are fixtures, so they are not
standalone tutorials for the standard host. `geometry.fipe` is the file module
used by `05-modules.fipe`. Consult the [specification](../spec/README.md) for
rules and the [standard host](../../adaptor/host/host/README.md) for real I/O.
