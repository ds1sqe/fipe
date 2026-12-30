# fipe

The `fipe` command: Fipe scripts on this machine, through the std host
([`adaptor/host/host/README.md`](../../adaptor/host/host/README.md) is the contract: the
declarations, the sink policy, input, exit codes and write roots).

```sh
fipe run FILE [--budget N] [--allow-write DIR]... [-- ARG...]
fipe run FILE --host-profile standard [--budget N] [-- [ARG...]]
fipe run FILE --host-profile standard [--budget N] --no-args [--]
fipe run FILE --host-profile none [--budget N] [--]
fipe check FILE...
fipe doc FILE -o DIR [--host-profile legacy|standard|none]
fipe interface --package NAME --export PATH... [--previous FILE] [--force] [--host-profile standard|none] -o FILE
fipe interface --check FILE --package NAME --revision N [--host-profile standard|none]
fipe interface --show FILE
fipe test FILE [--budget N] [--compile-budget N] [--host none|standard] [--host-profile legacy|standard|none]
fipe repl [--strict] [--budget N] [--compile-budget N] [--allow-write DIR]...
fipe repl --host-profile standard [--no-args] [--strict] [--budget N] [--compile-budget N]
fipe repl --host-profile none [--strict] [--budget N] [--compile-budget N]
fipe build FILE -o EXE [--runtime LIB] [--llvm]
fipe help
fipe help error [ID|CODE]
```

`run` loads the script and the file modules it `use`s beside it, checks
the unit against the std host's declarations, proves the whole run
against the std host's handler table
([runtime admission](../../Documentation/runtime-admission.md)) and only
then runs it: the success output to stdout and the error output to
stderr as the run goes, stdin as host input when the last line takes
it, the arguments after `--` as `cli.args`, `--budget` the VM's charge
units (unbounded otherwise). Exit 0 a value, 1 an `Err` value or a
Fault, 2 when the script could not run: it does not check (each
check error as `FILE:LINE:COLUMN: error[ID] code: reason`), admission refuses
it, or its input is refused. A refused script makes no effect and writes only its
refusal; admission reads stdin only after the run is proved. A run
admission cannot prove is reported as

```text
the run is not admitted for FILE: error[ID] code: <why>
```

`FILE` is the entry path as run context. Control characters and line
separators in this path appear as escapes. Admission locators cannot prove
source ownership, so no line, column or source fragment is shown, even
when the refusal comes from the entry file. The script is never run some
other way.

