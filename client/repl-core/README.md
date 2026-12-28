# fipe-repl-core

An embeddable Fipe REPL with no I/O. It uses `core` and `alloc` and depends
only on the pipeline crates. It is an optional Embed facility in the
[layer ownership model](../../Documentation/architecture.md); application Hosts
can use it without Standard. The driver owns I/O and output presentation.

Feed bytes to `Repl::feed`, handle each `Out` in order, and call `Repl::flush`
at end of input. The driver writes `Out::Write`, supplies file sources through
`Repl::file`, and lets its host answer each call through `Repl::answer`. The
`edit` and `highlight` modules provide terminal editing and token classes.

## Diagnostics

For a refused driver operation, use `DriveError::diagnostic()` to print
the label and reason, for example
`error[REP003] repl.busy: a request, boundary or replay is still pending`.
`entry()` gives the catalogue entry and `kind()` its classification.
`Display` gives the reason alone. The `rep` module re-exports the entries
for drivers that report their own file or input errors.

The core writes command diagnostics through `Out::Write`. A missing
previous line is a command error. A valid query with no matching name,
such as `:help absent`, gives an ordinary reply. For an explanation,
run `fipe help error REP003` or `fipe help error repl.busy`.

When brackets or a quote keep a command open, the core submits it on
the first line that closes them. A line with a lexical error can close
earlier brackets but cannot add to their count. A new command can
follow an extra closing bracket when no quote is open and the total
bracket count is zero or less.

Newlines within a continued `:load` path belong to the file name.
The core ends the command before requesting the file. The next line
cannot extend that path, even if the requested file is missing.
Pass the path from `Out::File` unchanged to `file`, even when a diagnostic
shows a control character as `\n` or `\t`. Give the file's UTF-8 text or
`None` if it cannot be read as text. A missing host file ends that load.
The current host and the session's accepted lines remain available.

## Checked lines

The REPL checks lines with a `fipe_admit::admit::CheckedSession` and runs them on
a `CheckedMachine`. Each line's run is admitted before its `Out::Start`: a run
admission refuses (`not run: <refusal>`) makes no effect, yields no boundary,
and its line is withdrawn.

`Repl::new()` hosts nothing. `Repl::with_host(host, offers)` owns a host `H`
and a function that builds its offers. The function has type `OffersOf<H>`,
a `fn(CheckedDeclarations) -> Result<Offers<'static, H, Reply>, RunError>`.
One example is `fipe_host::Host::offers`. Each `:host` reload starts a new
session and machine and rebuilds offers from the new declarations. If a run
reaches a member the host does not offer, admission returns `MissingMember`.
Each host call yields `Out::Call { id }`. `answer(&id)` passes the host and
call to the handler and delivers the reply. Use `host_mut()` between calls
to reach the host, for example to write its output.

`Repl::with_prepared_host(host, offers, declarations, prepared)` starts over a
prepared library (`fipe_library::library::Prepared`) and the declarations it was
prepared over, such as `fipe_host::SourceProfile::Standard`'s. Withdrawn lines,
replay, `:ir`/`:mir` and completion keep the library; `:host` replaces it with
the host's declarations alone.

Without a host, and for lines replayed after a reload, every external
declaration gets a handler that refuses the call with `no host for
<namespace>.<name>`. This produces a Fault at the call as before.

`:t`, `:r`, `:ast`, `:help` and `:checks` read the checked session and its
reports. `:ir` and `:mir` display the unit of a legacy session built from the
accepted lines and the cached files when they run. That compile is display
only and never executes.

`:undo [n]` takes back the last accepted lines, up to 20: the session and
machine go back together with the loaded files. The host is not put back,
and the budget, `strict` and compile budget stay as last set.

A query runs on a copy of the session, so a file it loads is not kept: a later
line that uses the module asks for it again. A query issued while a line waits
for a file leaves that line waiting. Tab completion of a value's members runs
such a query and takes `&mut self`.

A checked session costs more to start than a legacy one: building it and its
first line check the prelude declarations (about half a second in a release
build), once per session and per `:host` reload.

Use `fipe-repl` for a terminal driver, or install `fipe` for the `fipe repl`
command with filesystem and environment access through the standard host.
See the crate's API documentation for the request/response protocol.

## Inspect source without a Session

`source_continuation(text)` is a pure source-text query. It returns
`SourceContinuation::Complete` or `Open(ContinuationReason)` for an unfinished
line continuation, delimiter, quote or documentation comment. It does not
construct a `Session` or `Repl`, perform lookup, evaluate code, or do I/O.

Pass exact UTF-8 text: a final LF or CRLF is significant. For example,
`"1 + 1"` is Complete, `"[1,\n"` is Open(Delimiter), and a trailing backslash
join remains Open(LineContinuation) even if the parser already accepts the
preceding expression. A following unjoined blank line ends a line continuation.
Comments and quoted text do not contribute bracket or backslash lookalikes.

