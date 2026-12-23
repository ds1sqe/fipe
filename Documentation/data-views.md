# Checked record views and synchronized mutation

The optional lifecycle Host fixture supplies `app.data`; it is not a Core service or
an RTOS port. Call `SharedRecord::attach` and register the resulting native
`Attachment` with `Host::register_data`.
Each original `work::Context` imports that module as `data`. Its pending Machine call
supplies the original Record, Field or Schema witness. Names and metadata grant no access.
`work::Context` and `work::Progress` need `fipe-host-runtime`'s `runner` feature:
`fipe-host-runtime = { version = "=0.2.7-dev", features = ["runner"] }`.

```fipe
data.fetch_add (data.record "shared") 1
```

`record` selects an active native binding. `field record "counter"` (or `"tag"`) creates
a strict Field; `read` and `write` use it. `schema` creates an immutable schema resource;
`read_schema schema "counter"` reads the current row under that still-valid schema.
`Host::data_schema` returns descriptive metadata, including original source/Site,
source/binding/schema/data revisions, names, offsets, format and physical feature order.

The shared record owns sixteen bytes encoding two signed little-endian i64 fields.
The record has shape `[2]`, stride8, Host device and alignment1. A Field has logical
shape `[1]`, extent8, at offset0 or8. Safe byte conversion supplies values; no aligned
i64 pointer is exposed. Counter/tag reorder physically moves their bytes and changes
schema+data revisions atomically. Unsupported shape, stride, width, extent, dtype,
device, alignment, field or null/conversion form refuses before access.

A successful write, even of the same value, stales every captured Field. Reads leave
data revision unchanged. A data-only change preserves schema validity for current-row
`read_schema`; metadata never asserts that an earlier row value is unchanged. Reorder
stales old Field and Schema resources. Native source replacement changes source+data
and stales both; the live Record continues resolving the semantic counter. Local binding
replacement or Context reset invalidates old Record resources too. Reset keeps native
registrations/grants and cumulative budgets, after all epochs are preflighted.

Schema, read, write and atomic permissions are independent current attachment grants.
Field creation requires schema and captures available read/write modes. Later rights
cannot upgrade that Field; current revocation denies use. Regrant permits only an
originally captured mode with still-current revisions. Schema inspection returns no
row values and requires schema permission; `read_schema` additionally requires read.
Retired controls cannot reauthorize replacement bindings.

`get`/`set` serialize individual Mut operations. Separate get/add/set can lose updates.
Atomic `load`/`store` additionally require atomic permission; `fetch_add` requires read,
write and atomic, returns the old value and publishes a checked sum in one mutex guard.
Exact Fipe Integer inputs must fit i64; overflow/underflow leaves bytes, revisions and
success counters unchanged. No lock-free or hard OS-latency guarantee is made.

A strict Field operation admits one exclusive retained permit before native byte use,
then releases the local table borrow and mutex before test coordination or reply.
Competing row access/reorder/replacement returns Busy during that interval. Close and
revoke deny future admission; one already accepted bounded permit completes. A poisoned
record returns Failed. Native registrations, Field entries and accepted permits can all
retain storage until disposal. No callback or channel wait runs under the data lock.

Each shared record fixes its own limits of Backings1, BackingBytes16, Views44,
CopyBytes1024 and cumulative CopiedBytes1024. Other native-job/I/O dimensions are zero.
Host tables allow at most four bindings, Fields and Schemas each. Each record
can impose tighter limits. It allows at most 11 attachments over its lifetime
and four observation payloads of at most 256 bytes each. The payload charge
is `size_of::<SchemaPayload>()`, shared until the last observation owner
releases it. It includes inline padding and static name slots.
Arc headers, controls, allocator overhead, source text and general Core heap are excluded.
Scalar replies do not invent eight-byte I/O charges. Cumulative copies never reset.
Metadata and weak grant controls retain no record storage or reacquisition authority.

The qualification harness starts exactly ten OS owner threads. Each constructs its own
Context, Session, Host and checked Program, then makes1000 actual checked fetch-add calls:
counter10000/tag7. Concurrent physical reorder preserves that result. A separate enforced
read-all/set-all interleaving of real checked get/set calls ends at1000. No Rc VM values
cross threads. Only native attachments and channel/report values do.
An owner guard tracks each spawned handle. A spawn, preparation, data source
or parent failure, a panic or a missing read triggers an abort. The guard
wakes and joins every started worker. A timeout requests rescue and never
stands for physical completion. General Fipe graph transfer, universal facts and actual
application/RTOS qualification remain separate plan requirements.

Delayed `request_schema` and `request_field` calls suspend as
`work::Progress::Metadata`. Their copied descriptions and eventual protected
publication are specified in [metadata-facts.md](metadata-facts.md). Existing
synchronous calls retain their original behavior; a metadata reply is historical,
and a returned descriptor still validates at physical use.
