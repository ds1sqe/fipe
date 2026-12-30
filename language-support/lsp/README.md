# fipe-lsp

A language server for Fipe, speaking the Language Server Protocol over
stdio. It analyses documents; it never runs a program. The server uses
the pipeline crates directly: they do every stage (lexing, parsing,
resolution, inference, checks) and the server presents what they
answer.

## Build and run

```sh
cd language-support/lsp
cargo build --locked --offline --release
../../target/release/fipe-lsp --host ../../tests/fixtures/host
```

`--host <dir>` names the directory of the host's declaration files
(`commands.fipe` and one file per host module). A dotted filename such as
`text.open.fipe` registers the nested host module `text.open`; its parent
namespace is created automatically. A client may name it
instead in `initializationOptions` as `{"host": "<dir>"}`. File
modules (`use geometry`) are `geometry.fipe` beside the entry document;
`use self.geometry` selects `entry/geometry.fipe` for `entry.fipe`, recursively.
An explicit child never falls back to a bare root or Host module. Aliases,
groups and `pub use` compose with `self.`. Loaded child keys preserve the
owning file identity. Sources are read from the editor's open buffers first,
then from disk.

Documentation symbol links such as `` [`Type`] ``, `` [`function`] `` and
`` [`module.Type.field`] `` support go-to-definition and references. Resolution
preserves import aliases and original module identities; renaming an alias also
updates its explicit documentation links. Inline/fenced code stays literal.
Foreign private members remain inaccessible. Hover presents attached Markdown
outside the signature/type code fence and makes resolved symbol links clickable.
Literal examples, ordinary links and unresolved symbols retain their text.
Destinations use escaped source URIs with a one-based `#Lline,column` fragment;
the client's Markdown viewer determines fragment navigation. Both the doc owner
and target pass the existing source checks, including selected-declaration-file stale
buffer/disk guards. Typed navigation of value-instance member tails is still
under implementation.

The external dependencies are `lsp-types`, `serde` and `serde_json`.
The transport (Content-Length framing, one thread, no async runtime) is
written in the package. The server uses `fipe-host` to load formatter settings.
Neither `fipe` nor any pipeline crate depends on the server.

The server follows the protocol's lifecycle: a request before
`initialize` is refused (-32002), as is a second `initialize` and any
request after `shutdown` (-32600); `exit` ends the process with 0
after `shutdown` and 1 without it. A message that is not JSON is
answered with -32700, and one longer than 64 MiB is dropped unread and
answered the same way; the server goes on. Documents synchronize
incrementally. Each document is analysed once per change and the
analysis serves every request until the next change; a change to an
open document republishes the other open documents that use it, and
`workspace/didChangeWatchedFiles` re-analyses everything, for files
changed on disk.

## Request errors

A refused request keeps its JSON-RPC `id` and numeric `error.code`.
The `error.message` field gives the cause, for example
`error[CLI132] cli.lsp.not-initialized: the server is not initialized`.
Run `fipe help error CLI132` or `fipe help error cli.lsp.not-initialized`
for the rule and a suggested correction. A successful query can still
return `null` when there is no result.

Initialization lists host directory problems and declaration errors in
order. Paths in refused requests show line endings as escapes and,
except on Windows, double literal backslashes. The units of a source
position depend on where it appears.

- In an initialization error for a host or selected declaration file,
  lines start at one and columns count UTF-8 bytes from one.
- Formatting reports the same causes as `fipe fmt` for the open script.
  Lines start at one and columns count Unicode scalar values from one.
- Published diagnostic ranges and text edits count lines and columns
  from zero. Columns count UTF-8 bytes or UTF-16 code units, as agreed
  during initialization.

For example, the `)` in `pub u = "é 🌱" + )` is at `1:21` in a declaration
error and `1:17` in a formatting error. Its published range starts on
line 0 at character 20 in UTF-8 or 17 in UTF-16.

Rust callers can use `fipe_lsp::serve_with_entry` to obtain a transport
error's catalogue entry alongside the original I/O error. Like
`fipe_lsp::serve`, it sends request errors to the client.

