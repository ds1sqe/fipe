# Copied VM operations

The runtime copies the VM operations its generated code calls, one VM
family per file of `src/ops/`; the pipeline crates' APIs are unchanged.
Each row names a copy, the pipeline-crate file it copies from, and the
FNV-1a 64 hash of that file's text when the copy was last reviewed.
`tests/drift.rs` hashes each source and fails when one changed: review
the copy against the change, then re-bless with
`FIPE_BLESS=1 cargo test --test drift`.

A row marked *rewritten* is no copy of the VM's code: what the VM does
as a native frame resumed with each value it waits on is plain
recursion here, calling machine code where the VM's frame waits. Its
source is still hashed, and the drift fixtures of the backend
(`../../backend/codegen-x64-elf/tests/fixtures/drift/`) run each family on the VM and natively.

| Copy | Source | Hash | What |
| --- | --- | --- | --- |
| `src/ops/budget.rs` | `backend/vm/src/vm/budget.rs` | `dc33238ef61975f5` | paying nodes and units; every native's size term |
| `src/ops/natives.rs` | `backend/vm/src/vm/natives.rs` | `d10c3cc40dbf399f` | the natives' table by prelude label and declared type; the members a walk consults |
| `src/ops/immediate.rs` | `backend/vm/src/vm/immediate.rs` | `56d917117964e921` | native dispatch, simple operations and shared argument helpers; a Fault where a list function meets a written `Items` value |
| `src/ops/immediate.rs` | `backend/vm/src/vm/step.rs` | `882dc564bed2e5c2` | a leaf value |
| `src/ops/immediate/construction.rs` | `backend/vm/src/vm/immediate/construction.rs` | `c54c4532f054b6c1` | literals, reading, zero and default values |
| `src/ops/immediate/members.rs` | `backend/vm/src/vm/immediate/members.rs` | `ead3cce1ba2f7132` | structural comparisons, display, length and concatenation |
| `src/ops/immediate/numbers.rs` | `backend/vm/src/vm/immediate/numbers.rs` | `2dd89784ca33ec0f` | arithmetic and floating-point operations |
| `src/ops/immediate/outcomes.rs` | `backend/vm/src/vm/immediate/outcomes.rs` | `b3582630655b1468` | mapping, chaining and choosing outcomes |
| `src/ops/immediate/sequences.rs` | `backend/vm/src/vm/immediate/sequences.rs` | `53214c9a3968384a` | sequence callbacks, element access and transformations |
| `src/ops/immediate/strings.rs` | `backend/vm/src/vm/immediate/strings.rs` | `e18a71cbb47ead18` | text conversion, splitting, joining and search |
| `src/ops/slots.rs` | `backend/vm/src/vm/assign.rs` | `1d0c83a9d1feef88` | every rvalue but a use and a field into a local, including ordered `Admit` callee/argument transport; checked `Convert` modes use `predicates.rs` |
| `src/ops/slots.rs` | `backend/vm/src/vm/step.rs` | `882dc564bed2e5c2` | a field read, a switch's key, an unset global's body run first, or its Fault at the reading site when it has none |
| `src/ops/slots.rs` | `backend/vm/src/vm/globals.rs` | `4fde5b5ea92b5e32` | the globals a step reads, before it runs |
| `src/ops/calls.rs` | `backend/vm/src/vm/calls.rs` | `f306990d087a99d5` | the callee kinds and native calls |
| `src/ops/calls.rs` | `backend/vm/src/vm/step.rs` | `882dc564bed2e5c2` | a call terminator: its witnesses and result type substituted |
| `src/ops/calls.rs` | `backend/vm/src/vm/drive.rs` | `7641bf16595ef8f8` | what an invocation runs |
| `src/ops/calls.rs` | `backend/vm/src/vm.rs` | `44a684fc6b486147` | a host call and its reply, with the `with` environment and the main lines kept; a module's init body before the main |
| `src/ops/calls/rows.rs` | `backend/vm/src/vm/calls/rows.rs` | `7b36cc4dcf0beac0` | dispatch, receiver adapters, selected rows and definition invocation |
| `src/ops/calls/rows.rs` | `backend/vm/src/vm/pending/invoke.rs` | `13bba49deafec0ab` | supplied targets and caller result |
| `src/ops/calls/values.rs` | `backend/vm/src/vm/calls/values.rs` | `94c28491ad9119db` | receiver admission, eval/apply and ordered guard admission, partial/beyond transfers |
| `src/ops/calls/values.rs` | `backend/vm/src/vm/pending.rs` | `ee8b13a6dbce3467` | lazy source-owner/index guard selection and ordered current-argument updates; synchronous instead of resumed frames |
| `src/ops/calls/callables.rs` | `program/value/src/value/typework.rs` | `53bd68818d7a81c0` | charged iterative semantic C/closure meanings and raw predicate Type materialization: Read/Finish, substitution, limbs, Session modes and guarded partial roots |
| `src/ops/calls/callables.rs` | `backend/vm/src/vm/resource.rs` | `788f2623986ee8c6` | guarded closure copies and the choice of how to copy each closure meaning |
| `src/ops/mod.rs` | `backend/vm/src/vm.rs` | `44a684fc6b486147` | a Fault at a node; a frame's witnesses substituted in a type |
| `src/ops/mod.rs` | `backend/vm/src/vm/step.rs` | `882dc564bed2e5c2` | the `Line`, `Store`, `Push` and `Pop` statements; the excluded-block `Defect` |
| `src/ops/mod.rs` | `program/value/src/value/typework.rs` | `53bd68818d7a81c0` | the test for charging the full resource price |
| `src/ops/dispatch.rs` | `backend/vm/src/vm/dispatch.rs` | `a069daf3359d67d7` | a row by a witness or a value's tag; a packed receiver unpacked |
| `src/ops/dispatch.rs` | `program/mir/src/mir/dispatch.rs` | `9ee3c792dc0bc5e2` | a row by type or head meaning; the witness substitution (`substitute`, `fixed`, `map`) |
| `src/ops/dispatch.rs` | `program/hir/src/hir/owned.rs` | `8a2b316b4a4fa597` | iterative destruction and structural equality of owned types |
| `src/ops/walk.rs` | `backend/vm/src/vm/walk.rs` | `a4e6f406da59778d` | the `eq`, `cmp` and `show` walks by tag, a written member where met |
| `src/ops/walk.rs` | `backend/vm/src/vm/defaults.rs` | `28d36870e81fcc6c` | the default of a type, a written `default` where met |
| `src/ops/walk.rs` | `backend/vm/src/vm/pending/invoke.rs` | `13bba49deafec0ab` | a written row by a type or a value's tag, and its call |
| `src/ops/higher.rs` | `backend/vm/src/vm/pending.rs` | `ee8b13a6dbce3467` | *rewritten*: `map`, `fold`, `filter` |
| `src/ops/higher.rs` | `backend/vm/src/vm/pending/sum.rs` | `560829846b0c0f57` | *rewritten*: `sum` (its `add` row by the result type) |
| `src/ops/higher.rs` | `backend/vm/src/vm/order.rs` | `9801fd5b7e8eb0cc` | *rewritten*: `sort` (the VM's merge order), `count` |
| `src/ops/predicates.rs` | `backend/vm/src/vm/predicates.rs` | `ad7d9e932b7d0bc9` | *rewritten*: root snapshot and per-component preparation, immediate leaf payment, creator-bound witnesses; branch and checked conversion verdicts |
| `src/ops/predicates.rs` | `program/value/src/value/typework.rs` | `53bd68818d7a81c0` | charged raw Predicate snapshot/preparation traversal; Type events delegate to the existing `calls.rs` engine |
| `src/ops/predicates.rs` | `program/hir/src/hir/owned.rs` | `8a2b316b4a4fa597` | iterative owned Predicate forest cleanup; Test meanings drain through the existing Type forest |
| `src/ops/predicates.rs` | `backend/vm/src/vm/resource.rs` | `788f2623986ee8c6` | predicate witness snapshots and copies of guards and guard lists |
| `src/ops/predicates.rs` | `backend/vm/src/vm/step.rs` | `882dc564bed2e5c2` | witness capture and root snapshot before running a Test terminator |
| `src/ops/predicates.rs` | `backend/vm/src/vm/assign.rs` | `1d0c83a9d1feef88` | witness capture and root snapshot for a checked conversion |
| `src/ops/predicates.rs` | `backend/vm/src/vm/entries.rs` | `df86ca219305742f` | the root snapshot and preparation of an owned predicate run |
| `src/ops/entries.rs` | `backend/vm/src/vm/entries.rs` | `df86ca219305742f` | projected components and creator-bound guards; ordinary snapshot before empty-component capture/run bypass, function-local attachment before snapshot |
| `src/ops/entries.rs` | `backend/vm/src/vm/step.rs` | `882dc564bed2e5c2` | the `Enter` statement |
| `src/ops/casts.rs` | `backend/vm/src/vm/casts.rs` | `2bb144514d3aa316` | the casts' rows |
| `src/ops/fits.rs` | `backend/vm/src/vm/fits.rs` | `fbc560f1be7c371c` | the shape a reply must have, whole |
| `src/ops/fits.rs` | `program/value/src/value/resource.rs` | `68a3bd7f7be26021` | proof-independent logical data traversal and visit and edge charges in the native carrier scan |
| `src/ops/fits.rs` | `program/value/src/value/current.rs` | `f1f6679362f7ed08` | allocation identities used to memoize receiver and reply fits |
| `src/abi.rs` | `backend/vm/src/vm/frames.rs` | `879d3adceb0ad866` | a frame's locals as it opens |
| `src/start.rs` | `backend/vm/src/vm.rs` | `44a684fc6b486147` | input fit before main and replacement of its last line with the applied result |
| `src/ops/priced.rs` | `backend/vm/src/vm/resource.rs` | `788f2623986ee8c6` | the frozen reply and input expectation and its meaning templates |
| `src/ops/priced.rs` | `program/value/src/value/current.rs` | `f1f6679362f7ed08` | packed metadata, current type, pack validation |
| `src/ops/priced/typework.rs` | `program/value/src/value/typework.rs` | `53bd68818d7a81c0` | charged type materialization, equality and substitution used by resource pricing |
| `src/ops/priced/receiver.rs` | `backend/vm/src/vm/fits.rs` | `fbc560f1be7c371c` | a source or retained receiver fitted at the full price |
| `src/ops/priced/unpacking.rs` | `backend/vm/src/vm/dispatch.rs` | `a069daf3359d67d7` | operand preflight, charged unpacking and the resource pair |
| `src/ops/priced.rs` | `program/value/src/value/resource.rs` | `68a3bd7f7be26021` | data-only traversal of shared values and its visit and edge charges |
| `src/ops/priced.rs` | `backend/vm/src/vm.rs` | `44a684fc6b486147` | the remaining budget available for resource work |
| `src/ops/priced.rs` | `backend/vm/src/vm/assign.rs` | `1d0c83a9d1feef88` | validation of a packed field receiver before reading its payload |
| `src/ops/priced/matches.rs` | `backend/vm/src/vm/resource/matches.rs` | `a2e1fc7dd57eaaca` | concrete types, pattern matching and dispatch row selection |
| `src/ops/priced/matches.rs` | `backend/vm/src/vm/dispatch.rs` | `a069daf3359d67d7` | charged selection by type, head meaning or packed layer |
| `src/ops/priced/capture.rs` | `backend/vm/src/vm/resource/capture.rs` | `d8700cb9fd178f11` | capture of the frozen expectation, resource summaries and required stamps |
| `src/ops/priced/fits.rs` | `backend/vm/src/vm/resource/fits.rs` | `0d55e5105a57ddd6` | fitting replies and inputs to the frozen expectation and naming a mismatch |

The reviews below are records of their time and keep the paths of the
single `fipe` crate they were written against: `src/vm.rs` and `src/vm/`
are now `backend/vm/src/vm.rs` and `backend/vm/src/vm/`, and
`src/value/` is now `program/value/src/value/`.
`src/compile/dispatch.rs` is now `compile/src/compile/dispatch.rs`; the
selection code its rows watched moved to
`program/mir/src/mir/dispatch.rs`. `src/ops/` and `src/abi.rs` are this
crate's own paths.

## VM lifecycle/context review (2026-10-23)

The two vm.rs rows were reviewed from source399fb75a68acb455acfb84918d5d9947653a49a0
(FNV41ba18cbe822b93b) to SHA256
cce823e7c106a4c922beb32aa12beff5c7293417da655ef565167665240df1e7.
The delta is an InputError doc break, additive Machine::abandon, and fresh-Tables
cache reset. The copied host/reply, Fault and witness-substitution behavior is
unchanged. Native startup creates and takes one fresh State per Program, with
synchronous Host replies; it has no reusable Machine context or suspended-call
abandon API requiring adaptation. Other provenance rows remain unchanged.

## Receiver callable witness metering review

The receiver-adapter vm.rs/step/assign/calls/entries/pending changes are
mirrored for the new C witness; the separate supplied-result carrier is
identified below. Other ordinary witnesses keep
their prior charging policy. Native calls::copied_callable follows the exact
resource::materialize Read/Finish and fixed_session schedule in one guarded
iterative pass. Dynamic transport precedes row selection; static closure
capture, partial/full invocation, guard attachment and beyond-guard transfer
copy C through its receiver_contexts protocol_result slot. Full projection
stays after receiver admission. Native ABI enter copies the projected result
into its hidden Meaning owner; it does not retain the full C after peeling.
These are source-review anchors; runtime parity and exact-source drift are
separate checks.

## Supplied-result and shared logical policy provenance

The `calls.rs` / `pending.rs` row covers supplied Host target routing and its
actual caller result. That result is materialized and paid even for ordinary
resource-free calls; this is separate from the receiver adapter's C carrier.
Other ordinary raw operation witnesses keep their existing substitution policy.
The `value/resource.rs` row watches the shared logical data traversal API used
by native admission; the runtime calls that API rather than copying a walker.
These registrations distinguish the shared API dependency from copied logic.
Changes to predicate context require a fresh exact-source review before the
recorded hashes are updated.

## Predicate and admission provenance

Predicate and entry copies retain creator-ID witness associations, resolve
current Session meanings even with an empty captured context, and preserve
capture and leaf payment order. The hidden-context ABI is the second argument.
Ordinary empty projected components bypass capture; function guard attachment
does not. Source hashes include private tests, so a private-test-only change can
require a provenance update without changing the copied production behavior.

Native resource-program and resource-value refusal remains separate from
ordinary logical data scan accounting. These hashes do not convey resource
authority or certify the behavior of every handler. Changes to a watched source or its
native consumer require source review before updating the recorded hash.

## Bound argument admission and guard-copy work review

This review uses upstream snapshot
`a364946a39b6150d9a5b5ecb55be58cdd132f460b05be6001224859b90a85491`.
The source hashes cover complete files, including private tests. The shared
dispatch matching/substitution region is unchanged; compiler adapter-demand
payload and fallback changes do not require a duplicate native emitter.
Core suspension/return enums become synchronous ordered argument updates here.
Both paths retain source-owned guard indices, current same-slot values and
creator witnesses, and discharge guards only on private copied aliases.

Ordinary native Entry first owns a charged predicate snapshot, then projects
components. Empty components skip witness capture and runs, not that snapshot.
Function-local Entry attaches guards before an ordinary snapshot is taken.
For branch and checked conversion, native borrowed traversals mirror Core's
snapshot and working preparation. Per-component preparation occurs only when
that component is reached. Native Predicate Type work delegates to
`calls.rs::predicate_type_mode`; it is not a second Type-copy engine. Nonzero's
one-unit payment occurs before any later preparation or test-meaning work.

Raw Predicate/Test syntax preserves Parameter and Session identities. Closure
meaning copies use the reviewed semantic Session mode; the ordinary unguarded
policy is unchanged. Fees precede copied slots/nodes and fallible operations
retain Forest/Types ownership until publication. Final Guard destruction uses
the linked Core value type and iterative predicate/type cleanup; this changes
Rust owned-field move/struct-update compatibility, not value representation,
wire protocol or resource authority.

Source review, home private deep-copy/failure checks and complete home native
and LLVM equivalence targets support this correspondence. The two full targets
each passed 69 primary tests, including every drift fixture, on this snapshot
(proof `1988eee784485634768590c06f31379539377b0888c099b51f1d16d37a6ba42d`).
Native `holds` still uses recursive execution; iterative copying/destruction is
not a claim of arbitrary predicate execution depth. Public Session producer,
backend/platform and release gates remain separately tracked. Refreshed hashes
record reviewed upstream bytes, not source equality or universal safety.

## CI helper-move provenance reconciliation

The preceding bound-admission review is historical a364 evidence. That helper-move review used source identity
`06db593ccac2b6353c2ab8781e6eda081867f531952c62e1937b1e09715215b4`.
Hashes cover complete source files, including private tests.
Core helper moves retain the reviewed operand, payment, owner and publication
order. Later Field extraction and selected-row unpack helpers preserve packed
validation, conditional payment and receiver-false behavior; native remains the
reviewed resource-free/refusal specialization.

Native deferred-guard appending retains the source owner across every copied
guard, after the first returned-closure copy succeeds. Closure-meaning extraction
returns owned Types while captures remain outer. Predicate Finish extraction keeps
charges and the no-output bypass in the outer loop; no operation price changes.
These helper-only correspondences add no resource transport or execution-depth
claim. Private-test and startup-helper cleanup changes provenance bytes without
changing the copied production behavior. Recorded hashes identify the reviewed
source; they do not replace exact-source drift or backend qualification.

## Composite-result projection provenance

ResourceStep and the projection errors are additive Rust embedding APIs. Frozen
result paths and their Budget refusal belong to a suspended Machine call; only
explicit pending-result selection can latch that refusal. Native execution rejects
marked Programs and has no pending getter. Its ordinary synchronous host reply,
Fault attribution, predicate preparation and Type materialization remain unchanged.
The fallible frozen-stamp lookup constructs resource descriptors, not native Type
copies. Shared logical-data traversal and iterative forest cleanup are unchanged.
These reviewed source hashes add no native resource transport or authority.

## Semantic Prelude namespace review

The natives copy now reads `Tables.prelude_namespace`, matching the VM.
Checked lowering supplies actual Prelude identity; display labels cannot
authorize native execution. The table mapping and operation implementations
are otherwise unchanged. Shared `value::Prelude` supplies the same identity
to runtime values; native startup already rebuilds checked tables from sources.

## Admission-era VM review (2026-11-06)

Every row was reviewed against the admission changes to its source,
from the blessed bytes to 68ad414. Nearly all of them only add
checked-path work: proof quotas (`Work::nodes`, `edges`, `proof`,
`allocation`), invocation shapes, checked meanings and frame
reservations. Each is a no-op or `None` without an admission meter or
checked shapes, which native execution never has. The rest are
behaviour-preserving refactors: iterative drains of owned values,
`select_by_head_with_work`, a worklist `unify` and `unbound`,
`unpack_borrowed`, a visitor that stops at the first unset global,
`adapter_prefix` and `peel_protocol_result`, and `Callback` call
sites. Ordinary fuel charges are unchanged.

One ordinary change was mirrored: the VM's `sum` now selects the
written `add` row by its result type before the accumulator's tag, so
a generic row binds its witnesses. `walk.rs` takes that selection type
and `higher.rs` passes it; the `sums` drift fixture covers it. The
`compile/dispatch.rs` lowering changes (a materialized capture
receiver, contract recording) change only the shared MIR, which both
backends consume; the copied selection and substitution functions
behave as before.

## Session dispatch cache review

The VM now refreshes its native member indices when the dispatch table
count grows, even if no declaration was added. Both ordinary and checked
native tables record that count at construction. Native `State::new`
(`src/ops/mod.rs`) already builds fresh natives for its complete Program;
it never reuses a Machine across session entries, so no runtime copy
changes. Member selection, operation behavior and charging are unchanged.

## Written member precedence review

The compiler's full-type and head selectors, the VM's metered full-type
selector, and both native selectors now share
`hir::Implementation::replaces_derived`: a matching written row displaces
an earlier derived fallback. Field priority, ties between written rows,
matching, row indices, inspection order and per-row charging stay the same.
Native `src/ops/dispatch.rs` calls that shared policy at both selection
sites; its unification and witness materialization are unchanged.
The `resource.rs` ledger row covers the same reviewed selector change;
its copied callable/meaning materialization region is unchanged.

## Checked derived-default body provenance

Derived defaults with declared field expressions now lower to ordinary checked
zero-argument definitions. Both backends consume those shared bodies; the
runtime's default walker still selects a row before its structural fallback.
`hir::Definition::derived_default` identifies generated fallback bodies.
All five selectors call the shared `Implementation::replaces_derived` policy
with their Tables, so a matching written row replaces either a structural
derivation or a generated default body. Native dispatch mirrors both selector
calls. The resource.rs selector change is outside the callable materialization
region copied in calls.rs; that copy retains its existing type-copy policy.

## Session default precedence and selector-test review

The shared `hir::Implementation::replaces_derived` policy now orders written
members before generated default bodies, and generated bodies before type-only
derivations. Both native selectors already call that shared policy with their
Tables; no native implementation change is needed. Row indices, matching, field
priority, tie order and inspection charges are unchanged.

Both the watched `src/compile/dispatch.rs` and its native dispatch copy add a
private test using real session-produced tables to check full-type and head
selection at generated and written stages. Its production code, including both
native-copied selector calls, is byte-identical to the previous source. The
native test checks its own full-type and head selectors against the same
session stages. The updated source hash includes tests.

## Retained-call transfer review

The changes to `src/vm.rs` from `7d72d0a` add retained checked-call state,
its lifecycle resets, a stepping-driver requirement and selected-module
initialization. Native `calls.rs` and `mod.rs` use a fresh synchronous State
for a complete Program; they have no retained-call import or stepping driver.
Host replies, Fault attribution and witness substitution are unchanged.

The `src/vm/resource.rs` and `src/vm/fits.rs` changes prepay layouts only
with a transfer meter. Without one, `layout_pay`, `layout_nodes` and
`layout_edges` preserve their ordinary payment paths, and `transfer_alloc`
and `transfer_vec` do nothing. Native callable and predicate Type copies,
Session resolution, fitting and ordinary fuel retain the same behavior;
native execution has no transfer meter. The added ordinary-fit test changes
no copied behavior.

The `src/value/resource.rs` additions snapshot and reconstruct the private
ResourceCache for authenticated transfer, with private tests. The shared
logical traversal and iterative Type/Predicate cleanup APIs used by native
`fits.rs` and `predicates.rs` are unchanged. None of these deltas needs a
native code change or grants native resource authority. The refreshed hashes
record review of all four complete source files, including their tests.

## Resource identity cache review

`src/value/resource.rs` indexes the private ResourceCache by meaning and by
stamp and shares a copy-on-write snapshot of it with a pending expectation;
transfer reconstruction prepays the shared store and both indexes.
Each identity lookup in `src/value/current.rs` and each snapshot membership
test in `src/vm/resource.rs` costs one unit instead of the cache length.
Only resource pricing reaches these sites; native runs ordinary pricing,
has no identity cache, stamps or snapshot, and its copied walkers and the
shared traversal and forest cleanup APIs are unchanged. No native code
change is needed.

Standalone resource pricing changes only the VM branches previously selected
by the header's resource declaration flag. The native emitters and startup
require ordinary pricing and a supported external transport. The native
copies continue to implement the ordinary materialization, closure, dispatch,
default and fit operations. Callable and guard charges and opaque-value
traversal have their existing implementations.

## Full resource price review (2026-11-24)

A Carried program (resources only at closed positions, every reached
Host declaration a data member) now runs natively at the VM's full
price; `State::ordinary_resources` is false for it and true for the
Ordinary and Data routes, whose charges are unchanged. Each branch the
VM takes where `Work::charges_resources` or `ordinary_resources`
decides is copied:

- `vm.rs` `substitute_charged`: every `substitute`/`local_type` of a
  call terminator (all its witnesses, then its result), a derived
  callee, a dispatch witness, a closure's witnesses, a cast, a native
  rvalue, a pack and a wrapping conversion is a charged copy
  (`Frame::substitute_priced`). A body call without witnesses goes
  through `rt_call` in a program with resource declarations, so its
  result is substituted as the VM's terminator does.
- `assign.rs` `field_value` and `pack`: a pack's payload is fitted to
  its source before a field read (`rt_field_priced`, emitted only for
  programs with resource declarations); a pack pays its association,
  validation, inner link and the three units.
- `calls.rs` `bound_types`, `adapter_prefix`, `call_meanings` and
  `admit_receiver_only`, `pending.rs` `supplied_target`: row and
  closure witnesses are charged copies.
- `priced.rs` copies `select_for` and `resource_pair` from
  `dispatch.rs` and implements its `unpack_borrowed` as `unpack`.
  It copies `select`, `concrete` and `matches` from `src/vm/resource.rs`.
  Its `packed_type` and `packed_link` call the shared `current_type` and
  `links` methods. It copies `validate_current` and `capture_bindings`
  from `src/value/current.rs` and implements `substitute_bindings` from
  `src/value/typework.rs` as `substitute`. It copies `retained_receiver`
  from `fits.rs`. Its `fit` handles `source_receiver`, with `fit_nominal`
  calling `opaque` for opaque types. These functions are used at every
  selection and unpacking, in the walks' `eq`/`cmp` resource pair, the default
  walk and `zero`/`read` rows.
- `defaults.rs` `parts` and the default step's part copy.
- `resource.rs` `Frozen::capture`/`fits` and `vm.rs` `host_shaped`,
  `replied` and `admit_input`: the expectation is frozen and paid
  before the request; a reply or the std input is fitted against it,
  with its mismatch text.

No resource value reaches native execution, so each data-only scan
answers true after its price and the resource and association-proof
arms are unreachable. The VM's packs carry an association (the
distinct meanings of their two types); a native pack stands for one,
so its scan enters the payload and an association comparison pays
that count. The compiler emits no `Operand::Hidden`, whose VM read
is charged; native `rt_index` remains uncharged. `copy_closure_mode`'s
pricing branch is reached only guarded, whose price is unchanged.
A Carried program refuses the host pipe at startup, exit 2, before
any frame: its peer prices nothing. The drift fixtures, each made
Carried by an unused `Instant` function, run natively at the VM's
full fuel (`tests/per_use.rs`). `src/vm.rs` changed only by
re-exporting `NativeRoute`; its two rows are re-blessed with no copy
change.

