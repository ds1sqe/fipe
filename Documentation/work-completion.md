# Application-owned work completion

The independent `tests/fixtures/lifecycle-host` consumer exports `work`, an
optional linked Unix/std example on Core's guarded runtime
([runtime admission](runtime-admission.md)). Core has no executor or new Work
type. `Context`, `Scope` and `Host::scope` need `fipe-host-runtime`'s `runner`
feature, which the fixture selects; a direct consumer writes
`fipe-host-runtime = { version = "=0.2.5-dev", features = ["runner"] }`.

`Host` registers at most four named owned File paths or nonblocking UnixStream
endpoints. Grants default to denied. `grant_start` authorizes acquisition and new
reads; `grant_observe` independently authorizes every wait and delivery. Names
select registered resources and are not filesystem or networking confinement.

A `Context` owns one original `CheckedSession` and imports `app.work`. `prepare`
accepts one expression, including block-local declarations. Top-level bindings,
imports and multiple expressions are refused before the session changes.
`Checked` keeps its `Executable` and originating context private. The
Context builds one offer per `app.work` or `app.data` member from the same
checked declarations. Each execution's `CheckedMachine` uses these offers.
Each handler reads the member, arguments, pending resource witness and site
from `HostCall` and returns a private description of the call. The execution
routes it to the Host and replies through the call's `CallId`, or keeps
that `CallId` in the `Observer` or `MetadataTicket` of
a wait. `execute` admits the whole run before any effect; optional input uses
`CheckedMachine::run_with_input`. A run that can reach a member the table lacks
(`Context::withholding`) is refused `Member` with no Host effect, even when an
earlier call in the script would have had one; an input the gate refuses is
`Input`. Executions can share Work values checked in this original context. A
fresh session's Work is a different nominal type and is refused at the input
gate. `Execution::run` refuses while a call is pending.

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
checked declarations. Starting eagerly accepts one call. A pending result
returns an opaque Observer; pass it to that Execution's `observe`. Wait/observe
never performs native I/O. Duplicate, foreign, old-run and reset tokens refuse
before VM reply or physical accounting.

`drive` performs one bounded pass, with at most one actual nonblocking read per
pending stream. The first read may complete inline. File reads reuse the existing
Owner/ReadJob worker and are joined only when finished. Read jobs hold no VM,
Program or Rc language values. Read results contain the actual zero to three
bytes: short reads and EOF are successful; invalid UTF8 is InvalidData. One
immutable terminal text or error is cached per call. Each observer receives
its own source-located fault at its wait call. Status retains the actual start
site and separates publication, delivery and physical retirement.

For a native read error, `work.wait` reports the name of the system's
`std::io::ErrorKind`. Rust 1.98.1 names 39 kinds in stable code. For
`FilesystemLoop`, `InProgress`, `TooManyOpenFiles` and `Uncategorized`,
the host translates the kind's `Display` text to the same name a program
receives today. A new kind in a later Rust version gives `Other` until
the host names it.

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

## Bounded scopes and retained byte views

`Host::default` preserves the profile above. The additive
`Host::with_limits(Limits)` profile freezes one Host's native accounting domain.
`Host::scope(local)` adds independent local sublimits; another Scope or context
reset never refills committed global byte allowances. A different Host has a
separate domain. This is an application-owned std adapter, with no Core change.

A Scope admits original-context `Checked` programs through `execute`, with
`OperationOptions::None`, `After(Duration)`, or `At(Deadline)`. Relative durations
convert once using checked monotonic `Instant` arithmetic. Absolute deadlines
come from `Host::deadline_after`; TaskReport/WorkReport retain monotonic admission,
stored deadline and logical publication/acknowledgment checkpoint times.
Foreign domains and overflow cause refusal before any I/O. Zero duration
publishes TimedOut without starting a read.
A task's owned producer inherits that stored deadline, even if the task computes
a Work handle before its producer finishes. Native return alone is not logical
publication: the next owner checkpoint checks deadline/cancellation first.