## Offline declaration file inputs

Editors can explicitly select declaration-only `.fipi` sources during initialization:

```json
{
  "initializationOptions": {
    "declarations": [
      { "module": "demo.math", "path": "/absolute/declarations/arithmetic.fipi" }
    ]
  }
}
```

Each entry uses an explicit dotted module identity and an absolute native filesystem
path ending in `.fipi`; paths are not URIs and have no tilde/environment expansion.
The basename does not choose identity. List dependencies first: legacy `host`
declarations load first, then declaration files in the supplied order. The existing host
directory scan still loads only `.fipe`. Missing `declarations` or an empty list keeps
the existing behavior. The setting was named `interfaces` before; a request that
still sends that key is refused with CLI137, which names `declarations`.

Selection is atomic. Duplicate explicitly selected modules, including conflicts
with legacy host sources or repeated identical module/path entries, fail with both source paths.
Synthesized namespace parents are not selected sources. Invalid configuration,
read/UTF-8 failures and declaration errors return initialize error -32602 with
module/path context and source line/column when available. Failed initialization
leaves the server waiting (-32002 for analysis requests); a corrected initialize
request may retry, though editor retry behavior varies. A missing or invalid
selected declaration file never falls back to a sibling implementation or provider.

Declaration files use existing host declaration syntax, including written constants,
defaults, type limits and impls. Editing/checking needs no provider binary, native
loading, build/generator execution, SDK or device. Existing bounded pure checking
is allowed; runtime-dependent defaults remain runtime work. Hover/completion and
definition use the selected text, with exact Unicode/line-ending spans and actual
`.fipi` paths; definition URIs use the existing canonical path behavior.

The selected module/path list stays fixed until a new server is initialized.
Selected `didOpen`/`didChange`/`didClose` and `workspace/didChangeWatchedFiles` events
reload the entire declaration file batch atomically, using open text before disk. Full
and incremental edits use the negotiated position encoding. Closing a buffer
returns to disk; a watched event cannot overwrite unsaved text. Legacy host
sources stay frozen. Clients must send document/watcher notifications; this server
does not dynamically register filesystem watchers.

A failed reload retains every last accepted declaration/source and reports the
failure on the selected source. All ordinary open clients also receive an error
warning that last accepted metadata is in use. Repair clears those diagnostics.
Hover/completion can continue from that visibly marked metadata, but navigation
to all selected declaration files is suppressed until the batch is valid. Without an
open buffer, a disk edit before its watcher event also suppresses stale locations.
With a matching accepted open buffer, navigation targets that buffer even if its
disk file was deleted.

Events recognize only each original selected path and its canonical path captured
at initialization, using the existing file-URI decoder (including percent escapes).
Both open spellings must have identical text; conflicting buffers fail until they
agree or one closes. Original open URI wins when both agree, then canonical open
URI; disk-only locations use the original path with matching text. Other symlink
aliases are not discovered. Retargeting a symlink requires a new server/selection;
delete/recreate at the same target is supported. Renaming or creating unselected
files cannot change module selection. Windows URI/watcher behavior still needs
its platform qualification.

Selected declaration buffers bypass ordinary script diagnostics. Client documents
use their admitted metadata; semantic features and formatting *inside* selected
`.fipi` buffers remain unavailable. These protocol guarantees do not establish a
real editor's watcher configuration or full declaration-file authoring support.

This text-only input carries existing unmarked data declarations. It does not
infer resources from opaque types, import resource-bearing artifact metadata,
load libraries, or establish runtime artifact identity/authority. Typed resource
classification and its preservation require the shared resource contract.

## Clients

- Neovim: the module `language-support/editor/nvim` (its README) for your own
  config. `editor/init.lua` is a config of that module alone, without
  the debug adapter (`nvim -u language-support/lsp/editor/init.lua`; `FIPE_LSP`
  and `FIPE_HOST` override the server and host paths).
