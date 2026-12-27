# fipe-host: the std host

`fipe-host` provides Standard's declarations, policy and handlers in the [layer ownership model](../../../Documentation/architecture.md).
It uses `fipe-host-contract`, `fipe-host-runtime` and pipeline crates directly.
It is optional for application embedding: a custom Host can use `fipe` alone
and supply its own declarations and request replies.

The [std runner](../../../runner/host/README.md) runs scripts against the
host's files, arguments and environment. It supplies the loaders, `Graph`,
and the `HostRun` and `PrepareProfile` extension traits. `fipe run`,
`fipe repl` and a live DAP launch run through it, and a native
executable builds the same offers with `PrepareProfile::checked_declarations`
and `Host::offers`, so one script gives the same bytes and exit code
under each (under `fipe run`, once admission admits it; see
[Guarded runtime](#guarded-runtime)). This README is the host's
documented contract ([host](../../../Documentation/spec/09-host.md)
§Input, output and observation): its declarations, sink policy, input,
exit codes and write roots. The conformance host
(`tests/fixtures/host`, `tests/host/replies.rs`) stays the crate's test
host; the std host keeps its names and value shapes and gives real
answers.

## Declarations

`decl/` holds one file per module, `commands.fipe` for the command
namespace; `fipe_host::sources()` gives them, `commands` first, and
`fipe_host::declarations()` loads them. A path below resolves against
the working directory, or against the innermost `with cwd D` open at the
call (`D` itself resolved against the working directory).

| Name | Shape | Answer |
| --- | --- | --- |
| `ls` | `(path: Src = ./) -> (long: Bool = False) -> (recursive: Bool = False) -> (depth: U64 = 1) -> (name: String = "*") -> Vec<Entry>` | the entries of directory `path` (a file lists itself), by path; `-r` descends `depth` levels; `name` is a pattern of `*` and `?` on the entry name, matching case and a leading dot as written |
| `cat` | `Entry -> String` | the file's text; not UTF-8 or unreadable Faults |
| `find` | `Src -> Maybe<Entry>` | `Just` the entry when the path exists, else `Nothing` |
| `grep` | `(pattern: String) -> String -> String` | the lines holding `pattern`, each with its line feed |
| `rm` | `Src -> Result<(), fs.Error>` | removes a file, a link or an empty directory; a refusal or failure is `Err` |
| `put` | `(to: Sink) -> Vec<U8> -> ()` | `out` writes the success output; a path is created or replaced |
| `append` | `(to: Sink) -> Vec<U8> -> ()` | as `put`, extending the file |
| `out` | `Sink` | the success output; a `String` reads as a `Sink` by its path, so a binding that shadows `out` makes `put out` write a file named by the data |
| `root` | `Rd<sys>` | the resource `/` |
| `Rd` | `U64 -> Rd<api>` | the resource a `sys.lookup` numbered |
| `Src`, `Sink`, `Entry` read | `String -> Result<Self, ParseError>` | a source or sink is its path as written; an entry is the path's, and a missing path Faults, as the conformance host's does |
| `fs.list` | `(dir: Rd<fs>) -> (path: Src) -> (long: Bool = False) -> Vec<Entry>` | `ls` of `path` under `dir`, the entries' paths under `dir` |
| `fs.remove` | `(dir: Rd<fs>) -> (path: Src) -> Result<(), Error>` | `rm` of `path` under `dir` |
| `fs.size` | `Entry -> U64` | the entry's size |
| `sys.lookup` | `(from: Rd<sys>) -> (path: Src) -> U64` | numbers the existing path `path` under `from`; a missing one Faults |
| `text.wrap` | `(width: U64 = 72) -> String -> String` | each line wrapped at word boundaries to `width` |
| `text.trim` | `String -> String` | without surrounding white space |
| `cli.args` | `Vec<String>` | the arguments after the script, in order |
| `cli.env` | `String -> Maybe<String>` | the process environment variable, `Nothing` when unset or not UTF-8 |

`fs.Error` and `cli.Error` are records of one `message`. An `Entry` is
`name` (the last path component), `path` (the listed path as written,
then `/` and the name), `size` in bytes and `age` in whole seconds since
its last modification; every entry carries all four, so `long` changes
nothing. A resource value is its path. A failure that the declared
result cannot carry, such as an unreadable directory, Faults `Host` at
the call with its reason. Nothing else is declared until a script needs
it.

`time_types` and `time_effects`, registered after `decl/`'s files, are
the canonical text of `fipe_host_contract::declarations::time::DECLARATIONS`; a script
names them directly.

| Name | Shape | Answer |
| --- | --- | --- |
| `time_effects.monotonic_now` | `() -> Result<Instant, Error>` | a reading of the host's monotonic clock |
| `time_effects.elapsed` | `Instant -> Instant -> Result<Duration, Error>` | the nanoseconds between two readings, without reading the clock; `Order` when reversed |
| `time_effects.wall_now` | `() -> Result<Timestamp, Error>` | the wall clock in nanoseconds since the Unix epoch |
| `time_effects.sleep` | `Duration -> Result<(), Error>` | waits on an engine timer job until the duration has passed on the monotonic clock: a plain dispatch blocks the run, `HostRun::dispatch` parks the call until `Host::poll` answers it; `Overflow` before any wait when the deadline cannot be held |

Each call is granted by group (`monotonic_now` and `elapsed`, `wall_now`,
`sleep`) through `Host::with_time`. `Host::new` grants none: a call
answers `Err Denied` and reads no clock. `fipe run`, `fipe repl`,
native executables and the debugger's `standard` launch grant all
three; `fipe test` grants none, so no test blocks in `sleep`. A native
build refuses a program whose values carry an `Instant`, at its byte
span, with exit 2.

## Runners

`fipe run`, `fipe repl` and `fipe build` ([`client/fipe`](../../../client/fipe/README.md))
run through `load_checked` + `HostRun::run`, `Host::answer` and a built executable's
in-process host ([`backend/codegen-x64-elf`](../../../backend/codegen-x64-elf/README.md) §Running); a
runner streams the output as the run makes it (`Host::streaming`),
after each host call and at the end. `fipe repl` shows each line's value
as the REPL does and performs its calls here; the sink policy below is
`run`'s and an executable's.

## Write roots

Reads go anywhere the process may read. Writes, appends and removals
stay under the write roots: the canonicalized working directory and
each directory the runner allows (`--allow-write <dir>`). A destination
is inside when its parent directory, with every link and `..` resolved,
is a write root or below one, and its name is a plain name; a `put` or
`append` to an existing link must also resolve inside, while `rm` of a
link removes the link and never its target. A write root itself is
never removed. A destination outside, as `../x`, an absolute path
elsewhere or a link leaving a root, is refused: `Err fs.Error` where the
declaration returns a `Result` (`rm`, `fs.remove`), a `Host` Fault
otherwise (`put`, `append`). The host spawns no process.

On Unix, `fipe run` reuses a script's check from the compilation cache,
in each host profile (`load_checked_cached` + `HostRun::with_cache`):
`FIPE_CACHE_DIR`, else `$XDG_CACHE_HOME/fipe` or `~/.cache/fipe`; an
empty `FIPE_CACHE_DIR` disables it, and a root another user could write
into runs cold. On other platforms every run is cold. A hit gives the
cold result and is charged the cold totals. No write, append or removal
lands at or under the cache root, even inside a write root.

## Sink policy

Each main expression line's value, when its line ends, goes to an output
with a line feed: a `String` as its text, any other value as the
language spells it, a host module's `Error` as its message; `Ok v` and
`Just v` write `v`; `()` and `Nothing` write nothing; `Err e` writes `e`
to the error output. `put out` and
`append out` write their bytes to the success output, in order with the
lines. A Fault writes `fault in <namespace> at <line>:<column>:
error[<ID>] <code>: <reason>` and a line feed to the error output.
The name `main` denotes the script.
A script that does not check writes each check error as
`<file>:<line>:<column>: error[<ID>] <code>: <reason>` to the error
output and does not run.

## Input

Standard input is host input when the script's last line is a function
of one open spot of type `String` (the input as UTF-8 text) or
`Vec<U8>` (its bytes; any spot that lowers to a vector of integers, as
`U8`'s limit is an entry, not a type). A last line that is not a function takes no
input. With several open spots, `fipe run` refuses the script before
reading input and exits 2. For example, a script named `arity.fipe`
ending in `a b => a` prints the following line on stderr.

```text
the run is not admitted for arity.fipe: error[ADM010] admission.input-arity: this function has 2 open spots but input fills exactly one
```

For a single spot of another type, or input the reader cannot read or
decode, the host reports a `Host` Fault at the last line and exits 2
before any effect.

A lambda's parameter has no annotation of its own. When the input's
use leaves its type open, annotate a binding and make it the last line,
as in `count: String -> Natural = text => text | lines | len` then
`count`.

## Exit codes

| Code | When |
| --- | --- |
| 0 | the run ended with a value that is not an `Err` |
| 1 | the run ended with `Err e`, or Faulted |
| 2 | the script could not run: it does not check, admission refuses it, or its input is refused |

## Streaming output failures

`HostRun::run` and `HostRun::run_trusted` flush earlier main lines before performing the next request,
and flush output made by a request before continuing the VM. A newly observed
write or flush failure ends that run with exit1; earlier effects remain and later
request effects are not performed. A primary Fault remains primary. An input
refusal, or reusing a Host whose writers already failed, retains pre-run exit2.

Streaming buffers are consumed before writing. On failure, an unwritten tail and
any unattempted other-stream bytes are discarded; accepted bytes remain visible.
No complete delivery or recoverability is promised. The first error poisons the
whole writer pair: later flushes discard queued bytes and return the same error
without calling either writer, so a partially accepted prefix is never replayed.
Only an explicit `Host::streaming` replacement with new writers repairs the pair;
a new run alone does not. Buffered, nonstreaming observations are unchanged.

Custom streaming drivers using raw `Host::answer` must flush pending lines before
calling it, flush request output afterward, and stop on a flush error. The raw
answer method does not manage that driver checkpoint. CLI REPL rendering and its
fatal adapter path are separately tracked; this is not a whole-REPL output claim.

## Guarded runtime

`HostRun::run` serves the guarded runtime
([runtime admission](../../../Documentation/runtime-admission.md)); `fipe run`
runs every script through it.

- `Host::offers(checked_declarations())` builds an offer for each std
  member. Its handler runs the same body as `Host::answer`. `grep`,
  `text.trim` and `text.wrap` carry only scalars and use the `Scalar`
  transport; every other member carries entries, resources, sinks,
  sequences, `Maybe` or `Result` and uses `Value`.
- `load_checked` reads the same graph as `load` and checks it with
  `Executable::check_script` (`check_at` semantics), returning every
  diagnostic located as `load` locates it.
- `HostRun::run` refuses a known failed stream first, then proves the
  whole run before reading the input once (only for a `String` or
  `Vec<U8>` spot), and only then resets the sink. A refusal exits 2 with
  no effect and nothing else written; pending sink output is preserved
  without being flushed. A reader or output refusal points to the
  last line. For example, when line 2 takes text and the input contains
  a byte that cannot appear in UTF-8, the runner writes
  `fault in main at 2:1: error[HST008] host.input-utf8: host: the input is not UTF-8 text`.
  An admission refusal names the entry path, as in this example.

  ```text
  the run is not admitted for script.fipe: error[ADM019] admission.incomplete: admission cannot follow every call this code may make
  ```

  Locators cannot prove which source owns a span, so admission refusals
  show no line, column or source fragment, including for entry, used-module
  and prelude code. An admitted run keeps the sink policy, exit codes and
  output-failure precedence above.
- Nothing falls back to the trusted path. `load` + `HostRun::run_trusted`
  remains the explicit legacy trusted path: no admission, effects as the
  run goes, for trusted scripts only. `fipe repl` and both live and replay
  DAP launches also use the checked path. A native executable with
  the standard host checks admission at startup with `begin_external`.
  The native host pipe and `fipe test` run without admission.

## Development

```sh
cargo fmt --check
cargo test --locked --offline
cargo test --locked --offline --release
cargo clippy --locked --offline --all-targets -- -D warnings \
  -D clippy::all -D clippy::pedantic -D clippy::nursery
RUSTDOCFLAGS="-D warnings" cargo doc --locked --offline --no-deps
```

## Retained source graph

`Graph::read(path)` retains the entry and reachable original paths, source text,
canonical identities and parsed modules using the same traversal as `load`.
Borrowed `entry`, `files` and `modules` access keeps these records coherent for
documentation consumers. `with_imports(owner, fragment)` creates an independent
source overlay using the owner's final lexical bindings, the original entry root
and the owner's actual companion path. It does not edit the original graph or
widen the exports visible through explicit module imports.

The CLI's explicit `fipe test` command checks these overlays with Core's context
API. Standard mode gets a fresh policy cwd per case; the ordinary Standard
read/effect authority and nontransactional behavior still apply.

Legacy streaming output calls each supplied writer's `Write::write_all`,
including its overrides; file commands also retain std's `write_all`, and
object output retains `std::fs::write`. Streaming flushes each nonempty sink
in order and keeps its first failure until writers are replaced. File commands
and object output gain no implicit flush or durability guarantee.

`fipe-io` separately offers a checked portable cursor and an optional std
one-attempt write seam for bounded callers. Legacy output does not use them.
They accept already admitted ranges; authority, budgets and continuation
checkpoints remain with their caller. They do not expose a source-level
`std.io` API.
