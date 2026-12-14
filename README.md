# Fipe

**Fipe is an embeddable, typed functional pipeline language.** Write small
programs by composing values and functions; check the whole program before
it runs; let the embedding application decide which effects are available.

Choose a starting point:

| Your task | Start here |
| --- | --- |
| Embed a language with your application's Host | [Embed in Rust](#embed-in-rust) |
| Write or run a script with the standard host | [Try a script](#try-a-script) |
| Find a guide, editor setup or reference | [Documentation index](Documentation/README.md) |

```fipe
[1, 2, 3] | map (n => n * 2) | fold 0 (a b => a + b)
```

This evaluates to `12`. Fipe has type inference, pattern matching, `Maybe`
and `Result`, checked limits, file modules, and a request/reply boundary for
host APIs, including nested namespaces such as `text.open` and `client.open`.
The core Rust crate and its pipeline crates use only `core` and `alloc`,
have no third-party dependencies, and forbid unsafe code. A VM, native backend,
REPL, language server and debug adapter are available as separate packages.

**Status:** `0.2.2` is the latest published release. Pin this version when
combining Fipe packages; language rules and Rust APIs may change. The earlier
`0.1.0` language is different. The [specification](Documentation/spec/README.md)
describes this implementation, with unresolved rules listed in
[open decisions](Documentation/spec/11-open.md).

This checkout is version `0.2.3-dev`, which is not yet published. Documentation
follows its source, including development APIs not yet published. The registry commands below install the published `0.2.2`
baseline; they do not deliver every later API described here. Use a matching
checkout when working with those additions.

See the [compatibility and support policy](Documentation/development.md#compatibility-and-support)
for Rust 1.98.1, selected platform targets, qualification gaps and final `0.2.x`
patch guarantees.

## Try a script

Install the command with Rust and Cargo:

```sh
cargo install fipe-cli --version 0.2.2 --locked
```

`fipe-cli` gets no further version, and from 0.2.3 the command is installed with `cargo install fipe`.

Save the example above as `hello.fipe`, then:

```sh
fipe check hello.fipe
fipe run hello.fipe
fipe repl
```

`check` reports diagnostics without running the script. `run` prints `12`.
In the REPL, submit an entry with a blank line; `:help` lists commands and
`:help map` shows a function's documentation and type.

The [tour](Documentation/tour/README.md) covers scripts, pipes, outcomes,
files and tools. The [CLI reference](client/fipe/README.md) describes arguments,
stdin, exit codes and native builds. The standard host supplies filesystem
and environment operations; applications add other capabilities through
[host declarations](Documentation/api/09-embed.md).

## Embed in Rust

The checked embedding API below is available in `0.2.2`. To use it in
another repository, pin the published crate in `Cargo.toml`.

```toml
[dependencies]
fipe = "=0.2.2"
```

Check a program into an `Executable`, then admit it against the host's
`Profile` before running it:

```rust
//! Check and admit a pure pipeline without binding any host capabilities.
use std::rc::Rc;

use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, Executable, Limits,
        ProducerLimits, Profile, ProfileLimits, RunLimits,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::Value,
};

fn main() {
    let declarations = Declarations::new();
    let code = Executable::check_script(
        "[1, 2, 3] | map (n => n * 2) | fold 0 (a b => a + b)",
        "main",
        vec![],
        &declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .expect("valid script")
    .into_executable()
    .expect("no diagnostics");
    // These declarations have no host members, so the complete profile is empty.
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let profile = Rc::new(
        Profile::<(), Reply>::new(
            checked_declarations,
            vec![],
            ProfileLimits::default(),
        )
        .unwrap(),
    );
    let mut machine = CheckedMachine::new(profile, Some(10_000));
    // Admission refuses unbound reachable calls before any handler can run.
    let outcome = match machine.run(&code, RunLimits::default()) {
        Ok(outcome) => outcome,
        Err(error) => {
            eprintln!("run refused: {error:?}");
            return;
        }
    };
    let Outcome::Done(Ok(value)) = outcome else {
        panic!("the pure program should finish within its budget");
    };
    assert_eq!(value, Value::Int(12));
    println!("{value:?}");
}
```

This is the complete [checked pure example](examples/embed_checked.rs).
Run it or the [checked custom host](examples/custom_host_checked.rs):

```sh
cargo run -p fipe --example embed_checked
cargo run -p fipe --example custom_host_checked
```

The custom host first handles a refusal because `greet` is declared but not
bound, before any handler runs. It then binds a handler to that exact member,
admits the same script and answers calls through `CheckedMachine::dispatch`
and `reply`. The profile is built from the declarations used to check the script;
admission proves reachable host membership and transport before execution.
Handlers remain responsible for grants, service availability and correct replies.

Core, Embed and the Host contract are available from `fipe` alone. An
application Host supplies its own capabilities; the optional Standard
provider is `fipe-host` and its runner is `fipe-host-runner`. The [layer ownership guide](Documentation/architecture.md)
explains the boundaries and dependency direction. VM fuel and admission limits
are logical work bounds, not time or memory limits.

For a driver that already trusts its program and handler routing,
[pure evaluation](examples/embed.rs) and
[a custom host function](examples/custom_host.rs) document the legacy trusted
path: `check` + `compile` + `Machine::run`/`reply`. That path does not prove
host membership or bind calls to handlers before effects.

For scripts that need the standard host, use the [standard runner](runner/host/README.md).
Its `load_checked` loads the script, `fipe_host::Policy` sets its write roots,
and `HostRun::run` proves the run before its first effect.
See the [embedding API](Documentation/api/09-embed.md) for sessions and stepping.

## Choose a package

| Package | Use it for |
| --- | --- |
| `fipe` | Parse, check, compile and evaluate, embed your own host, or install the [`fipe` command](client/fipe/README.md) (feature `cli`, on by default) |
| [`fipe-host-contract`](driver/host-contract/README.md) | Types a host provider builds and receives, without the VM |
| [`fipe-host`](adaptor/host/host/README.md) | Provide filesystem, arguments, environment and output |
| [`fipe-host-runner`](runner/host/README.md) | Load and run scripts on the std host |
| [`fipe-repl-core`](client/repl-core/README.md) / [`fipe-repl`](client/repl/README.md) | Embed a REPL without I/O / use its terminal driver |
| [`fipe-codegen-x64-elf`](backend/codegen-x64-elf/README.md) / [`fipe-native-runtime`](runtime/native/README.md) | Generate x86-64 Linux executables / supply their runtime |
| [`fipe-codegen-llvm`](backend/codegen-llvm/README.md) | Generate LLVM IR and compile it with Clang |
| [`fipe-ffi`](adaptor/host/ffi/README.md) | Experimental scalar-provider adapter; current checkout VM proof only |
| [`fipe-codegen-core`](backend/codegen-core/README.md) | Shared operand layout |
| [`fipe-native`](runtime/native-unit/README.md) | Native unit codec and `fipe-native build` command |
| [`fipe-lsp`](language-support/lsp/README.md) / [`fipe-dap`](language-support/dap/README.md) | Editor language features / debugging |
| [`tree-sitter-fipe`](language-support/tree-sitter/README.md) | Syntax trees and highlighting |

The current checkout's scalar-provider proof covers separately compiled C and Rust
providers on x86-64 Linux; it does not establish resource transport, native/LLVM
provider execution or other-platform support. See the [native library boundary](Documentation/api/10-native-libraries.md)
for the exact contract and remaining work.

Install editor servers with `cargo install fipe-lsp fipe-dap --version
0.2.2 --locked`. [Neovim](language-support/editor/nvim/README.md) and
[Helix](language-support/editor/helix/README.md) setup is included. The language server
needs the declarations of your host for host-specific completion and checks.

## Work on Fipe

From a checkout, try the standard-host script and the two embedding examples:

```sh
cargo run -p fipe -- run Documentation/examples/hello.fipe
cargo run -p fipe --example embed_checked
cargo run -p fipe --example custom_host_checked
```

[Development](Documentation/development.md) owns workspace builds, verification,
CI commands and platform prerequisites. [Agent guidance](Documentation/agents.md)
gives coding agents the language references and validation loop.
[Publishing](Documentation/publishing.md) describes package contents and release
checks. Use the [documentation index](Documentation/README.md) to find the owning
guide or reference before changing a language rule or tool.

## License

Licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE),
at your option.

Run explicit documentation tests with `fipe test FILE`; only exact `fipe test`
fences execute. See [CLI documentation](client/fipe/README.md#explicit-documentation-tests)
for isolation, budgets and opt-in Standard Host policy.