- Helix: `editor/languages.toml`, to merge into your
  `languages.toml` with your paths; `language-support/editor/helix` (its README)
  joins it with the grammar and has the smoke (hover, definition and
  a diagnostic, in Helix 25.07).

## Explicit formatting layouts

Set `initializationOptions.formatting` to select the same options as `fipe fmt`:

```json
{
  "docs": "staircase-named",
  "signature": "shared",
  "fields": "value-end",
  "body": "expanded",
  "pipes": "indented",
  "width": 100
}
```

The object is optional. Supported values are listed in the
[CLI formatting options](../../client/fipe/README.md). Unknown keys/styles, invalid types and
widths outside 1..4096 are rejected during initialization. Without explicit options,
the selected shared-column/staircase-named/value-end/expanded/indented defaults
apply at width 100. For file URIs, the nearest ancestor `fipefmt.yaml` supplies the
same configuration as the CLI. Only explicitly supplied initialization keys
override it; omitted keys retain the file/default value. The file is read on each
formatting request, so edits take effect without restarting. Invalid file settings
fail the request without returning edits. Non-file documents use defaults plus
initialization overrides and do not search the filesystem.
The formatter checks syntax preservation and does not resolve or execute code.
The optional `docs` setting has the same rich parameter-body conversion, complete
identity fallback and first-definition framing as the CLI. Both staircase styles
are supported. Reparsed output supplies the new symbol-link and parameter locations;
the editor does not reuse offsets from the original layout.
Ordinary LSP formatting uses Script input context. Selected declaration file formatting
remains unavailable; the CLI's explicit declaration input role does not expand
editor support for declaration files.

## Actions