The entry is the file `FILE` the caller names. A file module may be named
`main` beside it, and it loads and runs like a module of any other name
([specification](../../Documentation/spec/09-host.md#the-entry)).

With the default `legacy` profile, `run`, `check` and `build` open the
source paths as supplied by the operating system. Both `run` and `repl`
use each `--allow-write` directory the same way. Arguments after `--`
are text for the script. In `cli.args`, each sequence outside UTF-8
becomes the replacement character U+FFFD.

Source diagnostics leave spaces and printable Unicode in place. They
escape controls and line separators, and double literal backslashes
except in Windows paths. On Unix, the byte FF appears as `\xff`, a literal backslash followed
by `xff` appears as `\\xff`, and U+FFFD appears as `�`. A line feed
appears as `\n` and a backslash followed by `n` as `\\n`.

For `run`, `check`, `build` and `repl`, `--host-profile standard` and
`--host-profile none` require UTF-8 arguments before loading. The `doc`
and `test` commands keep OS paths with every profile. With `--host-profile standard`,
the script can use `std.env`. Arguments after `--` supply the list for
`env.args ()`. Without arguments it returns `Ok []`. With `--no-args`
it returns `Err Unavailable`, so leave the list empty. With
`--host-profile none`, omit both `--no-args` and script arguments.
A trailing `--` by itself supplies no arguments in any of these forms.

On Linux with `env -S`, an executable script can start with
`#!/usr/bin/env -S fipe run` (`fipe` must be on `PATH`). Set its executable
permission and invoke the file directly. The formatter preserves the shebang
on the first line. Leading shebangs, ordinary comments and blank lines do not
prevent the first `##` block from documenting the module.

`check` checks each file the same way and prints nothing for one that
checks: exit 0 when all do, 1 when one does not, 2 when one cannot be
read or the usage is wrong.

`repl` is `fipe-repl` ([`client/repl/README.md`](../repl/README.md))
over the std host: each host call is answered on this machine, `put
out` writes to stdout in order with the lines, and a Fault in a
declaration is located under `adaptor/host/host/decl`. Every clock is granted
as `run` grants it; a `sleep` parks its line on the host's timer, and
Ctrl-C is read only once the sleep is due. `:host DIR` still
switches to a directory's declarations, whose calls then Fault.

Both `--host-profile standard` and `--host-profile none` provide
`std.path` with no write root. Only `standard` provides `std.env` and
grants every clock. The first session below gives `Ok []` for
`env.args ()`. The second gives `Err Unavailable`.

```sh
printf 'use std.env\n\nenv.args ()\n\n' | fipe repl --host-profile standard
printf 'use std.env\n\nenv.args ()\n\n' | fipe repl --host-profile standard --no-args
```

`:host DIR` replaces the library with the directory's declarations
alone. Under `standard`, as in `run`, a program that calls `json.parse`
or `json.stringify` from `std.codec.json` is refused before any effect,
as in 0.2.2. The fix is tracked for a later release
([known limits](../../Documentation/runtime-admission.md#known-limits-in-022)).

`build` compiles the script with `fipe-codegen-x64-elf`
([`backend/codegen-x64-elf/README.md`](../../backend/codegen-x64-elf/README.md)) into an x86-64
Linux executable carrying the std host's declarations: run without a
host pipe, it answers through the std host in the process, as `run`
does, with `FIPE_ALLOW_WRITE` (directories separated by `:`) as its
further write roots and its own arguments as `cli.args`. The runtime
archive is `--runtime LIB` or `FIPE_NATIVE_RUNTIME`. With `--llvm` the
object comes from the LLVM backend ([`backend/codegen-llvm`](../../backend/codegen-llvm/README.md)),
LLVM IR compiled by `clang-23`, linked against the same runtime. Exit 0
when built, 1 when it cannot be built or linked, 2 when the script does
not check.

The parent of `EXE` must exist. Each build creates its own temporary
directory there for the object. The LLVM compiler uses another directory
for its IR. If a directory or file path would be too long, the build
tries the system temporary directory (`TMPDIR`) for that step, then a
shorter path to the parent through `/proc` on Linux. Only a file name
too long on its own becomes `x.o` or `x.ll`. The executable
keeps its chosen name. Building `hello` leaves existing `hello.o` and
`hello.ll` files in place, even if compilation or linking fails.

`build` and `check` do not use admission. Every script `run` admits
gives equal stdout, stderr and exit code under `run` and as an
executable from either backend; `tests/cli.rs` holds that for exit 0,
1 and 2.

## Development

```sh
cargo fmt --check
cargo test --locked --offline
cargo test --locked --offline --release
cargo clippy --locked --offline --all-targets -- -D warnings \
  -D clippy::all -D clippy::pedantic -D clippy::nursery
RUSTDOCFLAGS="-D warnings" cargo doc --locked --offline --no-deps
```

The tests build the native runtime with `cargo` and link with `cc`.

## Command discovery

```sh
fipe --version
fipe --help
fipe -h
```

`--version` prints `fipe <package-version>` and exits successfully.
Version accepts no extra operands. Invalid usage exits 2.
`help`, `--help` and `-h` print usage and exit 0. They ignore trailing
arguments except for the `help error` forms below, and `help error` takes
one key at most: `fipe help error TYP004 extra` prints the usage text and
exits 0. These commands take no protocol input and run before a session
starts. Nested command options do not become global discovery options.

## Command output

If the command cannot print its own output, it stops at that write.
A standard output error gives `error[CLI026] cli.stdout` on standard
error when available. A standard error write failure ends the command
without a further message. Earlier output and file changes can remain.

A failed command print exits with status 101 in development. On Unix
builds with `panic = "abort"`, including the workspace release build,
it exits with status 134. The shell status stays the same. Callers
that inspect process termination now see a normal exit in place of
signal 6 on those Unix builds.

Rust may flush buffered standard output at exit. In development this
can deliver a pending line if the reader starts accepting bytes again.
Unix release builds keep a local line buffer. On Linux and macOS they
write through a copy of the output handle when one is available.
Without a copy, an unfinished line can still reach the reader at exit.
For example, if the process runs out of file descriptors after reading
a test file, the reader may see `ok ` before a long path when a full
pipe becomes writable just after the first write error.

The script host and the REPL handle their own streams. A new output
error during an admitted run gives status 1 and preserves any primary
fault. The REPL driver ends with status 2 on an output error. A buffered
prompt can still appear when Rust flushes standard output at exit.

## Explain a diagnostic

When a diagnostic includes `error[TYP004] type.mismatch`, look up either
the ID in brackets or the dotted code that follows it.

```sh
fipe help error TYP004
fipe help error type.mismatch
```

Both commands print the same label, kind and summary, followed by **Why**
and **Fix** paragraphs. The plain text fits 80 columns. Use `fipe help error`
without a key to list the families by ID prefix, code segment and entry
count. Both lookup and listing exit 0 on success. Matching is case-sensitive.
An unknown key prints a message and listing instructions to stderr and exits 2.

## Format source files

`fipe fmt FILE...` formats syntax without running or resolving a script.
`fipe fmt --check FILE...` reports differences without writing. Use `--` before
paths starting with `-`. For a file named `-`, use `./-`. The formatter takes
regular files and leaves standard input alone.

The command writes diagnostics to stderr and leaves stdout empty. A batch
returns the highest status among its files.

| Status | Meaning |
| --- | --- |
| 0 | Formatting succeeded or the check found no difference. |
| 1 | A check found a difference, the source has a lexical or syntax error, or the formatter refused a proposed layout. |
| 2 | An argument, setting or file operation prevented formatting. |

Source errors carry the same positions as `fipe check` in the original text.
A refusal about a proposed layout names the file without a line or column.
For example, `error[CLI060] cli.format-tokens` means that formatting would
change a code token. A check that finds a difference reports
`error[CLI069] cli.format-diff`. Run `fipe help error CLI060` or
`fipe help error CLI069` for advice.

The command and the editor share the following layout settings.
On the command line, use `--KEY=VALUE`.

| Key | Available values |
| --- | --- |
| `docs` | `preserve`, `entries`, `staircase` (positional), `staircase-named`, `beside` |
| `signature` | `shared` (types/arguments/guides in width-fitting columns), `compact`, `preserve`, `aligned` (parameters under input types), `aligned-arrow` (also put the end of `=>` under `=`) |
| `fields` | `preserve`, `value-start`, `name-end`, `value-end` |
| `body` | `preserve`, `compact`, `expanded` |
| `pipes` | `preserve`, `inline`, `aligned` (under the input), `indented` (four spaces beyond it) |
| `width` | Character width from 1 through 4096; shared-column prose wraps, literal Markdown may exceed it |

For example:

```sh
fipe fmt --signature=aligned --fields=value-start --body=expanded --pipes=indented script.fipe
fipe fmt --docs=staircase-named --signature=aligned script.fipe
```

The selected defaults are `signature=shared`, `docs=staircase-named`,
`fields=value-end`, `body=expanded`, `pipes=indented`, and `width=100`.
The type row starts below the binding name. Input types, arguments and staircase
guides share columns; the body starts below `=>` at the argument indentation.
Branch contents indent one level further. Only argument descriptions go below
the signature; definition/return docs, examples and tests stay above.

For `shared`, each input column step is at least the larger of the input type's
character length plus ` -> `, or the argument pattern's length plus one space.
The formatter adds the largest common padding that fits the return type plus `=`,
arguments plus `=>`, and each description's longest indivisible prose unit or
literal Markdown row (including its named-head allowance). Width counts Unicode
scalar values, not display-cell widths. Ordinary prose soft-wraps at spaces;
inline code/links, structural Markdown, hard breaks and fenced code stay intact.
Unrepresentable headers, ambiguous owners, unclosed fences and too-small widths
keep a safe layout instead of changing meaning. Explicit `compact`, `aligned`,
`aligned-arrow` and `preserve` signature styles remain available.

Create a commented configuration with default values and alternative examples:

```sh
fipe fmt --generate-config
```

This standalone command exclusively creates `fipefmt.yaml` in the current
directory; existing files, directories and symlinks are refused. It accepts no
formatting paths/options, loads no configuration and executes no Fipe code.
An incomplete file is left for inspection if writing fails.

For ordinary formatting, the nearest `fipefmt.yaml` in an input file's directory
or an ancestor supplies settings; ancestor files are not merged. Existing input
directories are canonicalized before lookup, so directory symlinks and `..` use
the actual directory ancestry. Missing keys use
the selected defaults. Explicit `--KEY=VALUE` flags override the file. The schema
is one YAML mapping of the keys in the table, with string styles and an integer
width. Unknown or duplicate keys, wrong types, malformed YAML and widths outside
1 through 4096 are errors. The command checks every input's settings before
writing any source files, including settings overridden on the command line.
It then processes files in order. A later read, syntax or write error leaves
earlier changes in place and the command continues with the next file.

```yaml
signature: shared
docs: staircase-named
fields: value-end
body: expanded
pipes: indented
width: 100
```
Optional layouts are checked against both token content and parsed syntax before
writing. Bodies retain their braces, grouping and statements. All five pipe
operators retain their meaning. Alignment groups stop at blank lines/comments;
multiline fields and headers that cannot fit retain a safe layout. Parameters
follow actual lambda heads, including a function returning another function.

`docs` converts parameter documentation between definition entries, either
staircase and comments beside each parameter. Rich Markdown, empty descriptions,
hard-break spaces and links retain their actual argument. With `shared`, fenced
examples move above the signature in their original order and enclosing owner;
the exact fence metadata and executable code stay unchanged. Other signature
styles retain fences inside their argument descriptions.
Module/definition prose and `->` return documentation keep their owners. Formatting
does not execute examples or tests.

Beside placement uses one parameter per row and puts `=>` on a following row.
An undocumented nonfinal row uses an existing line-join backslash where the grammar
needs one. Signature alignment applies when the actual input types and width permit
it; placement never invents parameter names or changes code. Moving docs before the
first definition may add the empty module block `##` and its blank boundary.

An owner with unknown/duplicate attachments or a target that cannot express its
identity keeps its complete layout. For example, unnamed tuple arguments cannot
become named entries, and a canonical body shared by several arms is not copied
into each arm. Bare written constructors retain definition/header distinctions.
This fallback preserves all bodies and examples rather than discarding content.

Use `--declarations` for explicit Host/Prelude/commands declaration input:

```sh
fipe fmt --declarations --docs=entries host.fipe
```

Ordinary formatting treats the input as Script syntax; a role is not inferred
from its filename. Declaration entries require actual public parameter labels.
Without them, header descriptions retain their complete layout. Existing invalid
canonical names keep their invalid admission state rather than becoming valid
merely by moving to a header. The flag selects these documentation constraints;
it does not load, resolve or admit a Host.

Changed regular files are replaced through a sibling temporary with their
original permissions. Symlinks/directories are refused; read-only files can be
checked or left already clean. Earlier successful writes remain if another file
fails. Replacement changes the inode (hard-link aliases retain old contents);
ACLs/extended attributes, crash durability and concurrent-writer exclusion are
not guaranteed. Paths retain exact OS bytes. Literal/doc token content is kept;
ordinary comment alignment/content is kept with trailing whitespace trimmed.


## Export Standard declarations

`fipe host-declarations DIR` writes the Standard host's seven declaration files,
`time_types` and `time_effects` among them, into a fresh directory. Its parent
must already exist. Use the same installed Fipe version for the exporter and
language server, then select that directory explicitly with
`fipe-lsp --host DIR` or your editor's host setting. This exports metadata
only; it does not run a script or load a provider. A destination
starting with `-` must use an explicit relative or absolute spelling, such as
`./-name`; option-like operands are rejected. Custom host selection
replaces this directory, rather than merging with Standard declarations.

The command exits 0 with no output on success, or 2 with a diagnostic on stderr
for invalid arguments or filesystem errors. Existing destinations are refused,
including symlinks; their files are not overwritten. Export is not transactional:
if a later file write fails, the diagnostic identifies the incomplete destination
left in place. Inspect or remove it yourself before retrying into a new directory.
No automatic deletion or durability guarantee is provided.

## Explicit documentation tests

`fipe test FILE [--budget N] [--compile-budget N] [--host none|standard] [--host-profile legacy|standard|none]`
executes only fences whose metadata is exactly the two words `fipe test`.
It visits the entry and reachable file modules once, including all supported
parameter documentation presentations. Examples run in their original module's
private lexical scope; they supply their own function arguments and local setup.
Original file exports and imports remain unchanged. Earlier entry bindings run
as setup, but earlier standalone entry expressions do not run.

````fipe
## Divide two numbers.
## - numerator: Dividend.
## - denominator: Nonzero divisor.
## -> Quotient.
## ```fipe
## divide 8.0 2.0
## ```
## ```fipe test
## (divide 8.0 2.0) == 4.0
## ```
pub divide: F64 -> F64 -> F64 = numerator denominator => numerator / denominator
````

Only the actual builtin Bool `True` passes. False, non-Bool values, missing final
expressions, malformed or unclosed tests, checking errors and runtime faults
fail. Each case receives a fresh checker, VM and Host state. The report identifies
both the owning fence and the actual failing source, then continues independent
cases. Exit 0 means all selected tests passed (also for a clear zero-test report),
1 means tests failed, and 2 means usage, source-read or setup failure.

`ok` lines and the pass and fail counts go to standard output. The
`FAIL` heading on standard error names the opening fence. Each diagnostic
below it carries its own ID and code. For example, `False` on the next
line of a test in `example.fipe` gives

```text
FAIL example.fipe:1:4
example.fipe:2:4: error[CLI037] cli.test-false: test returned Bool false
```

Use `fipe help error CLI037` or `fipe help error cli.test-false` for
the same explanation. A check or run error keeps its own code and
source position. This includes an import in the example, an earlier
binding in the owner and a call in another file. Diagnostic paths use
the spelling described above. The path on a passing `ok` line keeps
its ordinary spelling. Captured program output follows the diagnostic
with its original tabs and line endings.

`--host-profile` selects sources for checking, as it does for `doc`.
`--host` selects who answers calls during each example. Give the source
selection once. If a budget or `--host` is repeated, its last value applies.
The default `--host none` refuses Host calls. Explicit `--host standard` uses the
existing Standard policy with a fresh temporary working directory per case;
it never changes the process working directory or redirects source loading there.
This policy permits reads and explicit external effects; it is neither a read
sandbox nor a transaction, and those external effects are not rolled back.
Runtime and per-evaluation compile budgets default to 1048576 steps each. They
bound their existing counters, not all frontend work or blocking Host I/O; there
is no hard wall-time guarantee. Parsing, normal run/check, formatting, editor help
and documentation rendering never execute these fences.
If the host cannot remove a case directory, `CLI041` identifies the
directory and the test result stands.

## Write and check an interface file

`fipe interface` writes the `.fipei` file of the library a source profile
holds, and checks such a file against that library. It covers the libraries
of the `standard` and `none` profiles, not the files of a program: a
program's own modules are not a package and have no `.fipei` yet, and no
command reads a `.fipei` to check a program: `--check` compares a file with
the profile's library and nothing else. The
profile is `standard` unless `--host-profile none` says otherwise. This is
unlike `fipe run`, `check` and `doc`, which default to `legacy`: `legacy` has
no library, so a default of `legacy` would only ever be refused, and `standard`
is the profile whose `std` holds every module (`std.path`, `std.codec`,
`std.env`, `std.time`). `legacy` is refused.

```sh
fipe interface --package std --export std.path.join --export std.path.parse -o std.fipei
fipe interface --check std.fipei --package std --revision 1
fipe interface --check std.fipei --package std --revision 2
```

The write names the package with `--package` and each public name with a
repeated `--export` (`module.member` or `module.Type.member`; the command
does not list a module's names itself). It prints nothing and exits 0. The
file is written to a temporary file in the output's directory and renamed, so
the output is whole or untouched and no temporary file stays. An existing
`-o FILE` is replaced only when `--previous` names that same file, which makes
the new file its next revision (the same exports give the same bytes), or
when `--force` is given. `--previous FILE` may also name another file to
continue from, with `-o` naming a new one. When neither allows a replacement,
the finished temporary file is linked to the output, which fails if the
output exists, so two writers of one new path cannot replace each other: one
succeeds and the other gets `CLI166`. A directory at the output path is never
replaced (`CLI168`). An output that is a symbolic link is replaced by a
regular file and the link's target keeps its bytes; the new file has the
default mode of a new file (0666 less the umask, usually 644), not the old
file's mode.

The check reads FILE and asks `fipe_library::prepare_paired` whether it
belongs to the profile's library at that package and revision. It prints
nothing and exits 0 when it does. When it does not, it prints the catalogue
entry of the cause and exits 1; the third command above prints:

```text
std.fipei: error[ART019] artifact.pair-revision: interface revision differs from the one asked for
```

A file that is not a `.fipei`, one with a changed byte, one of another
package, and one written under the other profile each print their own `ART`
entry (`fipe help error ART019`). Wrong use (a missing `-o`, `--package` or
`--export`, `--check` with a write option, a `--revision` that is not a
number, the `legacy` profile, a file that cannot be read or written) is a
`CLI` entry and exit 2. [`--show`](#show-an-interface-file) views a file.

### Show an interface file

`fipe interface --show FILE` prints a plain text view of a `.fipei` file. It
reads the file and nothing else: no profile, no library and no source, so it
gives the same text on a machine that has none of them. The view lists, in the
file's own order, the package and its revision, one line per source, and then
each export, a blank line apart. For the file written above:

```text
package std revision 1
source prelude prelude revision 1 digest 792c177e2a284f9d7d358447908cd4323afd0ac69a947c39bd06d282517a699f
source file std revision 1 digest b7154d0ef2941c5dfbfca488c1b700062241dfe1ae0a435e4d01362840f80fb5
source file std.codec revision 1 digest 62bb07b99c146f3a7ce3b07952053f8105eea3370263d4542ecf72e22b2fc4b7
source file std.codec.json revision 1 digest d0cb08e980f9cbf7bfb8589065b082c959b46bc4162a08e2d90eb921361cd604
source file std.codec.json.encoder revision 1 digest 4d7fb33e1395af6d0fd6152fb20ad898b104b5139116ad48d02f3c209c7ec3d6
source file std.codec.json.numbers revision 1 digest 2b12b22a451ffe22bd34e050f35c3047b30aa89e9db9b56257a5de4f93edd4ae
source file std.codec.json.parser revision 1 digest a732a55c2e690ca3ef242c4ba592b3dc3b0784dfb9102da07d9b4bda8beaea66
source file std.env revision 1 digest 6e38ad5fc29231675446458927e7f82e8d1f9a63898c5ef47c98a019c48244c6
source file std.path revision 1 digest 264cc7822ff3419257a09419f483262265cc15fc6b9c27b340e9f628c6ff77f2
source file std.time revision 1 digest 92b9bfe8ddd43970b75480fe154adab36791ddf6cd6489f13c5806c240e204c8
source file std_codec_json_scan revision 1 digest b089da4413f6bc5995781cf3bf48c2dc1214db4a48841fb52a799c807fa5bc56
source file std_codec_json_types revision 1 digest c12f6454951ce1bc00f53719e429d9f19b277047d4cf9484fc1357d72fd8b7f2

export std.path.join
kind value
docs
    ## Append a relative right path, refusing absolute input or oversized output.
declaration
    pub join:
        Path ->                              Path ->                              Result<Path, Error>

export std.path.parse
kind value
docs
    ## Validate text without changing separators, dot components or spelling.
declaration
    pub parse:
        String ->                                                                  Result<Path, Error>
```

A label is at the start of a line: `package`, `source` (origin, name,
revision and the digest in lowercase hex), `export` (the public path), `kind`
(`value`, `type`, `resource-type`, `constructor`, `method` or
`contract-dependency`), `original` (the member's own name, only when the
export is an alias of it), `docs` and `declaration`. The documentation and the
declaration text are printed exactly as stored, each line indented by four
spaces, so a line of the file never reads as a label; a newline in them stays
a newline, and any other control character is shown as an escape such as
`\u{1b}` or `\t`. A value that has no written type shows its whole binding as
its declaration. The view leaves out the members that no export reaches, each
member's list of the members its declaration refers to, and the spans into the
source text; the file holds them and this view does not show them. The layout
is this release's, not a promised format.

Bytes that are not a `.fipei` print the catalogue entry of the cause to
standard error and exit 1, for example `ART010` for a changed byte. A file that
cannot be read, and `--show` with any other option, are `CLI167` and `CLI161`
with exit 2.

## Generate Markdown API documentation

`fipe doc FILE -o DIR [--host-profile legacy|standard|none]` checks the original
entry and its reachable file modules against the selected sources (default
`legacy`), then writes Markdown API pages into a **new** directory.
It never runs the entry, function bodies or example fences, including `fipe test`.
Use `--` before an input path beginning with a dash (put `-o DIR` before `--`).
Paths stay OS strings. Exit 0 means generation and generated-link verification
succeeded, 1 means authoritative graph checking failed, and 2 means invalid
arguments, source reads/parsing, output writes or artifact verification failed.

Pages contain module prose, final public exports, introduced re-export names,
public type structure and written public members. Rich definition, parameter and
return prose is rendered once per logical owner, independent of all four source
presentations. Signatures show written annotations when available; unannotated
bindings show their exported name. Bodies, private structural fields, field
default expressions and private members are omitted. Constructor identity does
not promise that foreign construction is permitted: ordinary field privacy and
constructor rules still apply. Duplicate resolver entries for one nominal identity
produce one card. A syntactic `pub` without a final resolver export creates no
card. Public destructured names share their real owner prose.

The entry is `index.md`; reachable files use `file-HEX.md`, where HEX is lowercase
hexadecimal UTF-8 of the canonical file key, including explicit child owners.
Referenced supplied homes use `prelude.md`, `commands.md` or `host-HEX.md` and retain
their actual declaration identity separately from same-named user files.
Source labels identify canonical homes without embedding absolute source paths.

Every page has explicit anchor `module`. Definition anchors are `KIND-HEXNAME`,
where KIND is `value`, `type`, `constructor` or `module`; constructors append
`-HEXTYPE`. Re-exports prepend `alias-`. Fields use `field-HEXOWNER-HEXNAME`,
with a dotted type/constructor owner for sum fields; members use
`member-HEXTYPE-HEXNAME`. Documented implementation groups use
`implementation-HEXTYPE`. Distinct written implementations append a source-order
number when necessary. Parameter anchors append `-parameter-slot-N` to their
owner; distinct arms append `-arm-N`. Unresolved attachments use
`-parameter-unresolved-N`, preserving their prose and attachment warnings.
Duplicate descriptions append an ordinal. Anchors do not depend on source byte
offsets or a Markdown renderer's automatic heading slugs.

Resolved `` [`symbol`] `` references become links only to precise, public,
rendered destinations. Value-member chains require an issue-free checked final
implementation. Private, unknown, ambiguous, synthetic and unavailable destinations
remain readable, unlinked source spellings. All generated navigation, re-export
and symbol destinations are checked against the **written page bytes**: their
page must be a regular output file and their explicit anchor must occur once.
Ordinary authored Markdown links, code and fences remain literal. The command
does not copy assets or check ordinary authored links such as `[guide](guide.md)`.

An existing output file, directory or symlink is refused without overwriting.
The command creates the directory exclusively and every page with `create_new`.
Its parent must already exist. A later failure reports the actual failed path
and leaves the incomplete new directory for inspection; it never removes it or
unrelated files. The same sources produce identical bytes in fresh directories.
`CLI028` reports a directory creation problem and `CLI029` a page write
problem. `CLI032` identifies a generated link whose anchor is missing
or repeated in the written Markdown. Check for a matching anchor in
the original prose. Source diagnostics keep their language codes and
appear in order, one per line, before any output directory is created.
Markdown generation is explicit: `check`, `run`, `fmt`, editor help and `test`
do not create API pages or change the selected formatting defaults.
