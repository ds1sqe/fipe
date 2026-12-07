# Linked Linux File ownership example

`tests/fixtures/lifecycle-host` is an independent application Host using only
Core and Rust std. It is a reusable concrete single-entry `Owner` and checked
`Driver`, not a Core lifecycle service. The manifest template pins Core
`=0.2.3-dev`; copy it to `Cargo.toml` outside the workspace and patch that exact
version to an extracted Core package. No Standard or scalar FFI is involved.

`Owner::new` authorizes one exact application-controlled path. Grant read before
`Driver::start` executes `io.acquire ()`; acquisition obtains the actual pending
resource witness and opens a native `File`. `io.read` accepts at most three bytes.
The language aliases contain issuer/type/slot/generation identity, never File or
buffer ownership. Dropping aliases does not close the File. Each start separately
checks issuer, checked type, key length, slot/generation, current session, current
read grant, logical state and absence of an existing read. The path comparison is
not a filesystem sandbox: use a private trusted directory; hostile directories,
symlinks and general confinement need a filesystem service contract.

`Owner::close` uses owner cleanup authority even after read grant revocation. It
immediately prevents new reads. `Cleanup::Pending` means an accepted read still
owns its physical storage; it is not cancellation or completed cleanup. Repeated
close observes Pending, Closed or the retained Failed outcome. Failed is terminal
logical closure with a quarantined physical payload. The accepted read
continues until the peer supplies bytes or EOF. A read holds no state mutex while
inside `File::read`. File, fixed three-byte buffer and shared retirement storage
move into the std worker; Rc language values, type witnesses, the checked session
and machine stay on the driver thread. Until OS thread creation succeeds, a parent-retained
storage cell holds File/buffer; refused spawn retires the buffer, restores the File,
clears active use and records the setup error before returning Worker refusal.
No native read began. Its test injects the refused-spawn recovery path without
exhausting OS threads. Linked provider code lives for the process lifetime.