| Request | What it does |
| --- | --- |
| diagnostics | on every open and change, from `check`: syntax errors first, then the diagnostics of the rest of the file; a used file's errors are shown once at its `use`, and what the file's own errors cause in the document is not repeated |
| definition | locals, the module's names, names from file modules, host and prelude declarations (the prelude is written once to a file under the system's temporary directory, since it has none), a type member (`Point.origin`) and a value's field or member (`p.dist`, `self.v`) by the head's type; on a `use` segment, the module's file or the imported name's declaration |
| references | uses in the document and its imported graph, plus importing root documents for public names; explicit aliases have their own references and include their alias declaration when asked |
| hover | a binding's inferred scheme, an expression's or a pattern's type, a declared name in an item (type, constructor, field, impl member) with its docs, a flag's spot with its doc line, or a host or prelude declaration with its docs; on a `use` segment, the module or the imported declaration |
| completion | after `use`, after `.`, on a flag (`-label`, `-label=` for a non-Bool spot), at a flag's value (the names in scope), and the names in scope; nothing inside a quote, a comment or a doc |
| rename | exact source segments across the document and importing module graphs; aliases, including same-spelled aliases, rename separately from original declarations; public aliases follow re-export chains while downstream explicit aliases retain their names |
| formatting | the shared syntax formatter with explicit optional parameter-doc/signature/field/body/pipe layouts; selected defaults and nearest fipefmt.yaml; CRLF files keep CRLF |
| signature help | on a space or `(` after a command with labeled spots (a host command, a module's function, a prelude or document function): one signature `name (label: type)…`, each spot a parameter with its doc line; the active spot is the first the checker left open at that call, else the count of operands written |
| document symbols | the top-level bindings (functions by their scheme), signature-only declarations and types with their fields and constructors, hierarchical |
| workspace symbols | the same symbols of every open document and the file modules beside them, matched by the query's characters in order, ignoring case |
| inlay hints | an unannotated binding's scheme after its name (`: Integer`); `initializationOptions.inlayHints = false` turns them off |
| code actions | on an unknown name (RES003, RES004), `Import \`m.name\`` for each host module or sibling file exporting it, inserted after the last `use`; on an unannotated binding, `Annotate \`name: scheme\``, offered only when the document checks with it; `fipe-semantic`'s suggestions as quick fixes: double the parentheses where both call readings bind, and `\|\|` or `\|:` where an outcome enters a text place (TYP008); a request names its diagnostics by `data.id` or `code`, and one with neither gets no such fix |

Positions are UTF-8 when the client offers it, UTF-16 otherwise.

Each published diagnostic has a dotted `code` and a matching catalogue
id in `data.id`. For example, `analysis.input` (`ANA001`) reports a
source map problem. The server uses the default analysis limits.
`host.configuration` (`HST019`) covers host loading and imported file
read errors. Look up either key with `fipe help error`.

Selected declaration file errors name the path, repeated module, read problem,
different open texts or changed target. Declaration errors keep their own
codes, locations and messages. On a refused reload, the selected source
gets each diagnostic in order. Each ordinary open document gets one
notice with the first cause and the count of any additional errors.
A successful reload clears the notices.

What the actions do not do:

- Formatting refuses lexical or syntax errors and any result whose tokens
  would change parsed meaning. The existing layout keeps author line breaks;
  explicit layout choices may move them after validating the resulting syntax.
- Completion after a dot re-checks the document with the half-typed
  member removed, once per request: as costly as a full check.
- Definition of a member chain longer than one member answers nothing:
  only the head's type is known.
- Rename refuses direct prelude, host, command, session-line and module
  names, and fields or members. An explicit alias such as `tools` in
  `use demo.math as tools` can be renamed even when a declaration file selection
  supplies the module name. Supply exactly one name segment, with no
  extra spacing, line endings or comments. Keep the initial case and
  avoid existing names in affected files. A module alias cannot become
  `self`, which selects child imports.
- A lone `_` in place of a name pattern discards the binding. For
  example, rename `n` in `n = 4` or `n => n + 1` to `_v` to keep it.
  An explicit alias for a value or module and a parameter with a
  default can still be named `_`.
- Starting at a declaration, an import or a use, rename follows the
  selected name to the file that declares it. For a public alias this
  is the file that introduces the alias. Rename follows companion owners
  to the root directory, examines its `.fipe` root documents (including
  open buffers), and follows their imported graphs. Both paths recorded
  for a selected declaration file stay outside script edits and conflict checks,
  even if its canonical path ends in `.fipe`. A script can load that
  file as a module. Its imports and uses must still resolve in the
  last accepted text. If any would need to change, rename returns
  `CLI147`. A client can still rename its own explicit alias. For
  example, in `pub use sun.Spark as Known`, a script can rename
  `Known` and its use in `bridge.Known.answer` even when the host
  declares `Spark`. Rename uses the open text
  and URI for each script. If several buffers name one file, the
  request's own buffer takes priority. For other files, the server
  prefers the URI it generates, then the first matching URI in sorted
  order. Other workspace operations retain their document/import/sibling
  scope.
- If a file that needs an edit has no exact file URI, rename returns
  `CLI155` without edits. Give the file a name the editor can open,
  update references to that path and try again.
- A record type and its constructor share a declaration and change
  together. In `pub type Light { Light, Dark }` the type and constructor
  have separate declarations. A single `use lib.Light` can import both.
  In `lib.Light.answer`, `Light` names the type that declares `answer`.
  This also holds in `lib.Light.answer.item`, where `item` is a field
  of the result. The member and field themselves stay outside rename.
  If only one is used, selecting `Light` in the import renames that
  declaration. One explicit alias for both declarations can still be
  renamed for both uses. Two separate aliases spelled `Known` can
  refer to a type and a constructor from different modules.
- When one import needs both declarations, renaming just one returns
  `CLI156` without edits. Replace `use lib.Light` with `use lib` and
  write `p: lib.Light = lib.Light`. Select the first `Light` on that
  line for the type or the second for the constructor. Check users of
  a public import too. For example, if `bridge.fipe` exports both
  through `pub use lib.Light`, change it to `pub use lib`. In each
  client replace `use bridge.Light` with `use bridge.lib` and qualify
  the uses with `lib.` before trying the rename again.
- A field label in a record expression or pattern never selects the
  record type. The cursor on the label of `Point { answer: answer }`
  gets `CLI146`. In `Point { answer }` one word is both the field and
  the value or binding. A cursor on it gets `CLI157` for every
  replacement, and so does any other rename whose edits would include
  such a word, in any affected file; when the word is not at the cursor,
  that reply names the file and the line and column of the word, which
  can be in another script.
  Same-spelling requests from a value or binding keep their edits.
  Write both names, as in
  `Point { answer: answer, .. } = make` or `Point { answer: answer }`,
  then rename the name after the colon. The label stays and the program
  prints the same result.
- Signature help knows labeled spots only: a function of bare spots
  answers nothing. Inlay hints and the annotation action write the
  scheme as `fipe-semantic` spells it, with its variables and obligations.

## Checks

```sh
cargo fmt --check
cargo test --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings \
  -D clippy::all -D clippy::pedantic -D clippy::nursery
RUSTDOCFLAGS="-D warnings" cargo doc --locked --offline --no-deps
sh editor/smoke.sh      # the headless Neovim smoke
```

The smoke builds the release server and runs Neovim with
`editor/init.lua` and every XDG directory under a scratch directory,
so it reads no user configuration or data. It opens
`05-modules.fipe`, sees a located check error after an edit and its
clearing, jumps to the definition of a used module's type in
`geometry.fipe`, and exits 0; any failed step exits 1.

## Command discovery

```sh
fipe-lsp --version
fipe-lsp --help
fipe-lsp -h
```

`--version` prints `fipe-lsp <package-version>` and exits successfully.
Help prints usage and exits successfully. These commands take no protocol input
and run before a session starts. Version accepts no extra operands.
Help accepts no extra operands. An unexpected argument or a missing
`--host` value prints usage and the reason on stderr and exits 1.
Ordinary stdio launches emit no discovery banner.

The command name and every argument must be Unicode text. The server
checks this before reading files or protocol input. On Linux the shell
status for a non-UTF-8 argument or a failed command print is 101 in a
development build and 134 in a workspace release build. If stderr is
available, a failed help or version print reports `CLI026`. Protocol
read and write errors have their own labels and exit 1 when reported.

An explicitly selected legacy host must be a readable directory of UTF-8
`.fipe` declarations. An empty directory is valid. Missing `--host` operands
exit with usage before protocol input. During initialization, omitted `host`
keeps the command-line selection; a present value must be a nonempty string.
Relative paths use the server process working directory. Directory, read and
located declaration errors return `-32602` and leave initialization waiting,
so a corrected `host` can be retried (and can override a bad command-line path).
Successful legacy selections remain frozen; existing `.fipi` reload behavior
is unchanged. No native provider is loaded.

Formatting shares `fipe_format::format::format` with `fipe fmt`; the existing public
`fipe_lsp::format::format` import forwards to it. Formatting needs valid syntax,
not resolved names or successful typechecking. Transformations changing token
content are refused, including unsafe mixed-newline quoted content. Ordinary
comment trailing whitespace is trimmed; doc-token trailing spaces are preserved.
Selected `.fipi` buffers remain unavailable for formatting.

Selected offline `.fipi` declarations retain resource classification across valid edits and last-good recovery. Loading metadata does not execute a provider or inspect live resource values.


## Header and body limits

Headers are limited to 8192 bytes per line and 32768 bytes per header section,
including LF/CRLF terminators and the empty separator. Inter-frame blank lines
also count toward the section limit. Exactly-at-limit headers are accepted; an
over-limit header ends input with an `InvalidData` error, without reading its
body or trying to find a later frame. These are Fipe limits, not protocol-standard
limits. The server reports the framing error on stderr and exits 1.

The existing body limit is 64 MiB; oversized-body handling and malformed-JSON
recovery remain distinct from fatal header overflow. Byte limits do not impose a
wall-clock deadline on a peer that stops sending. External supervisors own process
deadlines and cleanup. No general arbitrary-stream resynchronization is promised.
