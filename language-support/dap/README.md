# fipe-dap

A debug adapter for Fipe: the Debug Adapter Protocol over stdio, as a
package beside the pipeline crates. It depends on the pipeline crates, `fipe-host` and
`fipe-host-runner` by path, and on `serde_json`. The pipeline crates are independent of the adapter.
Every value the adapter shows is the VM's and every stop
is one the VM took, on the guarded runtime (`fipe_admit::admit`): the
program is checked by `Executable::check_script` (or `check_prepared_script`
for a source profile with a library). `CheckedMachine::begin` (or
`begin_with_input_from`) admits the run against the host's offers before
any effect or input. Each host call goes through `dispatch` to the handler
selected at admission, then through `answer`. Frames, locals, globals, lines
and the budget come from the machine's observation API (`frames`,
`globals`, `lines`, `charged`, `budget`, `view`).

The launch mode determines which handlers serve calls.

- A live launch uses the std host's offers (`fipe_host::Host::offers`).
  Admission refuses a run that reaches an unimplemented member, for example
  one declared by a `host` directory.
- Replay supplies a handler for every external declaration. Each handler
  answers with the trace's next recorded reply. If the trace records a
  different call or no call, replay fails and the run Faults at that call.
  A recorded reply of the wrong type causes the same failure.

An admission refusal ends `launch` before any effect. The message begins
with `the run is not admitted for <program path>` and gives the diagnostic,
including its ID and code. The path identifies the launched program.
A refusal may come from an imported module or the prelude. When the
adapter cannot identify which source contains the span, it omits the
line, column and source fragment.

## Launch configuration

To replay the outcomes example from a Fipe checkout, replace
`/path/to/fipe` with the checkout's absolute path in all three fields.
The trace and host declarations belong to this example.

```json
{
  "type": "fipe",
  "request": "launch",
  "program": "/path/to/fipe/Documentation/examples/02-outcomes.fipe",
  "host": "/path/to/fipe/tests/fixtures/host",
  "trace": "/path/to/fipe/tests/fixtures/traces/02-outcomes.txt",
  "budget": 1000000
}
```

The example uses the default legacy selection. When using `host`, omit
`hostProfile` entirely. Even an explicit `"legacy"` in that field would
give `error[CLI107] cli.dap.host-sources`. For a live launch omit `trace`.
The settings `cwd`, `allowWrite`, `args` and `input` apply only to live runs.

- `program`: the file to run. File modules it `use`s are read from its
  directory by stem.
