# Application-owned work completion

The independent `tests/fixtures/lifecycle-host` consumer exports `work`, an
optional linked Unix/std example using Core's ordinary checked resource and
request/reply APIs. Core has no executor or new Work type.

`Host` registers at most four named owned File paths or nonblocking UnixStream
endpoints. Grants default to denied. `grant_start` authorizes acquisition and new
reads; `grant_observe` independently authorizes every wait and delivery. Names
select registered resources and are not filesystem or networking confinement.

A `Context` owns one original Session and imports `app.work`. `prepare` accepts
one expression, including block-local declarations. Top-level bindings, imports
and multiple expressions are refused before the original Session changes.
`Checked` keeps its Program and originating context private; it is a functional
handle, not admission certification. Trusted Rust Value/compiler invariants still
apply. `execute` returns a separately owned `Execution` and `Progress`; optional
input uses Core's ordinary `run_with_input`. Executions can share Work values
checked in this original context. Fresh/cloned Sessions do not share nominal
resource identity. `Execution::run` refuses while a call is pending.

The language surface is `app.work` (imported as `work`):

```fipe
{
    stream = work.stream "input"
    operation = work.start_stream_read stream
    work.wait operation
}
```

`file: String -> File`, `stream: String -> Stream`, `start_read: File -> Work`,
`start_stream_read: Stream -> Work`, and `wait: Work -> String` are ordinary
checked declarations. Starting eagerly accepts one invocation. A pending result
returns an opaque Observer; pass it to that Execution's `observe`. Wait/observe
never performs native I/O. Duplicate, foreign, old-run and reset tokens refuse
before VM reply or physical accounting.

`drive` performs one bounded pass, with at most one actual nonblocking read per
pending stream. The first read may complete inline. File reads reuse the existing
Owner/ReadJob worker and are joined only when finished. Provider jobs hold no VM,
Program or Rc language values. Read results contain the actual zero to three
bytes: short reads and EOF are successful; invalid UTF8 is InvalidData. One
immutable terminal text/error is cached per invocation; each observer receives
its own source-located fault at its wait call. Status retains the actual start
site and separates publication, delivery and physical retirement.

Four endpoint slots and four Work slots (including cached outcomes) are append
only per session. Four simultaneous observer associations and four outstanding
physical jobs across resets are allowed. Numeric identities use checked u64
increments, never wrapping. Success payload bytes are bounded to three per Work;
this is not a total allocator/heap bound. Source, input and application-owned
execution memory are separately scoped. Diagnostic attempt/delivery counters
saturate; identity/accounting counters do not.

`Context::reset(&mut Host)` preflights generations, invalidates observers and
abandons their Machines before revoking resources and returns bounded old logical
statuses. Pending work reports Abandoned. A returned WouldBlock has no
outstanding kernel access, so reset drops that stream job and stops attempts.
A blocked File read remains owned. Retain `Host::retirement()` outside wrappers
and call its `drive` until physical debt is zero, supplying FIFO peer progress
when needed. Retirement records retain native cleanup handles, so failed cleanup
can still be explicitly drained. Late old results are returned as records, never cached
or delivered into the fresh context. Host drop applies the same logical
abandonment; it does not interrupt a syscall. Close/revocation prevents future
starts but preserves an already accepted read permit.

Setup and cleanup failure injection are explicitly controlled hooks, not OS
thread exhaustion or invalid-descriptor experiments. Native File retirement
preserves cleanup errors separately from shared read/encoding errors. Failed
cleanup storage requires the existing explicit native `drain_failed` operation.
Linked code stays live for process lifetime; no unload, cancellation acknowledgment,
FFI, RTOS, checkpoint or mandatory scheduler guarantee is made.
