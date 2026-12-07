# Development

Run commands from the repository root. All Rust crates are members of one
Cargo workspace with one `Cargo.lock` and `target/` directory. `cargo build` and
`cargo test` at the root select `fipe`, its 20 pipeline crates and the
`fipe-program` facade. With the default `cli` feature they also build the
command and its dependencies, including both code generators.
`--workspace` selects all packages, and `-p fipe` (for example) selects
one. Commands from a member directory still select that member and use the
shared target directory.

See the [contributor rules](contributing.md) before changing the checkout.

## Build and try

Use Rust 1.98.1 or newer and Cargo. A C compiler is required for
tree-sitter and native linking; native execution tests require x86-64 Linux.
LLVM integration uses `clang-23`, or the compiler named by `FIPE_CLANG`.

```sh
cargo build -p fipe -p fipe-lsp -p fipe-dap --release --locked
cargo run -p fipe --example embed_checked
cargo run -p fipe --example custom_host_checked
cargo run -p fipe -- run Documentation/examples/hello.fipe
```

The binaries are `target/release/fipe`, `fipe-lsp` and `fipe-dap`.
`cargo install --path . --locked` installs the command from this checkout. The [examples index](examples/README.md) distinguishes runnable
standard-host scripts from the language/conformance examples.

## Verify a change

- `bash scripts/check.sh` checks schemas and layout, fetches locked dependencies,
  and runs formatting, Clippy and documentation checks.
  The edges listed in `scripts/layout/module-edges.txt` must form no cycle.
  A second Clippy pass at nesting threshold 5 holds free functions to the
  4 levels methods get; the free functions it flags must match
  `scripts/layout/free-nesting.txt` exactly. That list holds the functions
  that exceeded when the pass was added; it only shrinks as they are fixed.
- `bash scripts/test.sh` runs workspace tests offline. Run `cargo fetch --locked`
  first if dependencies are missing. For the whole suite, `scripts/dev.sh run`
  sets the disk-backed `TMPDIR` required by [Test storage](contributing.md)
  because some host runtime tests write there and otherwise fail.
- `bash scripts/ci.sh MODE [debug|release]` runs the CI job described below.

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

`cargo test -p fipe --test tour` checks the README, tour and
agent guide's Fipe snippets against the standard host.

The core tests use Python 3 to check the generated transfer mappings in
`driver/admit/src/admit/transfer/source/schema.rs`. After changing a mapped Rust product or
the generator's omission list, run `python3 scripts/generate-source-schemas.py`
from the repository root and commit the regenerated file with the change.

The default REPL platform feature is `std`. Its alternative `linux` feature
is exclusive, so `--all-features` is not a valid workspace check. On x86-64
Linux, check it separately:

```sh
cargo build -p fipe-repl --no-default-features --features linux --locked \
    --config 'profile.dev.panic="abort"'
```

The release profile sets `panic = "abort"`. The dev profile unwinds, so the
no_std Linux REPL needs the override shown above for dev builds.
Consumers compiling the no_std REPL outside this workspace must set the same
panic policy (for installation, `CARGO_PROFILE_RELEASE_PANIC=abort`).

With the `x86_64-unknown-none` target installed, verify the core's no_std
boundary with:

```sh
cargo check -p fipe --lib --no-default-features --locked \
  --target x86_64-unknown-none
```

Native equivalence tests also run against LLVM with
`FIPE_BACKEND=llvm cargo test -p fipe-codegen-x64-elf --test equivalence --locked`.
The editor packages document their own editor-dependent smoke checks.

## Worktrees with a warm cache

The detached root worktree caches a build of the integration branch
(`FIPE_DEV_BRANCH`, default `host`) under `FIPE_DEV_HOME` (default
`fipe-dev` beside the main checkout). Keep the dev home outside every
checkout and choose a directory other than `/` or `$HOME`.

When the root was built with `bwrap`, a new child can reflink the root's
files and `target/` at their original modification times. Its first build
at the same commit compiles nothing. If the namespace or reflinks are
unavailable, or the root was built in place, the child starts without a
target and builds in place.

```sh
scripts/dev.sh root                    # build, or refresh after the tip moves
scripts/dev.sh new my-change           # worktree and branch my-change
scripts/dev.sh run my-change -- cargo test --workspace --locked --offline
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
The modes are `quality`, `linux`, `vm`, `features` and `package`; use Rust 1.98.1
with the required components/dependencies already available. The script does not
install toolchains or system packages. Linux mode needs `cc` and `clang-23`
(or `FIPE_CLANG`); features mode needs the matching bare-metal and Windows target
components. Fetching dependencies requires network access unless already cached.

The workflow separates debug/release scratch on Linux and native-host Windows,
ARM64 macOS and Intel macOS runners. The foreign-OS VM baseline omits the Unix-only
Host run suite and Linux-native CLI cases; full path/security/terminal/editor
qualification remains a platform release gate. A workflow definition is not an
observed CI pass or completed platform qualification. Hosted Linux provisioning
uses the official signed LLVM repository; running that installation outside the
reviewed delivery requires explicit authorization.

## Package boundaries

The `fipe` package contains the library, which re-exports pipeline modules,
and the command, enabled by the default `cli` feature. To embed the library
alone, set `default-features = false` on the `fipe` dependency.
`fipe-host-runner` loads and runs scripts on `fipe-host`.
`fipe-host` uses `fipe-host-contract`, `fipe-host-runtime` and pipeline
crates directly.
`fipe-host-runtime` uses `fipe-io` and pipeline crates directly, and
`fipe-host-contract` when `native-io`, `data` or `runner` is enabled; its
checked work runner, and the pipeline crates only that runner needs, are
behind its off-by-default `runner` feature.
`cargo test -p fipe-host-runtime` without that feature runs the engine tests
only; `--features runner` adds the runner tests. Likewise
`scripts/test.sh -p fipe-host-runtime` runs only the 28 engine tests; the
workspace run or `cargo test -p fipe-host-runtime --features runner` runs
the rest.
The `fipe-program` facade, `fipe-codegen-core`, both code generators,
`fipe-dap`, `fipe-ffi`, `fipe-lsp`, `fipe-native`,
`fipe-native-runtime`, `fipe-repl` and `fipe-repl-core` name pipeline crates
directly, as do the Rust tests in `tree-sitter-fipe`.

`fipe-native` holds the native unit codec and the `fipe-native build`
binary. Both code generators and the native runtime use `fipe-codegen-core`
for operand layout.

A published package must contain everything needed to compile it. In any file
the archive ships, `#[path]`, `include!` and `include_str!` must stay within the
package. A test omitted from the archive may read `Documentation/` inputs by
relative path to check the examples, but must not read another package's
sources. Keep repository-only integration tests and fixtures in the checkout;
the tool packages include their implementation, README, license texts and
required assets. `scripts/ci.sh package` compiles the shipped tests of every
unpacked workspace archive. See [publishing](publishing.md) for verification of
the archives themselves.