- `hostProfile`: `legacy` (the default), `standard` or `none`, the
  source profile `fipe run --host-profile` selects. Legacy checks the
  program against the std host's declarations (or `host`'s) with its
  file modules read beside it, as before. `standard` and `none` read
  the program's file modules as `fipe run` does, refuse an adjacent
  `std.fipe` it imports, and check it over the source profile's prepared `std`
  (`std.path`, `std.codec.json`, `std.env` and `std.time` for
  `standard`; the path-and-JSON library over no host declarations for
  `none`). Live, the host is built as `fipe run` builds it: no write
  roots (a nonempty `allowWrite` is refused), and under `standard` `args` is
  `env.args` (a NUL, or more than `fipe run`'s bounds, fails the launch)
  and every clock is granted; `env.get`, `env.vars` and `env.cwd`
  answer `Unavailable`. For `none`, omit `args` or use an empty array.
  Replay uses the selected declarations and answers `env.*` calls
  from the trace. Setting both `host` and `hostProfile` fails the launch.
- `host` selects a directory of host declarations for legacy launches.
  `commands.fipe` supplies the command namespace. Other `*.fipe` files
  supply host modules named by their stems. `main` is an ordinary name: a
  host module or a file module named `main` loads, and a fault in it stops
  in its own file. Without `host`, the adapter uses
  the std host's declarations (`adaptor/host/host/decl`).
- `trace`: a trace fixture of the crate's conformance host
  (`tests/fixtures/traces/*.txt`, its format in
  `tests/fixtures/traces/README.md`). The replay host answers the Nth host
  call with the Nth recorded reply; a call the trace does not record
  there is answered with a failure, which Faults the run at that call.
  Without a trace the run is live on the std host
  ([`adaptor/host/host/README.md`](../../adaptor/host/host/README.md)): `cwd` (the working
  directory, the adapter's own by default) and each `allowWrite`
  directory are the write roots, `args` is `cli.args`, and `input` is
  the host input the last line takes (a launch whose `input` the
  program cannot take fails, before any effect; it is read only after
  admission proved the run, and only for a `String` or `Vec<U8>` spot).
- `budget`: the run's budget in the VM's units, a natural number;
  without one the run is unbounded. Anything else fails the launch.

Launch diagnostics retain exact source origins, including helper files named
`main` or `prelude`. A request refusal carries its diagnostic in `message`.
Look up the ID or code with `fipe help error CLI107` or
`fipe help error cli.dap.host-sources`. A fault's full description shows
control characters visibly. The shorter `stopped.text` and
`exceptionInfo.details.message` retain the underlying text.

## Supported requests

| Request | What it does |
| --- | --- |
| `initialize` | answers `supportsConfigurationDoneRequest`, `supportsBreakpointLocationsRequest`, `supportsExceptionInfoRequest`, `supportsTerminateRequest` and `supportsStepBack`; `linesStartAt1` and `columnsStartAt1` set how every line and column is counted both ways (from one by default) |
| `launch` | checks and admits the program, then sends `initialized`. A refusal gives the diagnostic or admission reason. With `stopOnEntry` the adapter stops before the first node, including an imported module's initialization. A program with no nodes returns `()` and ends without an entry stop |
| `setBreakpoints` | a line, or a line and the column of a pipe mark (`\|`, `\|:`, `\|!`, `\|\|`, `&&`) for a stage; a column with no mark, or a line nothing runs on, is not verified; a line breakpoint stops each time a frame arrives at its line, not again while the line runs a closure written on it or when the run comes back to a `with` or pattern on it after their code; every call arrives anew, a recursive one included |
| `breakpointLocations` | the pipe marks of the lines asked for: the stage columns |
| `configurationDone` | runs the program to a breakpoint, its end or its Fault |
| `continue` | runs to the next breakpoint, the end or a Fault; after a Fault the run cannot go on, so `continue`, `next`, `stepIn` and `stepOut` end it (`exited` with code 1, `terminated`); go back first to look at it |
| `next` | to the next stage or line in this frame, or back in a caller |
| `stepIn` | as `next`, or into the body of the function a stage or call enters (a host call or a prelude operation has none, and is stepped over) |
| `stepOut` | back into the caller |
| `stepBack` | to the line that ran before the one where the program stands, in whatever frame it ran, or from inside a function written on the present line to the start of that line; after a Fault, to the line that failed, with all its frames, or to the last line that ran if the budget was used up before the run arrived at the next one. See [Going back](#going-back) |
| `reverseContinue` | to the last line before that one with a breakpoint on it, or the first line. A stage breakpoint counts for its line, and the stop is where the line starts |
| `pause` | stops a running program at its next stop; during a live `sleep` it stops at once, and the sleep's reply waits for the resume |
| `threads` | the one thread, `1` |
| `stackTrace` | the body frames, innermost first, named by their definition, `main`, a module's init or `arm at line:column`; at a pipe the column is its mark; after a Fault, one frame where it happened |
| `source` | for a frame without a local path, send its positive `sourceReference` in the request arguments to read the recorded text in `body.content`. A successful new launch retires earlier references. Open a real file using the frame's `source.path` |
| `scopes` | for a `frameId` of the stop (an unknown one is refused): Locals (each local the source names), Captures (a closure's), Globals (the module-level values stored so far, of the program and its file modules), Pipe (the top frame's pipe: `mark`, `in`, `side`, `stage`, `out`), Effects (the host calls so far with their replies) and Budget (`remaining`, `budget`, `charged`) |
| `variables` | a scope's items; a record opens by field label, a sequence or tuple by index |
| `evaluate` | the value of a name bound in the frame (`frameId`, the top one when absent; an unknown one is refused): a local, then a capture, then a module-level value; never an expression |
| `exceptionInfo` | the Fault's located description and reason |
| `terminate` | ends the run: a live `sleep` is cancelled and its timer joined, then `exited` (code 1) and `terminated`; the session stays until `disconnect` |
| `disconnect` | ends the session |

The same name can identify different sources. For example, an import of
`prelude.fipe` has a local path while the built-in prelude has a source
reference. A breakpoint belongs to the file named in `source.path`.
Line and column numbers in a breakpoint's `message` count from one.
The numeric fields follow the client's choices.

The `output` events use these categories.

- `stdout` and `stderr`: the program's output, each top-level line's
  value when its line ends, by the conformance host's policy (`()` and
  `Nothing` write nothing, `Just v` and `Ok v` write `v`, `Err e`
  writes `e` to `stderr`; the header of
  `tests/fixtures/host/commands.fipe`), and a Fault's located
  description on `stderr`; live, the std host's own bytes by its sink
  policy (a `String` as its text, `put out` in order with the lines),
  sent at each stop and after each call;
- `console`: the trace's lines, each host call as the trace fixture
  writes it (`call ns.label (args) -> reply`), then the run's value
  (`value …`) or its Fault;
- `important`: a frame on the input the adapter could not read (no
  `Content-Length`, a body longer than 16 MiB, not JSON, not a request
  object); the session goes on, and a request without a `command` is
  answered with a failure.

`exited` and `terminated` end a run; `stopped` reports a breakpoint, a
step, a pause, an entry stop or a Fault (reason `exception`).

Every value shown is the VM's own, written by the structural
renderer in `fipe-value`; every stop is one the VM took. Stopping changes no
observation: a session stepped line by line through an example sends
the host calls, value or Fault, success and error output of its trace
fixture (`tests/stepping.rs`).

## Going back

`stepBack` and `reverseContinue` can go back to every line that ran, in any
frame, however long ago. They stop with the reason `step`, or `breakpoint`
when the line has one. At the first line the `text` of the `stopped` event is
`no line ran before this one`, and another step back stays there. From a line
gone back to, `continue`, the steps, `pause` and new breakpoints work as
before.

The adapter keeps checkpoints of the machine at some of the lines. To go
back it starts the nearest one before the wanted line and runs on to it,
without output and without stopping at a breakpoint. `reverseContinue` looks
through the lines from the last to the first, so it takes longer the further
back the breakpoint lies: up to about the time of the run for one at its
start. Meanwhile the program counts as running: `terminate` ends it, and
`pause` stops it at the line it has come to, with the reason `pause`.

The host does not go back. A file stays written and a sleep is not
undone. When the program comes to a call it made before, the call gets the
reply it got then (`CheckedMachine::take_call`), live and under a trace: no
handler runs, and a sleep that still runs is waited for, not started again.
So the program does what it did before. Its trace lines, output and Fault
description are sent once. After `terminated` there is nothing to go back
to.

A checkpoint shares its values with the run, but has its own list of frames
and of the results so far of a `map`, `filter`, `sort` or `count`. The next
one is made after 20 times the time the last one took, and at least a
millisecond later. Only the time in which the program runs counts, not a
`sleep` or a wait for the client. With them a run of 100,000 rounds takes up
to 1.15 times as long.

At most 64 are kept. Of more, the one whose two neighbours lie closest goes,
but never the first or the newest, so they stay spread over the time of the
run. From any line of a `fold`, `map` or `sort` over 100,000 items `stepBack`
took less than a tenth of that time.

A checkpoint also keeps the values that were in use at its line, though the
run has let go of them since. So a program with large values takes more
memory here than under `fipe run`, up to 64 times as much for the values of
one line and for the results so far of a `map` or `sort`. In one session
each, 80 rounds that made a list of 2.6 million items and let it go took
4,200 MiB, and 190 MiB without checkpoints. Over 1,000,000 items, with 100
steps by hand near the end and back over them, a `map` took 870 MiB and a
`sort` 1,750 MiB; without checkpoints it is 240 and 250 MiB.

## What it does not do

- `evaluate` reads a name only: no expression, field access, call or
  assignment, since checking an expression in a paused frame's scope
  would be a second checker.
- No `setVariable`, `restart`, `goto`, data or function breakpoints,
  conditions or hit counts, `loadedSources` or `disassemble`; each is
  refused as unsupported.
- Under a trace, writes to a sink (`put`, `append`) are replayed as
  host calls, not applied: the success output holds the lines' values
  only, which is what the examples' fixtures hold. Live, they land
  under the write roots.
- The one editor client run against it is nvim-dap, through the
  module `language-support/editor/nvim` (its smoke stops at a breakpoint and runs
  to `terminated`); the recorded session below is the binary over its
  real stdio.

## Checks

Scripted sessions: `tests/sessions/*.json` (one per example with a
trace fixture, run by `tests/sessions.rs`) and `tests/stepping.rs`.
`scripts/record.sh` records a whole session of `02-outcomes.fipe`
(breakpoint on a stage, `next` across its pipes, Pipe, Effects and
Budget scopes, `evaluate`, `continue`) over the real binary, one JSON
message per line.

```sh
cargo fmt --check
cargo test --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings \
  -D clippy::all -D clippy::pedantic -D clippy::nursery
RUSTDOCFLAGS="-D warnings" cargo doc --locked --offline --no-deps
```

## Command discovery

```sh
fipe-dap --version
fipe-dap --help
fipe-dap -h
```

`--version` prints `fipe-dap <package-version>` and exits successfully.
Help prints usage and exits successfully. These commands take no protocol input
and run before a session starts. Version accepts no extra operands.
Other process arguments print usage and a `CLI078` diagnostic on stderr
and exit 1. Launch settings belong in DAP requests. With no arguments,
stdio carries only the protocol and EOF exits successfully.

If a command print fails, the Linux development build exits 101 and the
workspace release build exits 134. A failure on stdout reports `CLI026`
on a working stderr. Protocol read and write errors have their own
diagnostics and exit 1 when stderr works.

Resource values display as `<resource>` without expandable payloads. Recorded text cannot reconstruct a resource; ordinary data replay remains available.


## Header and body limits

Headers are limited to 8192 bytes per line and 32768 bytes per header section,
including LF/CRLF terminators and the empty separator. Inter-frame blank lines
also count toward the section limit. Exactly-at-limit headers are accepted; an
over-limit header ends input with an `InvalidData` error, without reading its
body or trying to find a later frame. These are Fipe limits, not protocol-standard
limits. The adapter reports the framing error on stderr and exits 1. Other reader or writer I/O errors also fail the process; ordinary EOF and disconnect remain successful.

The existing body limit is 16 MiB; oversized-body handling and malformed-JSON
recovery remain distinct from fatal header overflow. Byte limits do not impose a
wall-clock deadline on a peer that stops sending. External supervisors own process
deadlines and cleanup. No general arbitrary-stream resynchronization is promised.
