# Portable data structures

`library::ds::SOURCES` selects seven source modules: `std`, `std.ds`,
`ds_limits`, `std.ds.dict`, `std.ds.set`, `std.ds.queue`, and `std.ds.heap`.
Prepare the `std` root with `library::prepare`. The 14 modules in `JSON_SOURCES`
combine the collections with `std.codec`, `std.codec.json` and the five JSON
implementation sources under a single `std` facade.
The existing `library::SOURCES` remains the path-and-JSON profile. The
canonical root `ds_limits` is reexported as `std.ds.limits`: ordinary source
imports cannot directly select a sibling file without a facade cycle.

```fipe
use std.ds.[dict, limits]
e: dict.Dict<Integer, String> = dict.empty (limits.Limits 2 100)
a = dict.insert --dict e --key 7 --value "seven"
a | { Ok d => dict.get d 7, Err error => Err error }
```

Every function is collection first. Argument labels are the names below.
All collection storage and constructors are private. Updates return a new
value, preserving aliases on success, typed refusal, and comparator Fault.

| Module | Public checked surface |
| --- | --- |
| `dict` | `Dict<K,V>`; `empty(limits)`; `get(dict,key)`, `contains(dict,key)`, `insert(dict,key,value)`, `remove(dict,key)` with `Eq K`; `keys(dict)`, `values(dict)`, `entries(dict)` |
| `set` | `Set<T>`; `empty(limits)`; `contains(set,value)`, `insert(set,value)`, `remove(set,value)`, `union(left,right)`, `intersection(left,right)`, `difference(left,right)` with `Eq T` |
| `queue` | `Queue<T>`; `empty(limits)`; `push(queue,value)`, `pop(queue)`, `peek(queue)` |
| `heap` | `Heap<T>`; `empty(limits)`; `push(heap,value)` with `Ord T`; `pop(heap)`, `peek(heap)` |

`empty` returns its collection directly. All other operations return
`Result<value, limits.Error>`. Dict get and queue/heap peek return `Maybe<T>`
inside `Ok`; pop returns `Maybe<T * Collection<T>>`. Dict projections return
`Vec`, with entries containing key/value tuples. Missing differs from a
present `Nothing` or `json.Null`. Error constructors are `InvalidKey`,
`InvalidOrder`, `EntryLimit`, and `WorkLimit`.

Dict and Set retain insertion order and the first equal key representative.
Dict replacement preserves its slot. Missing removal preserves the value;
removing and reinserting appends. Union emits left elements then absent
right elements; intersection and difference retain left representatives and
order. Set results retain left limits, including an operation's single fresh
work allowance across processing the right input. Queue is FIFO. Heap stores
an ascending Vec and emits the minimum, with FIFO ordering of equal
priorities. It is a sorted queue, with quadratic resident validation, rather
than a binary heap or constant-time deque.

Keys keep ordinary checked generic identities, including custom Eq/Ord,
tuples, finite floats and signed zero. Producers must supply deterministic,
stable, lawful equivalence and total order consistent with equality. Shapes
cannot prove these laws. Dict/Set check query reflexivity, each compared pair
in both directions, and reject a query matching multiple stored distinct
representatives. Heap push checks incoming self equality/order, validates
Eq and Ord in both directions for every candidate pair, and checks all
ascending pair positions. Observed nonreflexive keys give InvalidKey;
observed order contradictions give InvalidOrder. These finite checks cannot
prove arbitrary callback laws or future stability. Heap pop/peek trust the
validated immutable state and producer stability.

The source algorithms require no Host or FFI calls. Deliberately effectful
comparison members retain their producer's requests and admission contract.
Comparator Faults remain Faults, and external effects do not roll back.
A NaN or an infinity from a host is refused before it reaches a script, with
[few exceptions](runtime-admission.md#when-host-calls-are-checked); Rust
producers remain responsible for delivering admitted values.

## Inclusive logical bounds

`Limits { entries: Natural, work: Natural }` is retained in each collection.
There is no fixed default ceiling. Each operation starts a fresh allowance;
empty collections accept zero bounds. Capacity checks precede larger
candidates, and replacement/duplicate insertion consumes no new entry.

Work counts explicit source collection visits, key Eq/cmp calls, and outer
sequence slots constructed or copied. Charge before work. A fold visit is
one; map/enumerate each charge a visit and output slot. A literal singleton
costs one slot, and concatenation costs one per copied output slot. These
are separate from tuple/scalar/Result/Maybe wrapping and meter arithmetic.
An immutable shared return has no copied-slot cost. Eq/cmp charges count
key comparisons, including derived key comparisons as one source call.
Budget, capacity and index comparisons, Bool/Ordering result checks, and
Result branch bookkeeping are excluded from this logical meter; actual
VM fuel and runtime measurements include them. Internal structural walks
remain independently subject to VM fuel.

For Dict/Set, let n be stored length and i a zero-based matched index:

| Operation/path | Work |
| --- | --- |
| Shared Dict entries; empty keys/values | 0 |
| Dict keys/values | 2n |
| Full key scan | 1 + 3n (self Eq, n visits, 2n directed Eq calls) |
| Dict get, found | scan (indexed inspection is a direct read) |
| Contains; missing get/remove; duplicate Set insert | scan |
| New Dict/Set insert | scan + n + 2 (singleton and concat output) |
| Dict replacement | scan + 4n (enumerate then map) |
| Found Dict/Set remove | scan + i + n + 2(n−1) (take, drop, concat) |
| Set union | right length visits + the successive scans/appends above, one shared allowance |
| Set intersection/difference | left length visits + scan right for each left value + each retained append (current output length + 2) |

Queue push costs n+2; nonempty pop costs 2n−1 (n drop visits, n−1 output slots). Peek and empty pop cost 0; first/nth are direct reads rather than source traversals.
Heap pop/peek use the same charges. Heap push costs incoming self Eq/cmp
(2), n resident fold visits, four calls per insertion-position pair until
inserted, and each append's literal slots plus concatenation output slots.
Appending one element to a prefix of length k costs k+2; inserting a pair
costs k+4. If needed, a final singleton append follows. Candidate validation
of m=n+1 elements costs m outer visits plus m² inner visits plus 4m² Eq/cmp
calls. Empty-heap push therefore costs 10. Refusal may happen at the first
contradiction or exhausted charge, before later work.

These counters bound a documented logical source model. They do not meter
hidden VM clones, deep key comparisons, allocator bytes, CPU time, peak
memory, or physical copied bytes. Use VM fuel independently and qualify
actual workloads and targets. Repeated immutable appends can copy many
outer slots; Heap push validates every candidate pair. No hardware fit,
zero-copy, O(log n), or allocation guarantee follows from logical work.
