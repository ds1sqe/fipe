# Development

Run commands from the repository root. The main Cargo workspace shares
one `Cargo.lock` and `target/` directory across 37 packages. At the root,
`cargo build` and `cargo test` select the 22 default members listed in
[Cargo.toml](../Cargo.toml), including `fipe`. Its default `cli`
feature builds the command and its dependencies, including both code
generators. Use `--workspace` for all packages or `-p fipe` for one.
Commands in a member directory select that member and share the target
directory. See the [crate map](#crate-map) for each package's role.

## Making a change

Use a [worktree](#worktrees-with-a-warm-cache) per change so builds and
edits stay separate. Stage the paths you changed. The
[layout check](../scripts/check-layout.sh) sees only tracked files.
Write ASCII commit messages with at most 72 columns
per line for plain text readers. Leave authorship to Git and omit
attribution trailers.

Before integration, run the [checks and tests](#verify-a-change).
Ask someone who did not write the change to review the diff and results.
The reviewer checks the rules below and looks for missed callers and
tests. The integrator checks that the reviewed diff and results still
cover the change. If the diff changed, review the difference and rerun
the affected checks and tests. At release, run all
[CI modes](#continuous-integration). Linux mode runs the whole suite
to catch regressions across changes.

### Refactors

Separate moves from rewrites. Keep moved bodies byte for byte unchanged
except for [test selectors](#test-files). Around a moved body, change
only imports, visibility and module paths.
Preserve which code can reach each item, including exports
marked `#[doc(hidden)]`. Keep that attribute on the definition. Use a
private child module, adjust visibility only to retain the same reach
and re-export public items from the parent at their original paths.

A meter counts work against a budget. Preserve the order of meter calls
and the order in which errors arise. Run charges, cache store and load
counts, golden bytes (the exact expected output) and all other test
results must match the base. Review the diff and compare results per
binary. Stop on any difference and collect all failures before fixing
them. Adjust a size expectation only if it derives from `size_of` of a
type the change resizes. Name the test in the commit body and show how
the byte difference accounts for the old and new values.

The native runtime's `drift` test hashes whole files in
[COPIED.md](../runtime/native/COPIED.md). Even a comment changes the
hash. Keep a split and its native copy together. Follow the
[drift check](../backend/codegen-x64-elf/README.md#equivalence-and-drift)
to review the copy and update the hash in the same commit.

## Version

Start with a clean tree so that if the script fails you can run
`git checkout -- .` from the root and repeat the steps.
Edit the single line in `VERSION`, run `scripts/set-version.sh` and commit
`VERSION` together with the resulting changes. The script refreshes the
locks offline. `scripts/check.sh` checks the workspace version, exact
internal requirements, fixture and example templates, tree-sitter metadata,
locked workspace packages and documentation snippets against `VERSION`.

## Crate map

The pipeline turns source text into a running program. A stage performs
one step, such as parsing or compilation. The frontend parses text into
an abstract syntax tree (AST), checks types and produces the checked
tree and tables (HIR). Compilation turns HIR into bodies (MIR) for the
virtual machine (VM) or a code generator. A facade re-exports modules
from other crates so callers can use one package.

For normal dependencies, lower layers come first. Add
`fipe-` to short names except `fipe` itself and `tree-sitter-fipe`.

| Directory | Packages and responsibilities |
| --- | --- |
| `base/` | `base` holds tokens, the error catalogue, meters, codecs and artifacts. |
| `program/` | `hir`, `value` (runtime values), `mir` and `embed` (data exchanged with an embedder) define the program form. The `program` facade re-exports all four. |
| `frontend/` | `ast` defines syntax. `lex` and `parse` read text. `format` prints source. `semantic` resolves names and types. `lowering` produces HIR. `capture` collects host requirements. |
| `compile/` | `compile` builds MIR. |
| `backend/` | `vm` executes MIR. `codegen-core` defines operand layout for `codegen-x64-elf`, `codegen-llvm` and the native runtime. It also manages temporary files for both generators. |
| `driver/` | `check` combines stages. `host-contract` defines offers of host services. `library` loads modules and ships the standard library. `session` keeps state across inputs. `analysis` answers editor queries. `admit` checks programs against offers. |
| `adaptor/host/` | `io`, `host-runtime`, `host` and `ffi` provide I/O, runtime services, the standard host and C providers. |
| `runner/host/` | `host-runner` loads and runs scripts on the standard host. |
| `runtime/native-unit/`, `runtime/native/` | `native` holds the native codec and the `fipe-native build` command. Compiled programs link `native-runtime`, which checks the program at startup. |
| `client/` | `repl-core` and `repl` implement the interactive client. |
| `language-support/` | `lsp`, `dap` and `tree-sitter-fipe` support editors. |
| Root | The `fipe` package provides the library facade and the command in `client/fipe/`. |

### Dependency direction

Keep stable code below code that changes often. Normal dependencies
may point only to lower layers or earlier inputs. This keeps a frontend
edit from rebuilding a backend. Cargo rejects cycles of normal and build
dependencies. A dev-dependency closes a cycle here. `native` uses
`codegen-x64-elf` to build executables. The generator's tests
depend on `native`.

Review direction, stage composition and contract independence by hand.
Check manifests, imports and `cargo tree --workspace --edges normal --locked --offline`.
Check optional features separately.

Use one contract per boundary. A contract has a consumer that depends
on it alone at that boundary. The frontend contract is `ast`. For
example, `lex` uses it without pulling in the parser. The program
form is the contract with backends. The only direct dependency of
`codegen-core` is `mir`. A crate with no such independent consumer is
a utility. Name it for what it does. Depend on the narrowest inner
crate. Keep both facades out of workspace dependencies.

A stage's normal dependencies are its input and output contracts and `base`.
Compose stages in the driver. Clients connect a backend to a host.
Reviewers reject new direct dependencies between stages and new uses
of stages outside the driver. For example, reject `compile` depending
on `parse` even if Cargo accepts it. Keep frontend types out of the
program crates. Compilation uses only `base`, `hir`, `value` and `mir`.
Keep the frontend, compiler and driver out of normal backend dependency trees.

These are the existing direct exceptions among frontend stages.

| Consumer | Depends on | Reason |
| --- | --- | --- |
| `parse` | `lex` | Reads lexer output and lexical errors. |
| `format` | `lex`, `parse` | Uses tokens and parsed syntax to lay out source. |
| `semantic` | `lex`, `parse` | Reads the prelude and host declarations as source and uses the parser's nesting limit. |
| `lowering` | `semantic` | Reads the typed tree to build HIR. |
| `capture` | `semantic` | Reads typed contracts to collect host requirements. |

Outside the driver, these consumers use pipeline crates directly.

- `host` uses `host-contract` and `host-runtime`, plus `semantic` for
  declarations and `format` for formatter settings. `ffi` uses
  `semantic` for C providers' declarations.
- `host-runtime` uses `io`, `base`, `embed` and `value`. The default
  features `native-io` and `data` are Unix only and each enable
  `host-contract`. `host` uses neither. The optional `runner` feature
  enables it too and adds `ast`, `lex`, `parse`, `semantic`, `hir`,
  `check`, `library` and `admit` to load and check work.
  It brings in `vm` indirectly. Otherwise keep `admit` and `vm` out of
  normal host adaptor dependency trees.
- `host-runner`, `repl-core`, `lsp`, `dap` and `native` use `lex`,
  `parse` and `semantic` to read scripts or editor input. `repl` also
  uses `semantic` for declarations. `lsp` uses `format` for edits.
  Only the Rust tests in `tree-sitter-fipe` use pipeline crates.
- `repl-core`, `dap`, `native` and `native-runtime` use `vm` for
  execution state or faults. Both generators and the native runtime
  use the program crates directly.
- The root library re-exports modules from `lex`, `parse`, `format`,
  `semantic`, `compile` and `vm`. Its command uses both code generators.

Limit new host generics to code that calls the host handler so the
engine need not compile per host. The VM's [`Machine`](../backend/vm/src/vm.rs)
is independent of the host. The driver's
[`CheckedMachine`](../driver/admit/src/admit/runtime.rs) still takes the
host state and the handler's return type as parameters.

### Module edges

Extract a crate only where the module dependencies already run one
way. Reviewers check the proposed boundary for cycles first. Move
shared concepts down to remove dependencies. Each row of
[module-edges.txt](../scripts/layout/module-edges.txt) pairs a source
module with a root module it uses in the same crate. The layout check
rejects new edges, stale rows and cycles in the list.

The scan covers the root library, base, program and its four crates,
frontend, compile, VM, driver and `runtime/native-unit`. Keep root
module names distinct across these libraries to protect the facade's
namespace. The native build tool may reuse a name.

The scan finds `mod name;` declarations in `src/lib.rs`. In production
module files it looks for `crate::` paths and chains of `super::` that
reach the root at the depth implied by the file path. It misses extra
depth inside inline modules. Review inline declarations, other path
spellings and libraries outside the scan by hand.

### Names

Use the same terms in code and discussion so readers can find the
implementation. Review names with the diff.

- Use `admit` for the crate and module. Keep the noun "admission" in
  types, messages and the specification. Use `hir` for the checked tree
  and tables. Spell out `semantic` and `lowering`.
- A provider selects a `CheckedDeclaration` from `CheckedDeclarations`
  and pairs it with a handler in an `Offer`. The host groups these into
  `Offers` under `OfferLimits`. Admission checks the offers before a run.
  The host decides a grant at the call. The handler receives a `HostCall`.
- Use IPC for communication across processes to avoid confusion with a
  Fipe pipeline.
- Name a code generator for its output, as in `fipe-codegen-x64-elf`.

## Errors

The [error catalogue](../base/src/error.rs) is available as `fipe::error`.
The module that owns a reason depends on `error`. The catalogue uses no
other root module of `fipe-base`.

1. Append a named entry to the family's `catalogue!` list, following
   [LEX](../base/src/error/lex.rs). The family prefix is three uppercase
   ASCII letters. Follow it with the next three-digit number starting
   at 001. Choose a kind (`Syntax` for LEX) and a unique dotted code.
   Start the code with the family's segment and a dot (`lex.` for LEX).
   No segment may be empty. The last segment cannot be `internal`,
   `failed`, `failure`, `unknown`, `other` or `error`. Write a one-line
   summary in printable ASCII (spaces and graphic characters) without
   dynamic values. Explain the rule and show how to fix the input.
2. Append the matching `ID code` line to the family's
   [golden file](../base/src/error/lex.ids). This file only grows.
   Reject changes that edit, remove or reorder existing lines.
3. Match the cause to the named constant in the owning type's
   `const fn entry` without a wildcard. Keep values in the cause.
   Test the mapping and run `scripts/test.sh -p fipe-base`.

For a new family, register its `ALL` in `families()` and its prefix,
code segment and golden file in the [catalogue tests](../base/src/error/tests.rs).

## Source layout

Give each file and function one job its name describes. A reader should
be able to understand it in isolation. Reviewers check the parent and
each new piece even when the numbers pass. If there is no meaningful
split, stop and explain why to the owner.

### File size

Keep each source file within 1,000 lines, including tests, comments,
blank lines and a final line without a newline. The layout check counts
tracked regular files with extensions `.rs`, `.sh`, `.py`, `.toml`, `.js`,
`.lua`, `.c`, `.h`, `.fipe` and `.fipi`. It skips symlinks. Only the generated
[parser](../language-support/tree-sitter/src/parser.c) and
[transfer schema](../driver/admit/src/admit/transfer/source/schema.rs)
are exempt by name.

### Splitting by meaning

Give each case family, rule or data type and its operations a home.
Put children of `foo.rs` under `foo/`. The layout check rejects mechanical
pagination in source names and directories, except for `.fipe` and
`.fipi` inputs. Examples include `part3`, `foo_parts`, `foo_2` and
`01_intro`. For Rust, the text scan looks for `include!(` with optional
space before the parenthesis. It reads the matching line and, if that
line lacks `)`, one more line. It ignores a match containing `OUT_DIR`.
Comments and strings can trigger it. Reviewers check other spellings,
including `include! { ... }`.

Reviewers reject catchalls such as `misc.rs`, `helpers.rs` or `foo_rest.rs`.
Never move production code into a test file, a generated file or an
`include!`. Never remove blank lines, comments or documentation, or
pack statements onto one line, to meet a limit.

### Shared state

Put shared state in a struct with methods for the operations that use
it. For example, [the limits pass](../frontend/semantic/src/limits/mod.rs)
keeps the facts known about locals and the errors found while walking
one typed tree. Its methods can refine those facts as they visit each
branch. Only a reviewer can judge whether the fields belong together.
Reject one-use helpers such as `step_one`, `_inner` or `_tail` that
only make sense in the caller. Bundling their arguments in a struct
leaves that problem intact.

### Function limits

Keep Rust functions within 100 lines by Clippy's `too_many_lines` count
and four levels of nesting inside the body. The [Clippy checks](#clippy)
cover methods and free functions. Reviewers check macro expansions and
crates outside the workspace that these passes miss. Reject closures,
macros and helpers used just to reset the count. Reject `let ... else`
or `?` rewrites that change results or error order.

### Test files

Keep Rust tests in their own files so production imports stay clear.
For `foo.rs` with a `foo/` directory, put tests in `foo/tests.rs` and
declare `#[cfg(test)] mod tests;`. Otherwise put `foo_tests.rs` beside
the file and add `#[path = "foo_tests.rs"]` to that declaration.
When moving inline modules out, give each its own file and preserve
its module name, full test paths and access to private items.

Split a large suite by topic. Preserve order within each topic.
Put child modules under the split file's stem so they stay in the
same binary. For example, in `tests/limits.rs` mount a child with
`#[path = "limits/narrowing.rs"] mod narrowing;`. Use the same pattern in
a module loaded by `#[path]`. In a module loaded by an ordinary
`mod` declaration, use plain `mod` declarations for its children.

Keep each test's package, binary and function name. Compare
`scripts/test.sh -p PACKAGE -- --list` before and after. Record old and
new module paths when subdividing a suite. The only edit allowed inside
a moved test is an `--exact` selector string naming a moved test.
Update affected selectors in the same commit and check that each runs
its test. A zero-test run can succeed.

The inline scan skips generated files exempted [above](#file-size)
and Rust test files (named `tests.rs`, ending in `_tests.rs` or under
a `tests/` directory). In other Rust files it flags inline modules
whose `cfg` mentions the word `test`, even in `any` or `not`.
The scan matches only ordinary `#[cfg(...)]` attributes, so review
modules gated by a raw identifier, `cfg_attr` or a macro by hand.

In the [scanned libraries](#module-edges), each such Rust test file
under `src/` must be reachable from `lib.rs` only when `test` is enabled.
The check follows module declarations, including literal `#[path]` attributes.
Production sources must never include
these test files, even as strings or bytes. The inclusion scan sees
literal paths in `include!`, `include_str!` and `include_bytes!`.
Review computed paths, macros and unscanned trees by hand. The
[build ID](../driver/admit/build.rs) excludes test paths from its
source hash. A hidden production dependency could reuse stale cache
entries.

### Rustdoc examples

When you add or change an item exported from any workspace crate, put
a runnable rustdoc example beside it in the same commit. This includes
internal crates. A pure move needs no new example. A module rename needs
one for the module. Reviewers check for missing examples because stable
Rust has no lint for them. `scripts/test.sh --doc -p PACKAGE` compiles and runs
the examples to check how callers use the API.

### Ratchet lists

A ratchet list records existing exceptions so violations can only
shrink. Keep the [lists](../scripts/layout/) in `LC_ALL=C` order with
one entry per key.
Unlisted items must comply. Never exceed a recorded maximum. Lower it
as the file shrinks. Remove fixed entries in the same commit. Reviewers
check for lower ceilings. The checks reject duplicates, disorder and
stale entries.

| List | Key and contents |
| --- | --- |
| `long-files.txt` | Decimal line ceiling (no leading zeros) followed by path, sorted by path |
| `inline-tests.txt` | Path with an inline test module |
| `pagination.txt` | Path followed by the reason for the match |
| `module-edges.txt` | The [module pair](#module-edges) |
| `free-nesting.txt` | Path and outermost free function name |

Only tests retain function size and nesting exceptions. Keep an existing
`#[expect]` with its test or update its listed path when it moves.
When an inline module moves to a file, preserve each existing nesting
exception by trading the attribute for a `free-nesting.txt` row for
the same function.
Explain a moved list entry in the commit. Clippy reports unfulfilled
expectations. Reviewers reject new exceptions,
`#[allow]` or `#[expect]` workarounds, higher thresholds and new exemptions.
Report a new false positive with the triggering text for review. Fix
the spelling or the check without adding a list entry. Use
`scripts/check-layout.sh --fix` for advice. It writes no files.

To add a check, state its purpose here and link its failure to that
section. Run it from `scripts/check.sh` so CI's `quality` mode covers it.
Record only existing violations when introducing a limit. Add cases
to `scripts/layout/test.sh` for compliant input, a new violation, a
worsening value where applicable and a stale entry. The reviewer checks
that the cases exercise the rule.

## Package boundaries

A published package must contain everything needed to compile it. In any file
the archive ships, `#[path]`, `include!` and `include_str!` must stay within the
package. A test omitted from the archive may read `Documentation/` inputs by
relative path to check the examples, but must not read another package's
sources. Keep repository-only integration tests and fixtures in the checkout;
the tool packages include their implementation, README, license texts and
required assets. `scripts/ci.sh package` compiles the shipped tests of every
unpacked workspace archive. See [publishing](publishing.md) for verification of
the archives themselves.

## Build and try

Install the [development toolchain](#build-rules) with Cargo, rustfmt
and Clippy. Bare `cargo` commands here assume that toolchain is active.
Scripts need Bash with associative arrays, GNU coreutils, findutils and
sed, plus `flock` for `scripts/dev.sh`.
The version check uses `tomllib` from Python 3.11 or later.
Python 3 runs the layout and schema checks, including the
schema check invoked by an admission test. A C compiler (`cc`) is required
for tree-sitter and native linking. Native execution tests require
x86-64 Linux. LLVM integration uses `clang-23` or `FIPE_CLANG`.

```sh
cargo build -p fipe -p fipe-lsp -p fipe-dap --release --locked --offline
cargo run --locked --offline -p fipe --example embed_checked
cargo run --locked --offline -p fipe --example custom_host_checked
cargo run --locked --offline -p fipe --example custom_host_at_call
cargo run --locked --offline -p fipe -- run Documentation/examples/hello.fipe
```

The binaries are `target/release/fipe`, `fipe-lsp` and `fipe-dap`.
`cargo install --path . --locked` installs the command from this checkout.
The [examples index](examples/README.md) distinguishes runnable
standard-host scripts from the language/conformance examples.

## Build rules

Use `cargo +1.98.1` with `--locked --offline` for development builds and
tests to check the supported floor against the committed lockfile.
Fetch missing dependencies first with `cargo fetch --locked`. If that
step fails in `scripts/check.sh`, read Cargo's diagnostic. Check the
manifest and lockfile as well as registry access and cached inputs.

Review manifests and scripts for unnecessary rebuilds. Use one panic
strategy per profile and one feature set per crate across normal builds.
The [Linux REPL](#platform-checks) overrides the dev panic strategy.
Normal builds vary by the root `cli` feature, the features of
`fipe-host-runtime`, the REPL platforms and `fipe-io`. Built alone,
`fipe-io` has only its default features. The standard host enables `std`
through `fipe-host-runtime`.
CI's `features` mode also checks `fipe-host-runtime` without default
features and, separately, with `test-support` enabled. It checks that
`native-io` and `data` each stop a Windows build with the intended error.

Do not link Rust crates dynamically. Keep features, build scripts,
`include_str!` and generic code instantiated per host or per caller
out of base and the program crates.
Changes there affect almost every build. Reuse the outer target for
nested native builds. Derive job and test thread counts from available
cores so small machines can run the same commands.

Review script responsibilities by hand. Give each script one job so
local and CI runs share the same commands and contributors can run
checks without the Rust suite. `scripts/dev.sh` manages worktrees and
caches. `scripts/check.sh` checks sources and tests the layout rules.
`scripts/test.sh` runs tests by kind. `scripts/ci.sh` combines commands
for CI.

## Verify a change

Run `scripts/check.sh` and test the packages you changed and their
downstream callers, even those you did not edit.
Include `scripts/test.sh --cross` when moving code between
modules. Use the last `test result:` line per binary when counting
results. Give the whole suite a disk-backed `TMPDIR` so host tests can
write scratch files without filling a RAM disk. The worktree runner
sets it for you.

### Transfer schemas

The schema maps Rust data to the transfer format. After changing a
mapped type or the omission list, run
`python3 scripts/generate-source-schemas.py` and commit the generated
[output](../driver/admit/src/admit/transfer/source/schema.rs) with the
change. The script's `--check` mode compares it with a fresh generation.

### Formatting

Use `cargo fmt --all --check` to catch style differences across the
workspace. Run `cargo fmt --all` to apply [rustfmt.toml](../rustfmt.toml).

### Clippy

Keep all workspace targets warning-free. The first Clippy pass denies
warnings and the `all`, `pedantic` and `nursery` lint groups. It checks
[function limits](#function-limits) with nesting threshold 6 because
Clippy counts the method body and its `impl`. A second pass uses 5.
The filter keeps hits in functions starting at column zero and compares
them with [free-nesting.txt](../scripts/layout/free-nesting.txt).
This catches the extra level a free function would otherwise get.

### Documentation checks

Build workspace docs without dependencies. `scripts/check.sh` treats
rustdoc warnings as errors so broken item links fail the build.
Run [examples](#rustdoc-examples) separately.

### Selecting tests

With no arguments, `scripts/test.sh` runs the workspace suite offline
with the committed lockfile. Use these flags to narrow the run.

| Test flag | Effect |
| --- | --- |
| `--unit` | Run library and binary unit tests. |
| `--integration` | Run all matching integration targets, including `four_paths` and `equivalence` when their packages are selected. |
| `--cross` | Run only `fipe`'s `four_paths` and `fipe-codegen-x64-elf`'s `equivalence`, regardless of package selection. |
| `--doc` | Run library doctests. |
| `-p PACKAGE` | Select a package. Repeat to select several. The default is the workspace. |
| `--release` | Use the release profile. |
| `-- HARNESS_ARGS...` | Forward the remaining arguments to the test harness. |

With no kind flag, the script runs a single Cargo test command for the selected
packages. Combined kinds run once each in table order. Cargo uses
`--no-fail-fast` within each invocation. A failing kind stops the script.

For a single package, `--unit` works with a library alone. Both `--unit` and
`--doc` fail if the package has no library. `--integration` fails if the
selected packages have no matching integration target.

`cargo test -p fipe --test tour --locked --offline` checks the README,
tour and agent guide's Fipe snippets against the standard host.

On Unix, `scripts/test.sh -p fipe-host-runtime` tests the engine with
default features. Add the checked work tests with
`cargo test -p fipe-host-runtime --features runner --locked --offline`.
Workspace tests enable `runner` through the development dependencies
of `fipe-host` on Unix. Elsewhere, add `--no-default-features` to the
`cargo test` command, because both default features are Unix only.

### Platform checks

The default REPL platform feature is `std`. Its alternative `linux` feature
is exclusive, so `--all-features` is not a valid workspace check. On x86-64
Linux, check it separately:

```sh
cargo build -p fipe-repl --no-default-features --features linux --locked --offline \
    --config 'profile.dev.panic="abort"'
```

The release profile sets `panic = "abort"`. The dev profile unwinds, so the
no_std Linux REPL needs the override shown above for dev builds.
Consumers compiling the no_std REPL outside this workspace must set the same
panic policy (for installation, `CARGO_PROFILE_RELEASE_PANIC=abort`).

With the `x86_64-unknown-none` target installed, verify the core's no_std
boundary with:

```sh
cargo check -p fipe --lib --no-default-features --locked --offline \
  --target x86_64-unknown-none
```

Native equivalence tests also run against LLVM with
`FIPE_BACKEND=llvm cargo test -p fipe-codegen-x64-elf --test equivalence --locked --offline`.
The editor packages document their own editor-dependent smoke checks.

### Measure the hot path

`scripts/measure.sh` builds in release, runs the ignored measuring tests
and times the release tools, then prints one tab-separated table on
standard output (progress and Cargo output go to standard error). Set the
build variables of [Build rules](#build-rules) and a `TMPDIR` outside
`/tmp`; the script writes only below the target directory and `TMPDIR`,
needs no network, and takes some minutes. The figures are of one machine
at one time: read them beside the `info` lines (commit, compiler, CPU,
load before and after), compare only runs of one machine, and run the
script twice before trusting a difference. A `measure` line is
`row, samples, median, least, most, unit, first`, per operation, where
`first` is the first timed sample (every loop makes one untimed pass
before it). The script also runs the four older measuring tests and keeps
their output as `existing` lines. The measuring tests are `#[ignore]` and
stop with an error in a debug build; each test file says, for each row,
what the clock covers.

Which rows may be added together: only rows of one kind and one script.
The in-process rows repeat their work in one process whose host
declarations and heap are already built; the `fresh.*` rows take each step
of `fipe run hello.fipe` once in a new process. They cover every step of
a warm run, and their sum is a little more than the command (about 5 ms
of 70 in the runs taken), because the test runs the steps on a spawned
thread and the command runs them on its main thread; a probe clock in
the command gave 66.1 ms on the main thread and 74.0 ms on a spawned one.
A `cli` row is a whole process. The script `short` is the text of
`hello.fipe`, so `fresh.*` and `cli.*/hello` are of one script;
`types-module` is `03-types.fipe` with one added `use geometry` line and a
file module, not the `03-types` of the `cli.*/03-types` rows, so its rows
are never summed with those.

| Rows | What they time |
| --- | --- |
| `prepare.*` | One script checked cold: guarded (`check_script`, on a new producer), over the prepared Standard library, unguarded (`check` and `compile` alone), and the preparation of a compiled-in library (`prepare.library-bound`, which parses its sources and checks none); and N one-line scripts checked alone or through one `Scripts` (`prepare.alone/N`, `prepare.shared/N`, with the value made inside the clock). |
| `warm.*` | The parts of a start from an in-memory store, repeated in one process: key, decode of each entry, the checked host declarations, `Host::offers`, `CheckedMachine::new`, `begin` on a new machine, the run to its result. |
| `fresh.*` | The steps of a warm `fipe run hello.fipe`, each once in a new process: first build of the host declarations, cache directory open, script file read (with its lex and parse), script and checked declarations read from the cache files, offers, machine, `begin`, run, and the total. |
| `gate.begin-again` | `begin` of the same executable on a machine that has run it. |
| `gate.start-admitted` | `Admitted::start` of the value `admit` made, which proves nothing and makes the machine. |
| `call.*`, `gate.begin-offers` | A retained function called with `run_root`; one host call inside a run with 10, 100 and 1,000 offers, to the first, middle and last offer: time and the least work quota; `begin` on a new machine with that many offers. |
| `boot.*` | N prepared scripts loaded from the store one by one: the whole and each (`boot.whole/N`, `boot.per-script/N`); and N scripts through one `Scripts` over a store that is empty (`boot.shared-first/N`) or that such a start filled (`boot.shared-second/N`). |
| `session.*` | `CheckedSession::new` and the unguarded `Session::new`. |
| `cli.*` | Wall time of one `fipe` process from the shell, start and exit included, ten runs: `run` cold, warm and with the cache off, `run` and `check` for the other host profiles, `--version`. `cli.run-first` starts each run on an empty cache directory, `cli.run-second` on the one a first run filled. `cli.run/{standard,none}` keeps its cache directory too, so from the version on that stores the scripts of these profiles it times what `cli.run-second` does. |
| `existing` | Output of the older ignored tests, kept as printed. |

## Worktrees with a warm cache

The detached root worktree caches a build of the integration branch
(`FIPE_DEV_BRANCH`, default `host`) under `FIPE_DEV_HOME` (default
`fipe-dev` beside the main checkout). Keep the dev home outside every
checkout and choose a directory other than `/` or `$HOME`.

When the root was built with `bwrap`, a new child can reflink the root's
files and `target/` at their original modification times. The cache
seeds dev and test builds. Reuse depends on matching the commit,
command, compiler, profile, features and flags. Release builds and the
separate nesting pass start cold. If the namespace or reflinks are
unavailable, or the root was built in place, the child starts without
a target and builds in place.

```sh
scripts/dev.sh root                    # build, or refresh after the tip moves
scripts/dev.sh new my-change           # worktree and branch my-change
scripts/dev.sh run my-change -- scripts/check.sh
scripts/dev.sh run my-change -- scripts/test.sh  # full suite
scripts/dev.sh drop my-change          # once merged; --force otherwise
```

Build through `dev.sh run` and use `dev.sh run` to execute binaries built
in the namespace. Those binaries embed `$FIPE_DEV_HOME/mnt`, where
`bwrap` mounts the selected worktree. Outside the namespace this mount
point stays empty and read-only. A copied target requires the namespace.
The mount point must be readable and searchable.
Set `FIPE_DEV_NO_NAMESPACE=1` before `new` to create an in-place child.
`new` prints only the worktree path on stdout, so callers can use
`wt=$(scripts/dev.sh new my-change)`.
`dev.sh` holds a lock while it creates, refreshes or drops worktrees, so
concurrent `new` calls wait, including during a `root` refresh.

`run` pins the toolchain from `rust-version`, uses a quarter of the cores
for jobs and test threads (`FIPE_DEV_JOBS`, `FIPE_DEV_TEST_THREADS`), and
sets both `CARGO_TARGET_DIR` and `CARGO_BUILD_BUILD_DIR` to the selected
worktree's `target/` at its build path. This overrides `target-dir` and
`build.build-dir` from the environment and Cargo configuration for both
root and child builds. Test scratch lives under
`target/tmp`. Pass Cargo's `--locked --offline` flags explicitly.
Refreshing the root clears its scratch and cleans its target when
manifests, the lockfile, toolchain or build path change. For a root left
by an older script without a marker,
move the old root aside with `git worktree move` before refreshing.

`drop` removes the worktree, its target and the child's branch. Both HEAD
and the branch must be merged into the integration branch, and the worktree
must be clean. It lists unmerged commits and ignored files outside
`target/`.
Child reflog-only commits, like pre-rebase and pre-amend tips, can be lost.
`drop --force` discards the listed files and commits along with any
other unmerged or dirty work. It can also remove a registered worktree
left by an interrupted `new`. If its marker is missing, all branches survive.

## Continuous integration

[CI](../.github/workflows/ci.yml) calls `bash scripts/ci.sh MODE [debug|release]`.
The modes are `quality`, `linux`, `vm`, `features` and `package`.
Install the [build prerequisites](#build-and-try) first. The script
installs no toolchains or system packages. Features mode needs the
`thumbv7em-none-eabihf` and `x86_64-pc-windows-msvc` target components.
Fetching dependencies requires network access unless already cached.

The workflow separates debug/release scratch on Linux and native-host Windows
runners. ARM64 and Intel macOS run the same `vm` mode in
[a workflow of their own](../.github/workflows/macos.yml), whose result does
not count for CI: GitHub often has no machine for it. Read its jobs for a
result. The foreign-OS VM baseline omits the Unix-only
Host run suite and Linux-native CLI cases; full path/security/terminal/editor
qualification remains a platform release gate. A workflow definition is not an
observed CI pass or completed platform qualification. Hosted Linux provisioning
uses the official signed LLVM repository; running that installation outside the
reviewed delivery requires explicit authorization.

## Compatibility and support

The [development toolchain](#build-rules) sets the supported Rust floor
for every workspace package through final `0.2.x` patches. Older compilers
may also build Fipe.

In an unpublished `-dev` checkout a deliberate breaking change needs
no deprecated alias, second public path or changelog entry.

Final `0.2.x` patches preserve public Rust APIs (including public fields, enums
and modules), language and host namespace/permission semantics, CLI flags and
exit behavior, and advertised LSP/DAP behavior. The `0.2.1` Foundations
release made compatibility exceptions for the documented
[public API and language migrations](publishing.md#021-foundations-source-migration)
from published `0.2.0-dev.2`, including removal of numeric import versions.
Consumers should pin exact versions and follow the
[publishing migration guidance](publishing.md) when updating. This exception does
not change the compatibility commitment for later final patches. No stable Rust
memory ABI, persisted-session format or cross-version native codec is promised.

| Surface | Selected release targets | Qualification |
| --- | --- | --- |
| Core/embedding/VM, CLI, LSP and DAP | `x86_64-unknown-linux-gnu` | Linux floor compilation; release runtime checks remain required |
| Core/embedding/VM, CLI, LSP and DAP | `x86_64-pc-windows-msvc` | Windows runtime qualification pending |
| Core/embedding/VM, CLI, LSP and DAP | `aarch64-apple-darwin`, `x86_64-apple-darwin` | Both macOS runtime qualifications pending |
| `fipe-host-runtime` features `native-io` and `data` | Unix | On by default; a compile error elsewhere. The other parts of the crate also compile for Windows |
| Script cache of `fipe run` and `fipe_host_runner::cache` | Unix | Elsewhere every cache directory is refused and `fipe run` checks each script anew |
| Native and LLVM executables | `x86_64-unknown-linux-gnu` only | Match compiler and runtime versions exactly; release artifact checks required |
| `fipe` without default features and `fipe-repl-core` | `no_std` + `alloc` | Bare-metal compilation checks; allocator, executable and hardware execution are host responsibilities |
| `fipe-repl` alternative `linux` feature | x86-64 Linux only | See [platform checks](#platform-checks) |
| `fipe-ffi` experimental ABI 2 | VM scalar proof on `x86_64-unknown-linux-gnu` | C/Rust proof only; no resource, native/LLVM execution or other-target guarantee |
| `tree-sitter-fipe` | C compiler required | Editor integration is qualified separately |

Selected targets are release requirements, not claims that every platform has
already passed runtime tests. Other architectures, libc variants and Windows
GNU targets are not qualified by these rows. The std REPL needs real terminal
and cooked-input checks on each OS; Unix `stty` behavior does not establish
Windows interactive behavior. The `no_std` promise does not extend to
`fipe-codegen-core` or the native runtime.

Native generated artifacts and runtime archives require the **exact
same Fipe version** as the compiler. A mismatch may go undetected.
LLVM executables share the Linux native runtime and linker scope.
Internal versioned dependencies pin the exact version. Both code
generators use a path-only `fipe-native` dev-dependency for tests.
These are the only two exceptions. See [publishing](publishing.md).

The repository uses `Cargo.lock` with `--locked` for reproducible checks.
`cargo install --locked` uses the package's shipped lockfile and is a different
gate from a fresh external consumer resolving dependencies. For fresh consumer
qualification, prefer compatible dependencies explicitly:

```sh
cargo generate-lockfile --config 'resolver.incompatible-rust-versions="fallback"'
cargo check --locked
```

Cargo's [fallback preference](https://doc.rust-lang.org/cargo/reference/config.html#resolverincompatible-rust-versions)
is not a guarantee: if no Rust-compatible version satisfies the constraints,
resolution can still select an incompatible dependency. A passing clean-consumer
check is required; configuration alone does not establish the floor. See Cargo's
[rust-version reference](https://doc.rust-lang.org/cargo/reference/rust-version.html)
and [publishing checks](publishing.md). Offline checks qualify only the cached
registry state, not future unconstrained dependency resolution.

For floor verification run
`cargo check --workspace --all-targets --locked --offline`, the standard
tool builds and the separate [platform checks](#platform-checks).
The two-package C/Rust provider proof has its own workspace. Use its
[documented command](../adaptor/host/ffi/README.md).

Check a standalone `no_std` library on a matching bare-metal target.
Depend only on `fipe` with `default-features = false` and on
`fipe-repl-core`. In that library, inspect
`cargo tree --edges normal --locked --offline`. The driver contract
`fipe-host-contract` is present. No host adaptor, host runner or
command-line tool should appear. The workspace build alone cannot
verify this boundary.

Check that selecting neither or both REPL platforms fails with the
intended feature diagnostic. Check that `linux` rejects unsupported
targets. Missing target components do not count as successful negative
tests.

The Foundations documentation runner adds `fipe test FILE` and borrowed Standard
Host `Graph`/`File` APIs. Adding the runner preserved `load`/`Script`
and normal commands. Documentation tests are opt-in; installing this
version does not execute previously illustrative fences. Only exact `fipe test`
metadata selects execution. Embedders may use `imported_modules_after` with the
owner's actual final resolution for private lexical import discovery, without
changing the public export policy. See the [CLI reference](../client/fipe/README.md)
for runtime and compile budgets and Standard Host authority limits.

The 0.2.1 formatter changed the defaults to named staircases, shared
width-fitting type and argument columns, value-end fields, expanded
bodies and indented pipes.
Callers requiring the earlier policy must explicitly select preserve for docs,
signature, fields, body and pipes. `SignatureStyle` adds `Shared` and `Compact`;
update exhaustive matches. One newline after an annotation colon is now accepted
(a blank line is still refused), allowing the type row below the binding name.
Widths are limited to 1..4096 to bound shared-column padding allocation.
`fipefmt.yaml` settings use defaults < nearest config < explicit CLI/editor keys;
`fipe fmt --generate-config` creates a commented default file without overwriting.