Complete permits submission for normal diagnostics; it does not promise valid
source. Open describes an unfinished construct, not a guarantee that some suffix
can make it valid. The caller may always force submission through its existing
executor. Colon commands and the terminal REPL's blank-line submission policy
are outside this query. The REPL keeps its incremental quote handling and error
recovery; it does not repeatedly run the whole-source query while feeding lines.

`Repl::host_sources` accepts declarations by their full module names, including
`text.open`. Supply `commands` first when present, then modules in dependency
order. A host module named `main` is an ordinary module: it loads, and a
fault in it is located in its own text, as for any other name. A refused
declaration leaves the current host in place. A file module named `main`
is valid too.

The directory-based `:host` command reads the conformance host's fixed file
list. Custom hosts should supply named sources through the API. An embedder
that calls `Repl::with_prepared_host` supplies its own prepared library.

Each `Out::File { id, path }` and `Out::Call { id }` carries an opaque
`RequestId`. Pass that ID to `file(&id, &path, text)` or `answer(&id)` and handle
its `Result`. Every request gets its own identity, including successive calls in
one run and repeated file paths. Cloning an ID preserves it. A stale, foreign or
wrong-kind ID, or wrong file path, returns `DriveError::WrongRequest` before
changing state or invoking the host. Do not retry an old reply with the newest ID.

Every ordinary executable unit yields `Out::Start { run, resume }` before runtime
execution and `Out::End { run, result, resume }` after its VM terminal. Handle each
boundary, then pass its `ResumeId` to `Repl::resume(&resume)` and process the returned
outputs in order. Start and End are the last event in their batch. End acknowledgement
allows value/fault presentation, failed-line withdrawal and the next buffered unit.
`RunEnd::Success` includes language-level `Err` data; `RunEnd::Fault` carries the VM
fault. One `RunId` identifies both boundaries; each boundary has a fresh continuation.
A stale or foreign continuation returns `DriveError::WrongContinuation` without
changing the gate. Tokens have redacted Debug output and are not permission grants.

For example, a driver handles `Out::Start { resume, .. }` and
`Out::End { resume, .. }` by performing its boundary actions and extending its output
queue with `repl.resume(&resume)?`. File/Call handling still uses `RequestId`, never
`ResumeId`. The built-in terminal driver acknowledges boundaries immediately.

`host_sources` and `host_directory` return `DriveError::Busy` while any request,
boundary or replay is pending. Valid declarations yield
`Out::Reset { reason: ResetReason::HostReplacement, resume }` before replacing the
old session. Dispose its owner and establish the new owner context, then resume.
Invalid declarations preserve the old session and emit no Reset. Initial valid host
installation also yields Reset. Replay uses cached source texts, gives every runnable
line Start/End gates, suppresses historical runtime text and refuses all Host calls;
it never re-acquires old resources. Check diagnostics remain visible.

`with_parking` lets the host park a call instead of blocking the run, as the std
host parks a `sleep`: `answer` then yields `Out::Parked` with the call's own
`RequestId`, and the call stays owed. The driver runs `Parking::wait` on the host
and answers that ID again; repl-core polls the host and settles the run, or yields
`Out::Parked` again while the call is not ready. Interrupt and close stop a parked
call with `Parking::abandon`. Before acknowledging any Reset, the driver runs
`Parking::drain`: the stopped work is joined, and the next session's readings bind
the clock afresh.

`interrupt` clears future input and abandons Start/Call with an End Abandoned.
The Start has not run; a suspended Call is stopped before the event. Acknowledge End
after revoking the run's new entries; only then is the current language acceptance
withdrawn. Earlier successful bindings remain. Interrupt preserves an already
computed End or Reset, including its continuation, and clears new input only.
At active replay Start it drops the remaining replay tail; an existing replay End
preserves that tail. No synchronous callback or running pure VM code is preempted.

To dispose explicitly, call `close()`, drain any returned Abandoned End, and handle
`ResetReason::Exit` before resuming to `Out::Exit`. A pending computed End or Reset
makes close return Busy unchanged; drain it and retry. :q uses this exit reset too.
`flush()` submits trailing input and drains normally; it does not dispose. At actual
EOF, custom drivers must flush, drain all gates, then close and drain Exit Reset.
The built-in driver performs that sequence on EOF; read errors discard partial
input, close, restore the terminal and then retain exit code2.

After Exit, close is idempotent; feed/flush/interrupt are empty no-ops and retain no
new input. Host replacement returns Closed. Old file/call/continuation IDs remain
invalid. Rust dropping a Repl without this protocol does not notify a Host.

Start gates runtime-unit execution, not checking/compilation's bounded pure VM
evaluation. Queries have no execution boundary. These events do not perform Host
cleanup, cancellation of native work, effect rollback or resource authorization.
The built-in `fipe-repl::Host` adapter immediately acknowledges boundaries and has
no owner hooks: resource-owning Hosts must use a lifecycle-aware repl-core driver.
Explicit Standard owner-adapter migration and actual owner proof remain required
before resource-enabled integration; event ordering alone does not prove release.

Resource values render as `<resource>`. This placeholder is display text, not executable source or replay authority; replacing host declarations never reacquires a resource during replay.