## Compatibility and support

All 37 workspace packages use a supported Rust floor of **1.98.1**. This is a
chosen support floor, not a claim that it is the oldest compiler that can build
Fipe. The floor stays fixed through final `0.2.x` patch releases.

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
| Native and LLVM executables | `x86_64-unknown-linux-gnu` only | Match compiler and runtime versions exactly; release artifact checks required |
| `fipe` and `fipe-repl-core` libraries | `no_std` + `alloc` | Bare-metal compilation checks; allocator, executable and hardware execution are host responsibilities |
| `fipe-repl` alternative `linux` feature | x86-64 Linux only | Separate executable build, `panic = "abort"` required |
| `fipe-ffi` experimental ABI 2 | VM scalar proof on `x86_64-unknown-linux-gnu` | C/Rust proof only; no resource, native/LLVM execution or other-target guarantee |
| `tree-sitter-fipe` | C compiler required | Editor integration is qualified separately |

Selected targets are release requirements, not claims that every platform has
already passed runtime tests. Other architectures, libc variants and Windows
GNU targets are not qualified by these rows. The std REPL needs real terminal
and cooked-input checks on each OS; Unix `stty` behavior does not establish
Windows interactive behavior. Core and REPL-core do not depend on Standard;
`fipe-codegen-core` and the native runtime do not share that `no_std` promise.

Native generated artifacts and runtime archives require the **exact same Fipe
version** as the compiler. This is a pairing requirement, not a claim that every
mismatched artifact is mechanically rejected. Internal package dependencies stay
exactly pinned together. LLVM uses `clang-23` or `FIPE_CLANG`; its executables
share the Linux native runtime/linker scope.

The repository uses `Cargo.lock` with `--locked` for reproducible checks.
`cargo install --locked` uses the package's shipped lockfile and is a different
gate from a fresh external consumer resolving dependencies. For fresh consumer
qualification, prefer compatible dependencies explicitly:

```sh
cargo +1.98.1 generate-lockfile --config 'resolver.incompatible-rust-versions="fallback"'
cargo +1.98.1 check --locked
```

Cargo's [fallback preference](https://doc.rust-lang.org/cargo/reference/config.html#resolverincompatible-rust-versions)
is not a guarantee: if no Rust-compatible version satisfies the constraints,
resolution can still select an incompatible dependency. A passing clean-consumer
check is required; configuration alone does not establish the floor. See Cargo's
[rust-version reference](https://doc.rust-lang.org/cargo/reference/rust-version.html)
and [publishing checks](publishing.md). Offline checks qualify only the cached
registry state, not future unconstrained dependency resolution.

Floor verification includes `cargo +1.98.1 check --workspace --all-targets
--locked`, the std tool builds and separate exclusive `linux` REPL build above.
The two-package C/Rust provider proof is a separate workspace; use its
[documented command](../adaptor/host/ffi/README.md). Verify a clean standalone `no_std`
library depending only on `fipe` and `fipe-repl-core` on an installed matching
bare-metal target; inspecting `cargo tree --edges normal` must show no host/tool
edge. Checking the root workspace alone does not establish that consumer boundary.
Neither/both REPL features must fail with the intended feature diagnostic, and
the `linux` feature must reject non-Linux/x86-64 targets. Missing target components
are prerequisites, not successful negative tests. Do not use workspace
`--all-features` as a passing gate.

The Foundations documentation runner adds `fipe test FILE` and borrowed Standard
Host `Graph`/`File` APIs. Existing `load`/`Script`, normal commands and formatting
defaults retain their behavior. Documentation tests are opt-in; installing this
version does not execute previously illustrative fences. Only exact `fipe test`
metadata selects execution. Embedders may use `imported_modules_after` with the
owner's actual final resolution for private lexical import discovery, without
changing the public export policy. See the CLI reference for runtime/compile
budgets and the explicit Standard Host authority limits.


The 0.2.1 formatter now selects named staircases, shared width-fitting type and
argument columns, value-end fields, expanded bodies and indented pipes by default.
Callers requiring the earlier policy must explicitly select preserve for docs,
signature, fields, body and pipes. `SignatureStyle` adds `Shared` and `Compact`;
update exhaustive matches. One newline after an annotation colon is now accepted
(a blank line is still refused), allowing the type row below the binding name.
Widths are limited to1..4096 to bound shared-column padding allocation.
`fipefmt.yaml` settings use defaults < nearest config < explicit CLI/editor keys;
`fipe fmt --generate-config` creates a commented default file without overwriting.