## Written concat row review

`src/vm/immediate.rs` `concat` of a value that is neither text nor a
sequence now enters the program's `concat` row through `member_call`,
receiver at spot 1, where it was unreachable; `src/vm/natives.rs` adds
`concat` to the members. The native copies take the same branch and
member. The `src/vm/pending.rs` delta is a comment naming `Concat` among
the complete callers; its copied code is unchanged.

## Resource values review (2026-11-24)

The std host's machine now issues resource values to a Carried run on
the native Std route. `src/value/current.rs` adds
`ResourceType::current_type`, the VM's `current` with the units it
pays; the copies call it wherever the VM reads a resource value's
type, and pay those units:

- `fits.rs` nominal arm (`priced::fit`): a resource fits a resource
  meaning when its current type equals the expected one.
- `dispatch.rs` `select_for`: a resource receiver selects by its
  current type; `resource_pair` compares two current types (a
  resource's or a pack's source) after `validate_current`.
- `src/value/current.rs` `validate_current`: the full walk, each
  resource's type read, each pack's metadata and layers checked.
- `resource.rs` `Frozen::fits`: a reply's resource is compared with
  the expected witness (the direct one, or one paid for its type).
  The VM compares identities; one native run has one context, where
  an identity is a current meaning. An identity of another or a
  retired context fails the type at once, where the VM pays the walk
  to it (unreachable from the std host).