`Scope::observe` returns Yielded, Waiting, or Done(TaskReport). A pass shares its
bounded stop, native-attempt, observation and delivery allowances; runnable tasks
rotate. Waiting requests are answered once before stepping continues. Total VM
fuel exhaustion remains the original located Fault, distinct from cancellation
or the per-pass stop allowance. Native File open/read boundaries have no hard
CPU latency or OS preemption guarantee.

TaskEnd publishes Computed, Fault, Cancelled or TimedOut once. A Computed Err is
ordinary immutable data. `report_err(host, task)` accepts no caller-supplied
value or span: it checks that exact completed task's original result schema and
actual Prelude Result::Err constructor, then records its stored payload and site
as separate Scope failure policy. Reporting twice is idempotent; reporting after
close refuses Closed. Unsupported/Ok/foreign task results do not cancel siblings.
A Fault automatically records its original Fault/source and closes admission.
Failure cancels unfinished owned siblings and producers. Effects and computed
results remain. Observing an external Work does not transfer its producer into
the observing scope. Even a task which already computed a Work handle leaves
that unfinished owned producer subject to scope close/failure.

Explicit cancellation requires the independent default-denied `grant_cancel`.
`cancel_handle(work).request()` records Requested; its CancelRequest status
separately exposes acknowledgment. Owner checkpoints publish one logical
Cancelled/TimedOut and prohibit further attempts, replies or delivery on that
operation's behalf. A previously accepted File read still owns its single read
permit and original buffer until it physically returns. A returned WouldBlock
stream retires without another read. Repeated requests cannot replace a published
result. If an explicit request is queued and its deadline is also overdue at the
same owner checkpoint, acknowledging/publishing the queued cancellation wins that
tie. The deadline sees that first terminal publication and cannot replace it.
Request intent alone does not publish the result. No read attempt, delivery
or VM step may intervene before checkpoint arbitration and deadline enforcement.
Already published success or Err stays unchanged; physical worker return alone
never wins logical arbitration. Control handles retain exact operation ownership across reset/wrapper
loss and permit retirement without restoring start/observation/view grants.
`Cancel::retire` returns only cancellation/physical status. On bounded Hosts,
legacy old-debt records redact raw payload as PermissionDenied; current permitted
typed reports retain the actual native result separately. Default legacy old-debt
records are unchanged. `Scope::join` closes admission and remains Pending until
all owned logical tasks and actual physical jobs retire; it never blocks joining
an unfinished native job. Keep explicit Retirement/Cancel ownership and peer
progress outside the cancelled scope.

`Host::buffer` and `Scope::buffer` allocate fixed safe Arc-backed byte storage.
`register_view(name, buffer, offset, length)` registers a writable 1D u8/host,
alignment-1 range; only lengths 1 through 3 and checked in-bounds ranges admit.
Allocation reserves its full capacity before storage is owned. Aliases share the
allocation charge; each registered View has a separate descriptor charge.
`grant_view` is separate and default-denied. `work.view` obtains the actual
pending checked View witness; `start_read_into: File -> View -> Work` uses that
same original-context routing and the actual Work result witness:

```fipe
work.start_read_into (work.file "input") (work.view "bytes")
```

The shared File worker reads directly into that original allocation/range once,
without a scratch buffer or read-exact loop. While leased, snapshot, address,
revision and new lease access return Busy through try-lock. Native return drops
the exclusive lease. Every attempted read, including an uncertain error, consumes
the old revision conservatively; its old descriptors are Stale. A new permitted
View sees the original changed bytes. Short reads change only their actual
prefix, preserving remaining bytes and outside sentinels. Refused setup/launch
returns an unattempted lease without consuming its revision. Cancellation and
acknowledgment cannot unlock an active lease or revise its storage metadata.

WorkReport separates immutable logical Read(Text/NativeError/InvalidUtf8),
Cancelled or TimedOut from eventual NativeRead::Bytes/Error, start Site,
attempts/publications/deliveries, physical state and native cleanup status.
Invalid UTF8 is a successful native byte read and a semantic InvalidUtf8, with
unchanged original bytes. Legacy wait alone maps that semantic failure to its
own located InvalidData Host Fault. If cancellation wins, late bytes/error update
physical accounting only and never publish a second logical result. Typed text,
native-prefix snapshots and explicit buffer snapshots retain their own copy
charges through clones until the actual last controlled payload owner releases.

