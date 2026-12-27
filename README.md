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

Pin all Fipe packages to the same version. Language rules and Rust APIs
may change. The earlier `0.1.0` language is different. The
[specification](Documentation/spec/README.md) describes this implementation,
with unresolved rules listed in
[open decisions](Documentation/spec/11-open.md).

See the [compatibility and support policy](Documentation/development.md#compatibility-and-support)
for Rust 1.98.1, selected platform targets, qualification gaps and final `0.2.x`
patch guarantees.

## Try a script

Install the command with Rust and Cargo:

```sh
cargo install fipe --version 0.2.8-dev --locked
```

Starting with 0.2.3, the `fipe` package provides the command and
`fipe-cli` gets no further version.

Save the example above as `hello.fipe`, then:

```sh
fipe check hello.fipe
fipe run hello.fipe
fipe repl
```

`check` reports diagnostics without running the script. `run` prints `12`.

Every error the tools print has a catalogue ID and a dotted code, except
a script's own `Err` value: `fipe run` prints its text without an ID and
exits 1, so `Err "boom"` prints `boom`. For a file `type.fipe` that
holds `x: Integer = True`, `fipe check type.fipe` prints this line to
standard error and exits 1:

```text
type.fipe:1:14: error[TYP004] type.mismatch: expected Integer, found Bool
```

The line reads `path:line:column: error[ID] code: detail`. Pass the ID or
the code to `fipe help error` for the kind, why and fix, for example
`fipe help error TYP004` or `fipe help error type.mismatch`. Without a key
it lists the 17 families. The language server sends the same code and puts
the ID in `data.id` of each diagnostic
([editor servers](language-support/lsp/README.md)). The
[CLI reference](client/fipe/README.md#explain-a-diagnostic) has the details.

`fipe interface --package NAME --export PATH... -o FILE` writes the `.fipei`
interface file of a profile's library, and `fipe interface --check FILE
--package NAME --revision N` checks one against it. It covers the libraries a
profile holds, not a program's own files; `fipe interface --show FILE` prints
a `.fipei` file as plain text
([CLI reference](client/fipe/README.md#write-and-check-an-interface-file)).
No tool yet reads a `.fipei` to check a program. A Rust host that holds the
sources can load them with their file through `fipe_library::prepare_paired`
([embedding](Documentation/embedding.md#prepare-supplied-source-modules)).

A module may be named `main`. The entry of a program is the file or text the
caller hands over, whatever its name: with `main.fipe` holding
`pub double: Integer -> Integer = n => n * 2` and `entry.fipe` holding
`use main` and `main.double 21`, `fipe run entry.fipe` prints `42`
([specification](Documentation/spec/09-host.md#the-entry)).

A script can compute with the values of its other files: with `helper.fipe`
holding `pub n: Integer = 3` and `entry.fipe` holding `use helper` and
`helper.n + 1`, `fipe run entry.fipe` prints `4`. Version 0.2.5 passed
`fipe check` here and then refused the run with ADM019.

`fipe run` with `--host-profile standard` or `none` now keeps a script's check
in the compilation cache, as it did without a profile, and no longer checks
each source of a built-in library by itself. Running `1 + 1` with `standard`
takes 2,583 million instructions the first time and 238 million after that,
where 0.2.6 took over 7,600 million each time; with `none` it takes 2,214 and
193 million, where 0.2.6 took over 7,200 million. A check of 20 levels of
nested records and one `impl` takes 74 million instructions in place of 18,791
million.

Some messages change. An error in a nested type was printed again and again,
513 times at 9 levels, and is now printed a few times. A second line at an
unrelated place can now be missing, and a line at the start of the script can be
new, where it uses a value of another file whose type has too many arguments. A
wrong type in a host's module may be reported only once the script's other
errors are corrected. A module type whose field gives a type too many arguments,
as in `Maybe<Integer, Bool>`, is now reported where the check could stop with
the internal message "checked nominal arity".

No limit bounds the time of a check, so whoever takes scripts from others needs
a time limit on the process. The time still doubles with each member of one
type when the members call each other in circles, and with each level of
records that have two fields of the next type and a default for every field.

In the REPL, submit an entry with a blank line; `:help` lists commands and
`:help map` shows a function's documentation and type.

The [tour](Documentation/tour/README.md) covers scripts, pipes, outcomes,
files and tools. The [CLI reference](client/fipe/README.md) describes arguments,
stdin, exit codes and native builds. The standard host supplies filesystem
and environment operations; applications add other capabilities through
[host declarations](Documentation/api/09-embed.md). The check of host
declarations and the editor's `.fipi` files are called declarations; the
language server setting is `declarations`, and a request that still sends the
earlier key `interfaces` is refused with CLI137, which names `declarations`
([editor servers](language-support/lsp/README.md)).

## Embed in Rust

To use the checked embedding API in another repository, pin `fipe`
in `Cargo.toml`.

```toml
[dependencies]
fipe = "=0.2.8-dev"
```

Check a program into an `Executable`. Before running it, admit it against
the host's `Offers`.

```rust
//! Check and admit a pure pipeline that makes no host calls.
use std::rc::Rc;

use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, Executable, Limits, OfferLimits,
        Offers, ProducerLimits, RunLimits,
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
    // The host declares no operations, so it supplies no offers.
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let offers = Rc::new(
        Offers::<(), Reply>::new(
            checked_declarations,
            vec![],
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let mut machine = CheckedMachine::new(offers, Some(10_000));
    // Admission refuses unbound reachable calls before any handler can run.
    let outcome = match machine.run(&code, RunLimits::default()) {
        Ok(outcome) => outcome,
        Err(error) => {
            eprintln!("run refused: {}", error.diagnostic());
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

A run may need offers for host members that it does not call. When it shows,
compares or measures a value at a place such as `x: Show`, the row that runs is
known only then, so the members that any row of `show` calls must be offered.
A function of another file that a script lists, returns or passes on needs its
members too. Version 0.2.5 accepted some of these runs and stopped them at the
call with `InvalidContract`; now they get `MissingMember` before the start.
A run that 0.2.5 completed without such an offer is now refused too.
`fipe run` offers every member of its profile
([runtime admission](Documentation/runtime-admission.md#what-admission-guarantees)).

A host now chooses when the host calls of a run are checked: before each run,
as before; once, with `Executable::admit`, after which `Admitted::start` makes
each new machine with no further proof; or at each call, on a machine made by
`CheckedMachine::new(offers, fuel).at_call()`, where a call with no offer is
refused only when the run makes it, maybe after earlier calls were served
([when host calls are checked](Documentation/runtime-admission.md#when-host-calls-are-checked)).
`Scripts` checks many scripts against one host's declarations and shares the
work that is the same for them. `Scripts::with_store`, and
`Scripts::with_prepared_store` over a prepared library, also keep the checks in
a store for the next start
([embedding API](Documentation/api/09-embed.md#guarded-runs)).

Only the host should be able to write into a store. An entry's checksum finds
an accidental change and does not tell who wrote it, so whoever else writes
there can make a program run that no check has seen. `fipe run` does not use a
directory that another user can write into, and refuses a script's writes
there; a host with its own handlers has to see to both. A build that replaces
single fipe crates with `[patch.crates-io]` needs a directory of its own.

A NaN or an infinity in an input or a reply is now refused; versions 0.2.5 and
0.2.6 took it. The unchecked `Machine` still takes one in some places: in a value
that a function holds and, where a resource type is declared, in a packed value.

One charge is lower than in 0.2.6: finding an offer costs less where there are
many.

Some values are still not compared, as in 0.2.5 and 0.2.6. At a type such as
`Show`, and at a type parameter, a host can hand in a packed value whose content
is not of the type it states, or a record of its own module with fields of other
types. A run can then call a host member with a `String` where `Integer` is
declared, or stop with an internal error message. A function that a host puts
together by hand can carry such a value too.

A value at a type such as `Show` belongs to the script that made it. A host that
hands values from one script to another should have both declare a type of plain
data in place of `Show`, for example `String` or `Vec<Integer>`; a record, a
`Maybe` or a union can be refused there also at its declared type. At `Show`,
plain data such as `5` or `"text"` mostly works, but some of it is refused or
stops the run. A record or a constructor such as `True` or `Just 5` can be read
as a type of the other script. It can then show a wrong value, stop with an
internal error message, or call a host member with a `String` where `Integer` is
declared. An input can do this in every setting, as in 0.2.6, and so can a reply
that a line of a session kept for a later line. In the run that gets the reply,
a proof refuses the use of a member such as `show` of it, as before; a machine
made by `at_call()` does not. A handler made by `Offer::function` is not called
with such an argument, one made by `Offer::new` is
([values from another script](Documentation/runtime-admission.md#values-from-another-script)).

The custom host first reports `ADM014` because `greet` is declared but not
bound. No handler runs. It then offers a Rust function for that exact member
with [`Offer::function`](Documentation/api/09-embed.md#offer-a-rust-function),
admits the same script and answers calls through `CheckedMachine::dispatch`
and `reply`. Build the offers from the declarations used to check the script.
Unless the machine is set by `at_call()`, admission checks membership and
transport for reachable calls before execution.
Handlers remain responsible for grants, service availability and correct replies.

`fipe` alone provides Core, Embed and the types for building offers.
An application host supplies its own capabilities. The optional Standard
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

Install the editor servers with Cargo.

```sh
cargo install fipe-lsp fipe-dap --version 0.2.8-dev --locked
```

[Neovim](language-support/editor/nvim/README.md) and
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