- `walk.rs`: equality and order of two resources take their written
  row, else Fault as the VM does; a pair of different resource types
  is unequal or unordered; a resource shows as `<resource>` unless a
  row is written. Equality takes a pack's written row whatever the
  other operand, and order does so before the resource pair, in the
  VM's order. `defaults.rs`: the known-type check precedes the
  resource refusal. `step.rs` `leaf`: a resource is not a leaf.

A native pack's payload is data (`Packed::from_data`); no public
constructor packs a resource with its association, so packing a
resource value Faults and the arms that read a pack's resource
association stay refused, unreachable. The host call passes the
calling frame's witnesses, with which `dispatch_external` checks the
result type before any handler. The drift fixtures, the carried and
issued-resource `per_use` tests and the runtime's resource-arm test
cover these on both backends.

## Checked receiver type review

`src/vm/pending.rs` `member_call` and `written_presence` select a row
by the value's tag as before, charged; the receiver's type only a
checked machine has (a walk's type, `len`'s and `concat`'s shape)
refines the selection on work that pays no fuel. The sum's `add` keeps
its result type on both machines. The native copies have no checked
type, so their selection and price are unchanged.

## Unset global and written `Items` review

`src/vm/step.rs` Faults a read of a global with no value and no body
at the reading node instead of panicking. `global` in `slots.rs` does
the same; `rt_global` takes the reading site (body, block, position)
from both emitters for it, and a callee global keeps its call's node.
`seq` in `src/vm/immediate.rs` and `text::join` Fault on a written
`Items` value; the `immediate.rs` and `higher.rs` copies mirror it,
and the `pending.rs` and `order.rs` starts that call `seq` propagate
the Fault. Nothing else of the reviewed sources changed.

## Host-built opaque reply review

`src/vm/fits.rs` `host_built` refuses, at a Host's opaque type, a value
holding a record, or a pack whose target type names a meaning, of a
module other than the Prelude and the one that declared the type: a
script's record laundered through the Host. A pack's payload is read
through its target, so it is not walked. `Fit::opaque` and the
frozen expectation in `src/vm/resource.rs` (`fits_nominal`) apply it
after their data check. The `fits.rs` copy has the same `host_built`;
its `meaning` arm, and `priced.rs` `fit_nominal` and `Frozen`
`fits_nominal`, apply it at the same places. Nothing else of the
reviewed sources changed.

## Resource packs review

`src/value/current.rs` moves the body of `assign.rs` `Machine::pack`
after its types into `current::pack`, which `Machine::pack` calls
unchanged, and adds three thin wrappers over the VM's own functions
under `Work::new(left)`: `Packed::pack_current` (`pack`),
`Packed::current_type` (`packed_type`) and `Packed::links`
(`packed_link`), each returning the units the VM pays. Only
`capture_bindings` stamps a pack's association.

- `slots.rs` `pack`: calls `Packed::pack_current` with what the run
  may still spend and pays its units where the run charges resources,
  else spends unbounded and unpaid as the VM's independent work. The
  copied `priced::pack`, `source_link` and the data-only refusal go.
- `priced.rs` `packed_type` and `packed_link`: call `current_type` and
  `links` and pay their units, as `current` pays `current_type`; a
  pack of data keeps its price, the same functions at the same steps.
- `priced.rs` `fit` opaque arm: copies `fits.rs` `opaque` of a source
  or retained receiver: data fits when `host_built` admits it, and a
  pack whose target is the opaque type is validated and fits.
- `Frozen::fits` (`associated`, `packed_part`): a reply or input pack
  of a resource is checked against the identities the expectation
  issued, which no public API exposes; no Host a native route runs
  returns a script's pack, so these arms still refuse.

The issued-resource `per_use` test packs an `Instant` and unpacks it
by its tag at the VM's price on both backends; the `packs` drift
fixture keeps its pins.

## Linear reply fit and charged host_built review

`src/vm/fits.rs` `visit` keeps the types each allocation was fitted at
in a map by identity: one unit per allocation looked up and one per
type it already met, on the meter of the data walk (`scan` in the
ordinary mode, `paid` in the receiver modes), so the fit is linear and
the ordinary fit pays it into the run. `host_built` takes the opaque
type and the data walk's meter: a pack whose target is that type
itself fits unwalked; any other pack's payload is walked as well as
its target type, and each allocation visited costs one unit.
`Frozen::fits` in `src/vm/resource.rs` keeps the same map, and its
`fits_nominal` passes the type and its work. `src/vm.rs` changed only
by the `Machine::withdraw` doc.

- `fits.rs` copy: `fit` keeps the map and pays the same units;
  `meaning` passes the type to `host_built`, which pays through `pay`.
- `priced.rs`: `fit` and `Frozen::fits` keep the map at the same
  price; `opaque` and `Frozen::fits_nominal` pass the type and `pay`.
  The receiver `opaque` arm has no association test: a pack holding a
  resource is made natively only by `Packed::pack_current`, which
  always captures one, so the VM's test holds for every value there.

## Call dispatch and closure application review (2026-12-14)

The VM and native runtime now keep dispatch in `calls/rows.rs` and
closure application in `calls/values.rs`. Both use `dispatched` for
selection and `adapter_call` for a receiver adapter. The VM's
`derived` shares the walk setup after either direct substitution or
row binding. Both native paths still call `walk::derived`. The native
`row` keeps the declared and definition arms corresponding to
`declared_call` and `definition_call`.

The VM's `defer_apply` selects guards beyond the body's arity before
`enter_closure` handles the current arguments. Native `call_value`
keeps that order, enters the body synchronously and applies deferred
guards and remaining arguments to its result. The callable and predicate
type copies used through `calls.rs` now live in `calls/callables.rs`.

## Pending native calls review (2026-12-14)

The VM keeps the returned values in `Pending::step` while a state
reserves space before consuming its answer. Native calls complete
synchronously. The `Native::Then` arm in `immediate.rs` calls `call_value`
directly where `then_step` starts a call and later forwards its result.
The native `higher::map`, `higher::fold` and `higher::filter` loops or
iterators combine the VM constructors with `Map::step`, `Fold::step`
and `Filter::step`, respectively. They apply callbacks in input order.

In `pending/sum.rs`, `Pending::sum` and `Sum::step` correspond to
`higher::sum`. Both select written addition by the result type and use
`zero_of` for a written zero. The member lookup and supplied targets in
`pending/invoke.rs` correspond to `walk::written_row`, `walk::member_call`
and the supplied row functions in `calls/rows.rs`. The guard jobs,
`Arguments` and `apply_step` stay in `pending.rs`. Native `calls/values.rs`
checks current arguments in order and applies deferred guards and
remaining arguments after the body returns.

## Immediate operations, walks and dispatch review (2026-12-14)

The native type operations from `program/value/src/value/typework.rs`
now live in `ops/priced/typework.rs`. The price switches `bound` and
`copied` select `substitute` and `copy` for charged substitution and
materialization. These pay for bindings or parameters before entering
`calls::type_mode`. The native `equal` and `equal_current` keep the VM's
visit order, including the numeric comparison price in `limbs`. The
native run pays for work without the VM's admission and transfer
reservations. The move preserves all seven bodies.

**Immediate operations.** Both `immediate` dispatchers retain Not, Fault,
Log, Sequence, To and Try. The six corresponding `immediate/` children
use the same names on both sides.

- `numbers::numeric_ops` dispatches arithmetic and floating-point
  operations. The VM's `arithmetic` and `limb_arithmetic` preflight
  bounded work. Native arithmetic calls the value operations directly.
- `members::structural` handles Eq, Cmp and Show. Native leaf operations
  use structural equality, comparison and display directly. The VM's
  `equal_leaf`, `order_leaf` and `comparison` account for bounded
  comparisons. `members::len` and `members::concat` each receive just
  their own operation's arguments and keep the written-member fallback.
- `construction::construct` handles literals, reads, zero and default.
  Native `read` holds the VM's Read arm. Both use `read_target` and
  `written_read`. The VM alone needs the bounded `literal` and
  `numeric_parse` estimates.
- `outcomes::outcome` handles Map, Pure, Then, Empty and Or. Native
  `higher::map` and `calls::call_value` complete callbacks synchronously.
- `sequences::sequence_callbacks` starts Fold, Filter, Sum, Count and Sort.
  Native `higher` runs them to completion. `sequence_access` handles
  lookup and slicing. `reshape_sequence` handles flattening, collecting,
  reversing and pairing. Both use `collect` for the first error.
- `strings::text_conversion`, `text_parts` and `text_search` preserve
  argument order for conversion, splitting and joining, and searching
  and replacing. The VM reserves space before constructing results.

**Walks.** VM `cmp_step` corresponds to native `cmp`. Both use
`has_written_cmp` for the packed left, resource pair, two resources and
two records in that order. Native checks the resource pair at the full
price. `intrinsic_cmp` uses `ordered_children` to queue a tie-break
before reversed children and `packed_cmp` to descend only on equal
sources. VM `show_step` corresponds to native `show`. Both look for a
written row only on resources, records and packs, then use
`show_intrinsic`, `record_pieces` and `sequence_pieces`. Native
`append_shown_return` consumes the direct answer where the VM resumes.
The VM alone projects child types and reserves traversal space.

VM `defaults::default_step` corresponds to native `walk::default`.
Both use `compound_default` for tuples and arrays and `meaning_default`
for a written default, a structural fallback or a record build. Native
invokes a written default immediately where the VM suspends.

**Spelling and dispatch.** VM `fits::spell_with` and native `fits::spell`
keep the worklist, grouping and output. Both use `spell_type`,
`spell_meaning` and `spell_list`. Meaning arguments are ungrouped,
other lists group their children. Native owns punctuation strings
where the metered VM borrows them.

VM `dispatch::unpack_borrowed` corresponds to charged `priced::unpack`.
Both use `comparison_operands` and `retained_operands`. For an opened
receiver, `comparison_sources` validates every source before the pair
loop checks `resource_pair`, `packed_sources_match` for equality only,
and `paired_operand`. Native queues cloned replacements where the VM
reports borrows. Charged `select_for` and `packed_select` stay in
`priced/matches.rs`.

Ordinary `ops/dispatch.rs` mirrors VM `select_for` and `packed_select`
with index and eligibility checks on the original value, trying the
explicit type once and then each layer's target before its source.
Ordinary `unpack` combines the VM's `unpack` and `unpack_borrowed`.
Its `comparison_operands` visits packed partners only. It saves the
result of `exposed` before comparing sources and propagates that result
afterwards. For an opened receiver, `opened_sources_match` checks both
equality and ordering and validates the captured value on mismatch.
There is no separate retained loop, source preflight pass or raw
partner fit in this ordinary path. Its `materialize` implements MIR
dispatch's `substitute`, `fixed` and recursive `map` iteratively.
`read_type` schedules substitutions and children, and `finish_type`
rebuilds each parent from its completed children.

**Resumed operations.** Native `higher::count` combines the iteration
of VM `Count::step`, the synchronous equality check for `compare_item`
and the final mapping for `finish_counts`. Native `predicates::holds`
recurses where `Run::step` settles a returned verdict and `descend`
pushes combinators. Its Test arm enters the body for `test_call`.
Neither needs a suspended frame. VM `merge/join.rs` has no native copy.
Only the session VM joins successive programs, reusing and numbering
bodies, remapping roots, receiver metadata and host contracts.

**Calls.** Native `calls/rows.rs` keeps the adapter lookup from VM
`row` and the rotation from `align_receiver` in `dispatched`.
Native `adapter_call` also includes `adapter_meanings` and
`adapter_prefix`. It builds the receiver and operation witnesses
before appending the checked callable when required.

VM `call_value` and `call_value_shaped` correspond to native
`calls/values.rs`'s `call_value`. VM `defer_apply` selects guards beyond
the arity and saves the continuation. Native `call_value` selects those
guards inline and its tail handles the work of `apply_step`, attaching
guards and reapplying any remaining arguments. VM `enter_closure`
corresponds to native `admit_arguments` for current guard selection and
the updates made by `Arguments::step`, then `enter_closure` for hidden
meanings and body entry. The native caller owns all three type vectors
through the deferred work.

## Receiver fitting and unpacking review (2026-12-14)

The native copies from `backend/vm/src/vm/fits.rs` now live in
`ops/priced/receiver.rs`: `retained_receiver`, `fit`, `fit_nominal`
and `opaque`. The copies from `backend/vm/src/vm/dispatch.rs` now live
in `ops/priced/unpacking.rs`: `preflight`, `unpack`, `open_for`,
`comparison_operands`, `retained_operands`, `comparison_sources`,
`packed_sources_match`, `paired_operand` and `resource_pair`. The move
preserves all thirteen bodies, apart from the path by which `opaque`
calls `ops/fits.rs`'s `host_built`.

## Native outcome arm review (2026-12-14)

The `Native::Then` arm that the pending native calls review places in
`immediate.rs` is now in `immediate/outcomes.rs`.

## Pending module doc review (2026-12-14)

Between `8cfc01f408225369` and `ba84ec85979466ab`, only the module doc
of `backend/vm/src/vm/pending.rs` changed: it no longer names the
lookup of a written row, which is in `pending/invoke.rs`. No native
copy changed.

## Predicate copies and row unification review (2026-12-14)

In `program/value/src/value/typework.rs`, `predicate::copy_predicate`
corresponds to `ops/predicates.rs`'s `predicate_copy`. Both pay for the
root once, then for each later job. Both use `read_predicate` to charge
and schedule children, `copy_test_predicate` to pay for the meaning
count, copy the raw types in order and pay one more unit, and
`finish_predicate_copy` to rebuild parents. Native preparation without
output pays for the same traversal and skips rebuilding. Native helpers
call `pay(units, node)` directly as the former local `charge` closure did.
Only the source reserves nodes and edges. Its `predicates_equal`,
`predicates_equal_with_work` and `equal_test_meanings` serve compilation
and have no native copy. The resource price switch, callable copies and
priced type operations are unchanged.

In `program/mir/src/mir/dispatch.rs` and `ops/dispatch.rs`, `unify` visits
pairs, `unify_parameter` checks or adds a binding, and `unify_shape`
compares leaves and queues children. As before, native unification is
uncharged. It zips children forward and pushes element before length
and parameter before result. Its stack therefore visits siblings in
the reverse of MIR's order. Both give the same verdict and the same
bindings by parameter.

## Immediate dispatch review (2026-12-15)

Both `immediate.rs` files match every `Native` directly. The six children
take the operation's inputs, with `Binary` and `Comparison` selecting the
shared arithmetic and comparison paths. The VM also groups operations
that share slice, pair or text charges. Native code calls the simple
text operations directly. Both dispatchers preserve argument order. The
VM still reserves work at the same points.

In `pending/sum.rs`, the VM now requests the addition price with
`Binary::Add`. Native `higher::sum` has no such reservation and still
adds the items in order.

## Fault reason review

The VM and native runtime use `Defect` for inconsistent engine state
and excluded blocks. Both keep `Host` for an unbound declared predicate
or an unresolved resource identity before a request. Missing stamps
after capture and cycles in fixed session types are internal defects.

The VM can receive functions from another program and descriptive packs.
The native pipe accepts packs but rejects functions. Its ordinary
dispatch keeps `Message` for a pack whose contents differ from its
description. In both default walks, a length supplied through a type
argument can still need a number. Both return `Message` for it.
The priced path runs with the built-in host. Its capture pass has
already walked the same roots and field types before capture_bindings
checks them against the same tables. A missing type there is a defect.
The VM's public packing API can receive types from another unit.

Native direct calls have no suspended VM frame or retained stepping
driver. The price helpers still charge in the same order.

The resource catalogue declaration in `program/value/src/value/resource.rs`
adds diagnostic methods in a child module. Neither the logical data scan
in `ops/fits.rs` nor the priced traversal in `ops/priced.rs` changes for it.

## Native pipe diagnostic review

`backend/vm/src/vm.rs` checks the input before running the main body
and records the result of applying the input as the last line.
`src/start.rs` keeps that order and the same input checks. The VM's
`replied` and the native `src/ops/calls.rs` both turn a complete
error reply into `Reason::Host` with the supplied text. The native
runtime keeps the first pipe or codec error separately for startup
to print before exiting without a further frame. This changes no VM
operation, call order, reply contents or charge.

## Resource lookup by the entry's mark review

`program/value/src/value/resource.rs` gains `ResourceType::registered_in_entry`,
and `ResourceType::registered` no longer matches the entry's namespace by its
label. Neither the logical data scan in `ops/fits.rs` nor the priced traversal
in `ops/priced.rs` looks a type up by namespace label, so both copies are
unchanged and only the ledger hashes moved.

## Copy of a type without arguments review

`materialize_bound` in `program/value/src/value/typework.rs` copies a type
without arguments at once instead of through its two lists, except for a
transfer, which also reserves the lists. It makes the same charges in the
same order. The native copies pay for the same visits through their own
lists, so none of them changes.

## Finite float review

In `backend/vm/src/vm/fits.rs` and `resource/fits.rs` a float that is not
finite no longer fits `F32` or `F64`. Where the type does not tell the parts,
`finite_data_only` refuses one that the walk over the data meets, at the
charges of `data_only`. `ops/fits.rs`, `priced/receiver.rs` and
`priced/fits.rs` have the same conditions at the same places. For both walks
to meet the same floats, the one in `priced.rs` no longer opens a pack without
an association, as the VM does not; it then costs what the VM's does.

## Release of deep values review

In `program/value/src/value/resource.rs` only `Values` changes, the list that
lets values go without recursion: `drain` puts the value itself on no list, so
it allocates only for the content of a packed value, and a list without nested
values is dropped in place. The data scans that `ops/fits.rs` and
`ops/priced.rs` copy, and their charges, are the same. The runtime has no copy
of `Values`; its records and packed values are those of `fipe-value` and are
let go by their own `Drop`.

`backend/vm/src/vm.rs` lets an input or a reply that it refuses go through
`Values`. Its checks and charges are the same, so `ops/calls.rs`,
`ops/mod.rs`, `ops/priced.rs` and `start.rs` keep theirs. At the end of a run
the runtime lets the result, the globals and the values of the lines go with
`Value::release`; in pipe mode the result and the lines are dropped plainly,
after a frame that takes 256 layers at most. A slot of a frame is still
dropped plainly: lists directly in lists use the stack of the run there, 256
MiB unless `FIPE_STACK` says less.