The String declaration validates UTF-8; invalid bytes produce a located Host
`InvalidData` fault and retained primary-error status, never replacement text.
The `Driver` runs on Core's guarded runtime: a `CheckedSession`, a
`CheckedMachine` and a `Profile` with one entry for each `io` member, built with
its `Interface` from the same declarations. An entry returns a private
description of the call; the driver answers an acquisition (the pending witness
comes through the call's `Invocation`) or starts the Owner's read. A run is
admitted before any effect; a refused cell returns Profile and is withdrawn.
`Driver::replay` runs the first accepted cell's `Executable` in a fresh second
machine, preserving its nominal stamps for the checked close-refusal test.
Malformed input returns Source, and external source requests return Profile
because this fixture has no module loader. These refusals preserve accepted
language and driver state. Replay without checked code returns Association
instead of panicking. Later cells and previously used targets return Profile
without mutation; source execution after replay requires reset. This is the
first-cell close-refusal probe, not a suffix/artifact replay engine. An alias
override of the wrong resource type is refused by Core's reply check and
delivered as a Host failure at the call.

The application keeps each `ReadJob` and a `Retirement` outside language state.
Poll `ReadJob::is_finished`, then `finish` to join the worker and retrieve its
`Completion`. Supply peer progress before joining: FIFO completion has no timeout
or cancellation implementation. The worker records physical return and retires
the buffer before returning File ownership to the shared state. Closing then
releases that File exactly once. A `Completion` carries the owed call's `CallId`.
`Driver::deliver` compares it with the driver's owed call before publishing or
replying, and Core refuses any stale or foreign id again; duplicates and
stale/cross-driver completions cannot reply to a fresh waiting machine. Call `deliver(&mut owner, &completion)` to
resume the accepted cell through the same checked request pump as `start`.
It returns `Progress::Done` at the actual terminal result or `Progress::Pending`
with a fresh associated `ReadJob` for the next sequential read. Each read rechecks
the current owner policy and identity; `start` remains Busy until the accepted
cell terminates or reset invalidates it, even after a worker physically finishes.
Core Reply itself is untagged.

`Driver::cancel` abandons a pending cell's run, so its `CallId` is stale, and
withdraws the cell's line. A replay has no accepted cell line to withdraw, so
abandoning its run completes cancellation. In both cases the caller still joins
the job, and its completion is refused.
`Driver::reset` disposes session ownership, then abandons the run and
starts a fresh driver. Both reset and Owner disposal return the existing Status
snapshot: cleanup and active physical use are separate. A borrowed pending reset
returns cleanup Open with active=true; Open preserves application ownership and
does not mean the reset's physical debt is complete. Owned pending cleanup is
Pending with active=true. Pending storage remains in the worker/shared retirement state;
the outer application still supplies peer completion, joins the saved job and
observes its saved retirement handle. Owner wrapper loss requests session cleanup
but cannot free worker storage. Dropping a job handle does not cancel the native
read: the worker retains storage and performs retirement, so an application must
retain the job to join and must keep its peer-progress mechanism. These tests
retain every job and use a failure guard to unblock/join before removing the exact
private directory. Earlier external effects are not rolled back.

Borrowed entries remain application-owned across disposal. Old session aliases
are refused; the application explicitly calls `take_borrowed` after any physical
read returns, receives the actual File, and controls its eventual drop. This is a
single-entry example supporting sequential reads, without slot reuse or concurrent
operation scheduling.
The Owner's session counter refuses exhaustion instead of wrapping; run and
request identity is Core's `CallId`.

Rust File destruction exposes no fallible OS close result. The optional
`inject_cleanup_failure` is a **controlled cleanup-hook adapter**, not a real
close syscall failure. It retains the File, records one failed attempt, preserves
the primary I/O error separately, and repeated close never retries. A retained
`Retirement::drain_failed` explicitly releases that payload once while preserving
Failed and both errors; it does not rerun the hook. Tests use a real directory
read error alongside this injected cleanup error. No unsafe descriptor operations
are used.

The contract tests qualify Linux **x86_64** FIFO descriptors: installed `mkfifo`,
trusted private directories and `/proc/<pid>/task/<tid>/syscall` observation of
`read(fd, buffer, 3)` while a controlled writer withholds bytes. The worker treats unavailable `/proc` metadata as optional diagnostic evidence,
records ObservationUnavailable and still completes its read/retirement path. The
test observation has a bounded deadline; failure triggers peer progress and joining, never freeing
an unfinished buffer. Event ordering independently checks accepted start, native
return, buffer retirement, physical File release and permitted result publication.
A regular-file control covers grants, aliases and borrowed ownership; it does not
replace the blocked FIFO test. This proves neither arbitrary regular-file pending
I/O, physical OS close errors, portable syscall numbers, RTOS scheduling, dynamic
provider unload, nor foreign/deferred transport. Those profile gates remain open.

The bounded scoped Work profile additionally supports fixed retained byte views;
see [work completion](work-completion.md#bounded-scopes-and-retained-byte-views).
Its `Owner::begin_read_into` internal entry uses the same File worker launch,
restoration, setup rollback and cleanup path as public `begin_read`. The worker
receives only an owned File and accepted Arc-backed lease. Rc Session/VM/Value
objects stay on the owner thread. Logical cancellation/timeout never interrupts
that syscall, frees its original byte range, or closes its File prematurely.
Current grant revocation prevents new access while retained control/Retirement
ownership continues physical retirement. The original public Owner/ReadJob,
private three-byte buffer and legacy event ordering remain available unchanged.

The optional Work/data Context has a separate delayed metadata state. Its copied
history retains neither provider backing nor a physical-use lease. Pending cells
own descriptor reservations until publication, cancellation, reset, or disposal;
exported history only keeps its charged payload. The original File Driver's
Progress enum is unchanged. See [metadata-facts.md](metadata-facts.md).
The Work Context and scopes need `fipe-host-runtime`'s `runner` feature.