| Dimension | Reservation and release |
| --- | --- |
| Tasks | Each admitted task entry; retained until the scope releases its entries. |
| PhysicalJobs | Before native admission, including old jobs after reset; released only on actual return/join, or quiescent stream retirement. The existing combined hard ceiling is four. |
| Backings / BackingBytes | Once per fixed allocation, using full capacity; source-scope and global occupancy remain until its final storage owner/lease drops. Bounded private stream storage charges its three-byte backing until retirement. |
| Views | Each registered descriptor until its owning registration is removed/reset; aliasing backing does not multiply capacity. |
| CopyBytes | Live controlled native-prefix, semantic-text and snapshot payload occupancy, released by their actual ownership. |
| InputBytes | Cumulative native bytes; reserve maximum read length before effect, commit returned length once and refund unused reservation. |
| OutputBytes | Cumulative semantic text publication bytes, separately reserved before effect. |
| HandoffBytes / InFlightBytes | Cumulative accepted native range extent, committed once at launch; independent live in-flight extent remains charged until physical retirement. |
| DeliveryBytes | Cumulative actual delivered text extent, reserved before replying. |
| CopiedBytes | Cumulative controlled prefix/text/snapshot/delivery copy extents; distinct from live CopyBytes. |
| NativeWrittenBytes / Requests | Cumulative bytes a native writer accepted, apart from OutputBytes / every native attempt, whatever its byte count. No current operation charges them. |

An io `Budget` (`Host::budget` for the standalone caller configured by
`Host::with_io_limits`, `Scope::budget` for a scope) binds the Host, its
session generation, the global Book and the caller's Book. Every acquisition
shares those Books; neither a new acquisition nor a reset refills them.
Without a configured pair the acquisition is `Kind::Unavailable`, and a closed
or reset scope is `Kind::Closed`.

`Accounting::live`, `reserved` and `committed` expose occupancy, outstanding byte reservations and permanent cumulative counters separately; `used` is the admitted total for its dimension. Scoped host input accepts only exact original Work/View identities or their flat pair; other/nested Value graphs refuse before task admission.

Every dimension reserves global and local ledgers atomically or neither. Failed
setup releases unaccepted reservations. Logical terminal state does not release
physical/backing/copy occupancy. No ledger lock spans a native read; cleanup has
its own bounded control pass and remains possible after user observation limits
or permissions are spent. Host ceilings cover these controlled native buffers,
producer entries and adapter copies. Source/compiler/Program/Session allocations,
Core Value graphs returned to callers, caller-initiated Rust copies of legacy
values, allocator overhead and unrelated application storage are outside these
counters. This is not a whole-process heap or CPU bound. The Linux x86_64 native
qualification observes the exact worker PID/fd/original buffer address and length
in the actual blocked syscall before and after acknowledgment, then supplies
external peer progress and compares original bytes after join.

## Native record workers

The optional [data-view profile](data-views.md) adds `app.data` to the same original
Context/Running route. Its fixed sixteen-byte record has strict versioned Field views,
schema-only observations and independent current permissions. Mut get/set operations
serialize separately; Atomic fetch-add performs one checked read-modify-write and returns
the old integer. Accepted Field permits retain original storage until bounded use ends.

The ten-worker qualification is distinct from the File-read worker above: each actual
OS thread constructs its own local checked VM and makes1000 Fipe calls through an issued
native attachment. Shared Rc Machines/Sessions/Values never cross threads. The synchronized
result is10000; deterministic checked get/set interleaving yields1000. Failure rescue owns,
wakes and joins every started thread before native storage can be released.

The data adapter also has a distinct `Progress::Metadata(ticket)` state for its
explicit delayed metadata requests. Work-only consumers must reject this variant
explicitly. It is not a Work observer or native worker. Scope publication queues a
reply for budgeted drive and preserves cancellation priority. See
[metadata-facts.md](metadata-facts.md) for take, recoverable publication errors,
reservations, and the immutable-history lifetime.
