# Publishing Fipe packages

Fipe's Rust packages are one workspace and are distributed independently on
crates.io. The last published workspace release is `0.2.2`. It included 15
packages, with `fipe-io` and `fipe-host-runtime` published for the first time.
The current unpublished workspace version is `0.2.3-dev`; source versioning
alone does not publish any package.
The earlier core prerelease `0.2.0-dev.1` remains available.

Release `0.2.1` shipped a `Drop` implementation for `fipe::value::Guard`.
When updating from `0.2.0-dev.2`, owned field moves, destructuring and struct
update can fail with E0509. The public fields and value/wire representation
remain unchanged. See the [embedding migration guidance](api/09-embed.md#opaque-resource-references).

## Check the release

Run the [workspace checks](development.md), both embedding examples, and:

```sh
cargo package --workspace --locked
cargo publish --workspace --dry-run --locked
```

Cargo packages the workspace dependencies together and builds the extracted
sources. This catches library and binary code that needs a file from another
package or an omitted file at compile time. To catch such reads in shipped
tests, `scripts/ci.sh package` runs `cargo test --workspace --no-run` on the
unpacked archives. Inspect `target/package/*.crate` for the README, license
texts, host declarations and tree-sitter sources. Tool integration tests use
repository fixtures and run in the checkout, rather than being shipped.

During local preparation, add `--allow-dirty` to inspect uncommitted changes.
Before a release, review the exact diff and run the checks on the source being
published. Package generation does not upload anything; `publish --dry-run`
does not upload either.

## Publish

Authenticate locally with `cargo login` or a configured Cargo credential
provider. Keep credentials out of source files, command arguments and logs.
Then, for this release:

```sh
cargo publish --workspace --locked
```

Cargo publishes in dependency order. The root `fipe` package depends on 17
of the 20 pipeline crates directly and on the other three through them.
Inspect the current package graph, optional dependencies included, with
`cargo tree --workspace --all-features --edges normal,build --locked`.

The normal and build dependencies, optional ones included, give this order
for the 37 workspace packages. Packages on the same line can be published
in any order.

1. `fipe-base`, `fipe-io`, `tree-sitter-fipe`
2. `fipe-ast`, `fipe-hir`
3. `fipe-lex`, `fipe-value`
4. `fipe-mir`, `fipe-parse`
5. `fipe-codegen-core`, `fipe-compile`, `fipe-embed`, `fipe-format`, `fipe-semantic`
6. `fipe-capture`, `fipe-codegen-llvm`, `fipe-codegen-x64-elf`, `fipe-host-contract`, `fipe-lowering`, `fipe-program`, `fipe-vm`
7. `fipe-check`, `fipe-ffi`
8. `fipe-analysis`, `fipe-library`
9. `fipe-session`
10. `fipe-admit`
11. `fipe-host-runtime`, `fipe-repl-core`
12. `fipe-host`, `fipe-repl`
13. `fipe-host-runner`, `fipe-lsp`
14. `fipe-dap`, `fipe-native`
15. `fipe`, `fipe-native-runtime`

`fipe-ffi` uses `fipe-codegen-x64-elf` and `fipe-codegen-llvm` in its
development graph, so include those edges when rehearsing the full workspace
package set.

`fipe-codegen-x64-elf` and `fipe-codegen-llvm` name `fipe-native` as a
path-only dev-dependency. A versioned edge from either would create a
publish cycle because `fipe-native` depends on `fipe-codegen-x64-elf`,
which has a versioned dev-dependency on `fipe-codegen-llvm`. Cargo omits
`fipe-native` from both published manifests, so neither code generator's archive
can run its tests and doc-tests that need the codec. `fipe-codegen-x64-elf` also uses
`fipe-codegen-llvm` in its development tests.

The order above counts normal and build dependencies only.
Versioned dev-dependencies can name a package on the same or a later
line: `tree-sitter-fipe` (line 1) names `fipe-base`, `fipe-ast`,
`fipe-lex` and `fipe-parse`; `fipe-codegen-x64-elf` (line 6) names
`fipe-codegen-llvm`, `fipe-vm`, `fipe-check`, `fipe-library` and
`fipe-session`; `fipe-codegen-llvm` (line 6) names `fipe-check`;
`fipe-ffi` (line 7) names `fipe-check`; and
`fipe-repl-core` (line 11) names `fipe-host` and `fipe-host-runner`.
`fipe-lsp` (line 13) also names `fipe-host-runner`. `scripts/ci.sh package`
does not exercise the order: it packages the whole workspace in one
`cargo package --workspace` run and compiles the shipped tests with
every unpacked archive patched in, so these dev-dependencies resolve
to the local archives. Confirm that the registry accepts them before
publishing.

Apart from the path-only `fipe-native` dev-dependency, each internal Cargo
dependency carries an exact version and a local path. The checkout uses
the path, and the published manifest uses the registry version. Keep those
versions in sync. A future release must use a new version for any package
whose published contents change; crates.io versions cannot be overwritten.

`fipe-cli` gets no further version.

After publication, substitute the version just published for `VERSION` in
the following checks. Run them from outside the checkout.

```sh
cargo install fipe --version VERSION --locked
cargo install fipe-lsp fipe-dap --version VERSION --locked
```

Create a separate Rust project with `fipe = "=VERSION"` and run the README's
embedding example without path overrides. Native applications also need the
matching [runtime archive](../runtime/native/README.md).

This process publishes Cargo packages. Editor configuration files and the
language specification live in the repository; tree-sitter's npm metadata is
not a Node binding or an npm release procedure.

## Support qualification

Use the [supported floor and target matrix](development.md#compatibility-and-support)
when checking archives. Clean `cargo install --locked` checks the shipped lock;
also check a fresh independent consumer on Rust 1.98.1 with Cargo's explicit
Rust-compatible fallback preference, then compile its resolved graph. Neither
path-only workspace checks nor resolver preference alone prove published package
contents or dependency compatibility. Record offline cache limits. Native
compiler/runtime artifacts require exact Fipe version pairing; Windows and both
macOS architectures still need actual VM/tooling runtime qualification.

## Earlier consumer prerelease proposal

The following `0.2.0-dev.3` proposal records the earlier bounded delivery
scope; it does not define the current `0.2.3-dev` Host development scope.

A bounded `0.2.0-dev.3` delivery can make current embedding and source continuation
available for consumer testing before final `0.2.0` acceptance. Its minimum archive
set is `fipe` followed by `fipe-repl-core`, with the latter's exact dependency on
the same version. Existing direct Session/Machine consumers need only `fipe`;
using `source_continuation` requires the second crate and a consumer-owned change.
No Standard, native runtime, FFI or language-server dependency is required.

All workspace packages inherit one version and exact internal requirements, so
prepare the version and lock coherently even when only these two archives are
selected. A two-package delivery does not publish the remaining eleven packages,
qualify native artifact pairing with an older version, or close final release
and platform gates. The current native/LLVM resource refusal remains unchanged.

Before uploading, retain the reviewed source revision, archive hashes and contents,
normalized registry manifests and exact dependency versions. Rehearse an extracted
archive-only consumer and an independent no_std build; then review the credential
method and explicit upload scope. Record each package's immutable version, archive
hash, acceptance/checksum and index visibility separately. After an interruption,
check registry state before retrying: a timeout does not establish upload failure,
and a published version cannot be overwritten. Publish the core before its exact
query dependency; verify the accepted bytes and clean registry-only consumer before
reporting availability. No upload is authorized by this document.

### Prerelease source migration

The candidate deliberately changes public Rust source APIs from published dev.2:

- Genuine `Value::Resource` and resource classification fields/diagnostics require
  downstream exhaustive matches and struct literals to migrate. Checked Tables
  include private resource identity state; construct them through public defaults
  and checked APIs rather than external full-field literals.
- `Guard`, `Closure` and materialized frame ownership now use iterative drop.
  Owned-field moves, destructuring and struct update can produce E0509; preserve
  owners or use `core::mem::take` for an owned field. See the
  [embedding migration](api/09-embed.md#opaque-resource-references).
- The pending composite API uses `ResourceStep`, `ResourceError` and
  `Machine::pending_resource_type_at`; witnesses prove language identity, not Host
  permission or liveness. A Host still owns its payload and lifecycle ledger.
- Adopting repl-core also requires its current request-token, Start/End/Reset and
  acknowledgment contract, not the old automatic owner assumptions. Its pure
  `source_continuation` query adds no Session construction or I/O.
- `fipe-repl-core` runs lines on the checked path. `Repl` is now
  `Repl<H = ()>`; `Repl::hosted(bool)` is replaced by
  `Repl::with_host(host, offers)` with `OffersOf<H>` (a
  `fn(CheckedDeclarations) -> Result<Offers<'static, H, Reply>, RunError>`), and
  `Repl::answer(&id, |request, tables| reply)` by `Repl::answer(&id)`, which
  passes the host and call to the handler. `Repl::host_mut` reaches the
  host. `complete` takes `&mut self`, and `strict` and `compile_budget` are no
  longer `const`. A refused run writes `not run: <refusal>` and withdraws its
  line with no Start.
- `fipe_repl::Host` is `Host<'a, H>` with `host`, `offers` and `around`
  (`fn(&mut H) -> Result<(), String>`, run before and after each call) in place
  of the `answer` callback; `fipe_repl::run` is generic over `H`.
- Native lowering/object/listing and LLVM module generation return fallible
  results and reject marked programs; this is not resource execution support.

A consumer handoff names the exact registry version, source and archive checksums,
API migration and measured limits. A registry upload does not prove the Reovim
consumer has updated its pins, re-enabled its ignored marked-pipe cases, removed
its workaround or passed grant/stale/cleanup/session checks. Those observations
remain consumer-owned acceptance gates. Final `0.2.0` compatibility, complete
workspace packaging and cross-platform release claims remain separately gated.

### Standalone version-maintenance inventory

A workspace prerelease bump must also review the standalone provider proof lock,
linked-provider example lock and both `.in` manifests under `adaptor/host/ffi`, plus the
custom-host fixture's exact Fipe pin and lock under `tests/fixtures/custom-host`.
Update only matching local package versions and exact pins, preserve external
checksums, and validate each copied/standalone graph with `--locked`. Root workspace
lock success does not establish those independent locks are current. Keep examples
explicit about source patches versus registry availability; an ABI number or a
historical published-version command is not automatically part of this bump.

## 0.2.1 Foundations source migration

Numeric import versions are removed: replace `use text 2` with `use text`.
An import no longer selects an API version; applications must provide matching
Host declarations and implementations. The parser rejects the old spelling.

For Rust AST consumers, `ast::ItemKind::Use` now contains only `names`;
remove construction and matching of its former `version` field. Its names are
`ast::ImportName` values, expanding grouped selections while retaining the
complete target `segments`, selected source `span`, exact segment `parts`, and
optional `alias`. Use `local()` and `binding_span()` for the introduced binding.
`resolve::Import` retains exact module segment spans and a separate alias span
for navigation; its targets continue to identify original declarations. The REPL AST
view and tree-sitter import nodes likewise have no version metadata. This
import syntax shipped in `0.2.1`.

Import dependency discovery now follows earlier aliases. Rust consumers can use
`resolve::imported_modules` for lexical dependency roots without performing I/O.
`resolve::Import::root` retains the resolved initialization dependency before
following public child bindings; `module` remains the final imported module.
LSP's `loader::uses` now yields owned module names because an alias can name a
root whose spelling is elsewhere in the source.

Child imports are now explicit: in `feature.fipe`, write `use self.helper`
(or `pub use self.helper`) for `feature/helper.fipe`. Bare imports retain
Host/root lookup; there is no implicit companion search or sibling fallback.
Groups and aliases compose with the prefix. `self` is not bound locally.

Hosts supplying file modules use canonical child keys `owner.child` and pass
an owner to `check::check_at` or `resolve::resolve_partial_at` for an entry file.
The original `check`/`resolve_partial` APIs retain no file context.
`analysis::Sources::current_file` also supplies this context. The pure helper
`resolve::module_key` maps a lexical root from `imported_modules` to its one
selected file identity, returning None for `self.child` without an owner.
Anonymous Session input therefore rejects `self.child`; loaded files request
children by canonical key. Filesystem Hosts, LSP and DAP resolve bare file roots
beside their entry document. REPL `:load` preserves the original path for child
lookup, including when it normalizes a filename into a binding name.

Resolution now exposes exact source segments through `Resolved::references`.
Each `Reference` retains its original runtime `target` and an optional `Alias`
identified by source `origin` and declaration `site`. Use that provenance for
editor renames: `use lib.x as x` creates an explicit alias even though its
spelling and runtime target match the original. Public aliases preserve their
source binding through re-export chains; a downstream explicit `as` introduces
another binding. Runtime targets, nominal types and initialization identities
retain their existing meanings.

Documentation ownership changes in Foundations. The first `##` block before
code is module documentation, ignoring leading blank lines and ordinary comments
(including a shebang). A physical blank line ends a block; use an empty `##`
line for a paragraph within a block. For first-definition docs without module
prose, write an empty module block `##`, a blank line, then the definition docs.
Replace the retired module marker `##!` with `##`; otherwise its `!` becomes
literal documentation text. Leading definition docs in existing files need the
empty module block to retain their ownership.

Rust consumers must remove matches on `token::Kind::InnerDoc` and
`parse::Reason::InnerDocPosition`. Use `parse::parse_line` or
`parse::parse_partial_line` for interactive input whose leading docs belong to
a definition; file parsers retain module ownership. The Session uses this
distinction automatically. `ast::Module::documentation_at` exposes owned
definition documentation without inheriting module prose.

AST `doc` fields now contain `Option<documentation::Text>` rather than
`Option<String>`. Existing `.as_deref()` readers still get `Option<&str>`;
construct synthetic prose with `Text::from(string)` or `string.into()`.
Use `.text` when consuming or editing the owned String. Replace or clear
`.lines` after editing text so old source positions are not reused.

`lex::Lexed` gains `doc_lines`, one content range per Doc token. Preserve this
field when forwarding lexer output or shifting source coordinates. Hand-built
Lexed values without Doc tokens use an empty vector; Doc tokens require valid
matching content ranges or parsing returns `InvalidTokenStream`.
`Kind::Doc(String)` stays unchanged. `Text::source_span`, `source_offset` and
`text_offset` map normalized documentation locations to original source;
`Module::documentation_blocks` exposes the actual syntax owners for tools.

`Resolved::documentation_links` retains source spans, targets and separate link
errors. Successful link segments also occur in `Resolved::references`, with the
same alias provenance as code; source tools should include them in renames.
`documentation_uses` reports documentation ranges without pretending they are
program AST nodes. Link failures do not reject the program.

`Typed` gains `documentation`, a vector of checked value-member link records
with per-segment original spans, optional `(Origin, Span)` implementation
sites and separate issues. Struct literals using `..Typed::default()` need no
change. Tools should use these destinations instead of inferring implementations
from displayed types.
`infer::infer_declared_documentation` checks admitted supplied namespaces in
their actual home. LSP `Analysis::definitions_at` includes these member tails;
resolver targets and head/alias rename identities retain their existing meaning.

Qualified file-type paths now require their module binding. After
`use library.Item`, write `Item`; after `use library as alias`, write
`alias.Item`. Import `library` itself to use `library.Item`. Selected imports
and aliases no longer recover the original file root in type positions.
Host declaration sources retain their supplied namespace qualification.


The additive `fipe doc FILE -o DIR` command now generates checked public Markdown
API pages, retaining rich logical documentation and canonical symbol destinations.
Choose a fresh output directory; existing paths are refused rather than replaced.
It does not execute programs/examples, publish a site, copy linked assets, or
select parameter layout defaults. See the [CLI artifact contract](../client/fipe/README.md#generate-markdown-api-documentation).
