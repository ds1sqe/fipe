# Delayed metadata and fact validity

The optional `lifecycle-host` fixture exposes two explicit delayed calls in
`app.data`: `request_schema: Record -> Schema` and
`request_field: Field -> Field`. Existing `schema`, `field`, and native
`Host::data_schema` remain synchronous. `Context`, `Progress::Metadata`,
`MetadataTicket` and `Scope` need `fipe-host-runtime`'s `runner` feature:
`fipe-host-runtime = { version = "=0.2.3-dev", features = ["runner"] }`.

```fipe
data.read_schema (data.request_schema (data.record "r")) "counter"
```

A Context executes the original checked program until `Progress::Metadata(ticket)`.
Keep its Execution alive. `take_metadata_reply(&host, &ticket)` moves the copied
reply out once; another take returns `AlreadyTaken`. The reply's snapshot, kind,
optional field, and original Site describe its capture. They do not assert current
validity. `publish_metadata(&mut host, reply)` matches that exact still-pending
Execution, Host, Context, generation, and owed call (`CallId`). Wrong-target native
submissions return `MetadataPublishError`; `into_reply()` recovers the unchanged
reply for its rightful Execution. A matching provider failure instead answers the
original checked call with a fault at its original source span.

Publication validates the original binding epoch and provider identity, current
schema permission, liveness, and source/schema revisions while holding the
original registry and provider guard. A Field additionally requires its original
data revision, layout, registered slot, result witness, and captured modes. It
returns the same Field key, with no new View charge. A Schema occupies its reserved
Schema slot and shares the copied payload; publication never copies it again.
Subsequent `read_schema` validates while holding the actual row-read guard;
Field read/write admits the existing exclusive physical-use lease. Neither route
checks a revision and then reads an unprotected offset.

Physical reorder, native source replacement, and local binding replacement make
old replies `Stale`. Data-only writes leave schema history descriptive and allow a
Schema to read the current row; they stale Fields even for a same-value write.
Schema permission and row permission are independent. Regrant cannot upgrade a
Field's captured modes or revive a stale identity. Already copied history remains
readable after revoke, close, reset, or binding replacement and retains no backing.

`declared_length(namespace, "Record")` returns `Unknown`: an opaque declaration
contains no runtime length. `reply.universal_positive()` also returns `Unknown`,
even after an explicit read returned 2. Declared names/default syntax, historical
schema observations, immutable returned values, and private protected-use permits
have different lifetimes. A retained integer 2 stays 2 after a checked write of 9;
it establishes no predicate about future or all provider values. Source-only
analysis uses the existing `analysis::analyze`, Namespace, and Typed APIs and
never dispatches a provider to discover these facts.

Native protocol errors are `Association`, `AlreadyTaken`, `Unknown`,
`Unavailable`, `Cancelled`, or `Data(DataError)`. Checked call failures print the
underlying data variant directly (`Denied`, `Stale`, `Closed`, `Profile`,
`Budget(CopyBytes)`, etc.); service and direct cancellation failures print
`Unavailable` and `Cancelled`. Missing bindings remain `Name`, unsupported fields
remain `Unsupported`, and poison is `Failed`. No refusal fabricates an empty
successful Schema. `set_metadata_available(false)` disables only the delayed
service, including publication of captured replies, without altering grants or
ordinary synchronous data operations.

Default metadata pending capacity is four per Host, shared by all direct
Executions and Scopes. `MetadataLimits::pending` only tightens that ceiling.
Schema reservations count against the same Host/provider table limits as ordinary
synchronous schema creation. Binding replacement releases its old reservations;
the old pending call remains a bounded tombstone until it receives Stale or is
cancelled/dropped. Field requests reserve no descriptor capacity. Snapshot
observations use the existing provider count, full fixed-payload byte bound,
live CopyBytes and cumulative CopiedBytes budgets. A successful capture commits
CopiedBytes once. Dropping the last payload alias releases live bytes and the
observation count, never cumulative copies. Wrapper/source/control/allocator
storage is outside this native payload quantity; it is not a whole-heap bound.

Direct `cancel_metadata` answers Cancelled once. Dropping a ticket has no effect;
dropping a taken reply leaves the request pending until cancellation/reset/drop.
Execution disposal releases its private prepared reply and reservations. Successful
reset and Host wrapper disposal invalidate pending cells, while exported history
keeps only its copied payload. Failed reset preflight preserves the old state.

For a scoped task, query `metadata_ticket`, take its reply, then submit with
`Scope::publish_metadata`. Submission only queues the authentic reply and returns
Waiting. `drive` performs protected publication only when both observation and
delivery budget remain, charging one of each for success or a matching error.
Cancellation/deadline/sibling checkpoints run first. Changes between queuing and
drive therefore remain observable. A missing reply does not become a Work job or
automatically publish. Scope terminal policy remains TaskEnd Cancelled/TimedOut,
separate from direct checked Cancelled faults. All tickets and replies remain on
their original owner thread.
