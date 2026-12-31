# Embedding API

[Embedding](../spec/09-host.md) owns what a host supplies; this chapter owns the Rust
boundary through which a driver supplies it. The [layer ownership guide](../architecture.md)
distinguishes this boundary from an application Host and optional Standard.

## Start in another repository

The [practical embedding walkthrough](../embedding.md) covers an independent
project, pure execution, application-owned effects and the optional Standard
choice. Its [qualification checks](../embedding.md#qualification-and-limits)
use a source override. The checked examples use `fipe::admit`, which
`0.2.2` did not provide. The legacy examples
`embed.rs` and `custom_host.rs` use `compile::compile` in `0.2.2` and
`check::program` in this release. Keep source, documentation and exact
package versions matched. To try this checkout in another repository,
use a path dependency.

Start with [`examples/embed_checked.rs`](../../examples/embed_checked.rs),
which checks and admits a pure pipeline with no host members, or
[`examples/custom_host_checked.rs`](../../examples/custom_host_checked.rs),
which supplies a host function through a bound handler. The
[README](../../README.md#embed-in-rust) reproduces the complete pure example.
Run them in this workspace:

```sh
cargo run -p fipe --example embed_checked
cargo run -p fipe --example custom_host_checked
```

Both examples check a script with `Executable::check_script`, build `Offers`
from the same `Declarations` and run a `CheckedMachine`. The custom host
handles a missing-member refusal before any effect, then pairs `greet` with
its handler using [`Offer::function`](#offer-a-rust-function). `dispatch` calls
that handler and the driver
passes its reply and `CallId` to `reply`. Admission proves membership and
transport. The handler checks grants and service availability and supplies
the reply. The pure example has no host declarations, so its offers are empty.

[`examples/embed.rs`](../../examples/embed.rs) and
[`examples/custom_host.rs`](../../examples/custom_host.rs) retain the legacy
trusted path (`check::check` + `check::program` + `Machine::run`/`reply`)
for drivers that already trust their programs and routing. They do not prove host membership
or bind calls to handlers before effects. Run them with
`cargo run -p fipe --example embed` and
`cargo run -p fipe --example custom_host`.

For the standard filesystem/environment host, use path dependencies on
`adaptor/host/host` and `runner/host` from the same checkout.
The [provider](../../adaptor/host/host/README.md)
supplies `Policy` and builds the host's offers with `Host::offers`. The
[runner](../../runner/host/README.md) supplies `load_checked` and
`HostRun::run`, which checks the run against those offers before its first effect
or input read, as `fipe run` does. Its `load` and `HostRun::run_trusted`
provide the legacy trusted path without admission. Applications defining their
own capabilities can depend on `fipe` alone. Pin matching prerelease versions
across the packages you use.

To load source modules together with their `.fipei`, see
[`library::prepare_paired`](../embedding.md#prepare-supplied-source-modules).

## Register nested host modules

```rust
use fipe::decl::Declarations;

let mut declarations = Declarations::new();
declarations.module("text.open", "## Open text.\npub new: Integer -> Integer").unwrap();
declarations.module("client.open", "## Show a region.\npub new: Integer -> Integer").unwrap();
assert!(declarations.get_module("text").is_some());
```

Scripts can use `use text.open` followed by `open.new 1` or `text.open.new 1`;
`use text` also permits `text.open.new 1`. Import the function directly with
`use text.open.new`. The call request's declaration index refers to the full
`text.open` or `client.open` namespace in the program tables. The
[host specification](../spec/09-host.md#nested-host-namespaces) defines naming,
privacy and collision rules. `Declarations::submodules` lists immediate
children for tooling.

## Captured source contracts

The driver attaches an immutable `admit::Requirements` snapshot to
`mir::Program::host_contracts` as an `Rc<dyn hir::HostContracts>`.
The concrete snapshot's read-only `sources()`, `uses()`,
`body_uses(body)`, `body_operations(body)`, `rows()` and `checked_expressions()` projections retain original
generic schemes, named layouts and constraints, original parsed default/predicate
arenas, selected actual types and their lowered witness correspondence. Body use
indices and dispatch row use indices address `uses()`; each use's `source` indexes
`sources()`. `body_uses` is a projection of selected and potential uses:
`body_operations` distinguishes selected source operations, actual call blocks,
concrete row selections with receiver/bindings, dynamic candidate rows, structural
walker candidate rows and exact receiver adapters. Call block locators retain the
actual MIR argument/witness context; potential rows are not unconditional
requirements. A source's `member.provider` tells you whether the member is
an external declaration or has a written Fipe implementation.

Parsed `SourceExpression` links retain their original immutable module. They do
not establish that an expression was checked or executed; consumed checked code
is exposed separately through `checked_expressions()`. Spans, expression IDs and
whole-module equality are provenance, not portable semantic compatibility.

This API produces metadata only. It does not compare offers, admit a program,
validate retained values or prevent effects. Hand-built public `Program` literals
must set `host_contracts` explicitly. Calling `compile::compile` alone leaves it
as `None`, which means capture is missing. The VM preserves captured metadata
when it joins bodies from successive session programs.
Later table edits cannot mutate an existing snapshot, but arbitrary mutation of
public MIR is not validated by this API.

## Compare independently checked declarations

`admit::CheckedDeclarations::check(&declarations, &files, limits)` constructs
an owned source catalog without executing Fipe or calling a handler. `files`
is ordinary in-memory source context. `members()` exposes the original
`Rc<SourceContract>` schemas, retaining source generic binders, callable place
labels/defaults, receiver policy, named layouts, resource markers, parameter
bounds/default type arguments and constraints. The implicit Prelude
supplies no external declarations for the host to implement.

```rust
use fipe::{admit::{CheckedDeclarations, Limits}, decl::Declarations};
let mut required = Declarations::new();
required.module("app", "pub echo: a -> a").unwrap();
let mut target = Declarations::new();
target.module("app", "pub extra: Bool\npub echo: b -> b").unwrap();
let required = CheckedDeclarations::check(&required, &[], Limits::default()).unwrap();
let target = CheckedDeclarations::check(&target, &[], Limits::default()).unwrap();
let echo = required.members().iter()
    .position(|member| member.member.name == "echo").unwrap();
target.compatible(&required, &[echo], Limits::default()).unwrap();
```

Selectors belong to the required catalog. Comparison follows exactly those
selected source contracts and their named/default/predicate dependencies;
unrelated target APIs and source offsets do not change correspondence.
Referenced written helpers contribute canonical rooted code and actual checker
selections. A written callable's implementation body otherwise remains outside
signature correspondence. Parsed lazy defaults remain parsed: disposable checker
queries provide selection evidence where valid without consuming or evaluating
them. Identical invalid unused defaults can therefore correspond without a claim
that they will execute successfully.

`Limits` bounds distinct explicit Host/commands/file contexts, catalog entries
and transitive contract/instance visits, source/projection nodes and logical
work, including source queries, string copying and comparison. Implicit Prelude
nodes and work count without consuming an explicit module slot. Bounds are inclusive;
`LimitExceeded` is a typed refusal, not an allocator or elapsed-time guarantee.
Other typed refusals distinguish invalid source/catalog selectors, missing
members and incompatible contracts. Comparing checked declarations proves
source correspondence only. Admission still needs to check offers, transport
and reachability. The host decides resource authority.

## Requests and replies

~~~text
embed::Outcome<T> = Request(Request) | Done(T)
embed::Request    = File { stem: String }
                  | Call { declaration: usize, arguments: Vec<Value>,
                           environment: Vec<(usize, Value)> }
embed::Reply      = File(Option<String>) | Value(Result<Value, String>)
~~~

The crate calls nothing: no trait object, callback or I/O. Every effect is
a returned `Request`; the driver performs it and passes the answer to
`reply`, which resumes the step until `Done`.

| Request | Reply |
| --- | --- |
| `File { stem }`: the source of file module `stem`; the driver resolves the stem to source text | the text, or `None` when absent |
| `Call { declaration, arguments, environment }`: a run calls the host declaration `tables.declarations[declaration]` with its arguments in spot order, under the `with` keys (`tables.keys`) and values open, outermost first | `Value(Ok(value))`, a value of the declared result's shape ([MIR](08-mir.md) §Running), or `Value(Err(message))`, which Faults the run with `Host` at the call |

A source stem need not be an OS path: an application Host may resolve it from
memory or an application resource. Core and Embed perform no source I/O.
To load a file module, check `use <stem>` and answer its `Request::File`.
Giving the file's source directly to `Session::line` instead defines session-line
declarations; it does not assign that file's module identity.

A file type's `types::TypeName` retains `Origin::File(stem)` and its declared
name. For a runtime `Value::Record`, resolve `meaning` through the unit's
`tables.meanings`, then its `namespace` through `tables.namespaces`; together
the namespace and meaning label identify, for example, `geometry.Point`.
Function results share that identity across imports and fresh sessions.
Numeric table indices may differ, and normal type display may omit the module;
neither is a portable identity or a source-content fingerprint.

Sink policy is the host's: it reads each main expression line's value (a lift's
lines too) from `vm::Machine::lines` as lines end, at a request or the run's
end; the conformance host's policy heads `tests/fixtures/host/commands.fipe`.

~~~text
vm::input_spot(program) -> Result<hir::Type, InputError { spots: usize }>
Machine::run_with_input(&mut self, program, input: Value) -> Result<Outcome<
    Result<Value, Fault>>, InputError>
~~~

Host input ([host](../spec/09-host.md) §Input, output and observation) enters
the one open spot of the function the last top-level line makes, of the type
`input_spot` gives; `run_with_input` runs as `run`, then applies it, its result
the run's value and the line's in `lines`. Another open arity is `InputError`,
before any effect; input without the spot's shape Faults `Host` "the input is
not a T" at the line before the run starts. Once the modules have run, the
input passes the spot's own limit before the function's body, as an argument
would: a failure Faults `Failed` naming the entry (`Program::input`) and the
value at the line. The limits of its parts stay the host's.

## Opaque resource references

This subsection describes the working checkout's qualified resource VM API,
not a guarantee about earlier published package contents. The raw native MIR
APIs (`Unit::new`, `Unit::compile`) refuse marked programs. For both code
generators, the native commands accept a marked source program only when the
checker proves its transport ordinary, data or carried; see the
[native backend](../../backend/codegen-x64-elf/README.md). Codec data and
scalar FFI gain no resource transport.

A trusted Host or `commands` module may declare `pub type resource Table` and
operations returning or accepting `Table`. A loaded script file cannot declare
a resource type. Scripts can copy references, put them in typed containers and
capture them in functions, but cannot manufacture them from records, integers,
bytes, literals, `default` or ordinary Codec data. `Packet` remains ordinary data.
Metadata or schema is ordinary typed data supplied alongside a reference; a
reference is not its payload or a memory address.

~~~text
value::resource::{ResourceDomain, ResourceType, ResourceRef, ResourceError, ResourceStep}
Value::Resource(Rc<ResourceRef>)
ResourceDomain::new() -> ResourceDomain
ResourceDomain::issue(&self, ty: &ResourceType, key: Rc<[u8]>) -> Value
ResourceType::registered(tables, namespace, name) -> Result<ResourceType, ResourceError>
ResourceType::registered_in_entry(tables, name) -> Result<ResourceType, ResourceError>
Machine::pending_resource_type(&self) -> Result<ResourceType, ResourceError>
ResourceRef::{domain, resource_type, key}
~~~

At a `Request::Call`, `pending_resource_type` returns the exact frozen direct
resource result, including its generic arguments. The Host validates or
acquires its own entry, then wraps its opaque entry key with
`domain.issue(&ty, key)` and returns the value through the usual reply. Unit
arguments, full module markers and ordinary generic arguments retain their
checked identities. A composite result returns `NotResourceResult`: this
accessor does not guess a nested resource position. For new composite issuance
use [`pending_resource_type_at`](#new-resources-inside-composite-replies).
Already issued references may be returned inside compatible typed tuples,
sequences, records and packed values. A typed function may capture references;
an opaque or wildcard data position cannot hide one, including in captures or
partially applied arguments. This shape check does not validate an arbitrary
supplied function body's behavior.

`registered` finds an already materialized marked zero-parameter meaning by
exact namespace label and name among the modules; it never returns the
entry's own type, even when the entry's label equals `namespace`. The
entry's type is found with `registered_in_entry(tables, name)`, which asks for
the entry's namespace alone, so a module labelled `main` does not make it
`Ambiguous`. An unused declaration may return `NotFound`; a
generic type returns `NotMonomorphic`. It does not register a type, lower
source eagerly or accept an arbitrary `hir::Type`. Registered, direct and
projected witnesses describe language type identity only. Ordinary nominal
arguments carry identity too; matching labels or reused numeric slots are
insufficient.

The call's resource-relevant expected fields, arguments and diagnostic site
are frozen before its request. Nonconcrete resource identity refuses before
that request. Host input uses the same admission rules before module
initialization or the main body; invalid input arity still leaves a previous
run untouched. New resource type expansion and matching use the Machine
budget. Budget refusal before a request prevents that request; refusal while
admitting a reply follows an effect the Host has already performed and does
not roll it back. An unbudgeted Machine remains unbounded. Trusted Rust
registration and entry-key work are outside Machine accounting.
Guard/predicate copying has its separately documented logical work schedule;
this is not a bound on every historical VM traversal or external Host
operation.

A Tables context keeps identity across runs, including a new Machine using the
same tables. A Session fork or fresh Tables context gets fresh identity even
when its stamp cache was empty; withdrawal retires removed identities while
preserving surviving ones. To reuse a still-live Host entry in another checked
context, the Host explicitly wraps it with that context's validated witness.
This is not another acquisition and cannot revive a disposed entry.

The Host owns payloads, grants, liveness, entry generations and cleanup. Domain
identity and key access let it reject an old owner's alias before payload lookup,
even when a new run uses the same language Session and recycles a numeric slot.
Core type fit deliberately does not prove owner liveness. Cloning a wrapper
preserves aliases; dropping the last wrapper closes nothing. On Fault or
abandonment, the driver revokes that run's new entries without invalidating live
entries retained from earlier successful runs. See [abandonment](#abandon-unfinished-execution)
for the execution boundary; physical cleanup remains the Host's action.

Rust equality compares domain, exact checked type and key; it is not a liveness
or authority check. Structural output is `<resource>` and Debug redacts entry
keys, domains, addresses and payloads. There is no intrinsic language equality,
ordering or construction for resources; supplied Host members remain the route
for meaningful operations.

This prerelease adds a `Value` variant, so exhaustive Rust matches need updating.
`value::Closure` now drops materialized type witnesses iteratively. Because it
implements `Drop`, moving fields directly out of an owned closure no longer
compiles; use `core::mem::take(&mut owner.field)` when transferring an owned
field. `BodyFrame` keeps no `Drop`, so its public fields move out as before; the
machine releases its frames' values and witnesses iteratively. Native frames
also drop their private result witness iteratively.

`value::Record` and `value::Packed` let go of the values they hold iteratively
too. A script can build a value with a million layers in three lines. A host
that drops such a result needs no deep stack for the layers that are records,
packed values or functions, as in `type L { Nil, Cons(h: Integer, t: L) }`.
A type can also be a list or a tuple of itself, such as
`type Nest: Vec<Nest> where (len self) < 5`. Its values are lists directly in
lists, and a plain drop uses stack for each of them. `Value::release` lets a
value of any shape go without a deep stack, and `embed::Request::release` does
so with the `arguments` and the `environment` of a call, `vm::Stop::release`
with whatever a stop holds. A host that runs scripts it does not trust calls
them for all it was given and drops: a result, a request, a stop, the result
and the trace of an `Observation`, the reply of a `Dispatched` that it does not
pass on, and the values in the reports of a work scope:

```rust
use fipe::{
    check, decl::Declarations, embed::Outcome, lex::lex, parse::parse, vm::Machine,
};

let script = "type Nest: Vec<Nest> where (len self) < 5
build: Integer -> Nest -> Nest = n l =>
    if n == 0 { l } else { build (n - 1) [l] }
build 100000 []";
let module = parse(lex(script)).unwrap();
let unit = check::check(&module, &Declarations::new(), &[], check::Options::default()).unwrap();
let mut machine = Machine::new(None);
let Outcome::Done(Ok(result)) = machine.run(&check::program(&unit)) else {
    panic!("the script ends with a value")
};
drop(machine);
result.release();
```

A machine does this with every value it holds or refuses, and a work scope with
every value it keeps. `Record` implements `Drop`: take its fields with
`core::mem::take(&mut record.fields)`, since moving or destructuring them out
of an owned record no longer compiles (E0509).
`==` and `{:?}` on a `Value` still use stack for each layer;
`value::structural::eq`, `cmp` and `show` do not.

`value::Guard` also implements `Drop` to dispose of its predicate tree iteratively.
Its public fields and value/wire representation are unchanged, but moving its
non-`Copy` fields out of an owned guard, including by destructuring or struct
update (`Guard { spot, ..guard }`), may now fail with Rust E0509. Borrow fields
(for example, `let predicate = &guard.predicate;`), or clone individual fields
when a separate owned value is needed. To change a field, mutate the guard in
place instead of using struct update. The public derived `Guard::clone` still
recursively copies predicate/type trees outside VM budget accounting. It is not
a substitute for runtime metered copying; iterative destruction does not promise
stack safety for arbitrary deep cloning or predicate execution.

The hidden `Value::Meaning` payload is now `Rc<value::Meaning>`: wrap an existing
`hir::Type` with `value::Meaning::new(ty)` and borrow it with `as_type()`. It keeps one
`Rc` ownership layer and drops the type tree iteratively on the last alias. This
hidden witness is not a checked resource identity or Host authorization. Structural
equality and underlying type Debug remain; arbitrary deep Type equality and cloning
are not made iterative by this destructor change.
`Tables` also has a private runtime identity cache: external struct literals are
no longer source-compatible. Read checked tables through `Unit::tables` instead
of constructing a checked resource witness from a hand-built table.

### New resources inside composite replies

`Machine::pending_resource_type_at(&mut self, path: &[ResourceStep])` selects
from the **same immutable pending expectation** used to validate the reply.
`ResourceStep` is in `value::resource`:

~~~text
Tuple(index)
Field { constructor, field }
Element
Packed(index)
~~~

Ordinals are local to the checked result schema, not global Meaning indices or
portable handles. Records use their sole constructor ordinal 0; variants choose
one explicitly. `Element` selects a homogeneous Vec/Deque/Array type element,
not a value index. `Packed` selects one explicit alternative. These operations
never execute a getter, constructor, default, handler or written member.
Resource arguments form identity; they are not payload children. Function captures,
opaque payloads and wildcard data have no constructive child path. Repeated nominal
steps are allowed and may change generic arguments through frozen field templates.

For example, a trusted `make: () -> Envelope<Rd<a>>` called under an
`Envelope<Rd<Integer>>` annotation has no direct root witness and its generic `Rd`
cannot use `registered`. After receiving that real Call, select its field:

```rust,no_run
use fipe::value::resource::{ResourceError, ResourceStep, ResourceType};
use fipe::vm::Machine;
fn pending_leaf(machine: &mut Machine) -> Result<ResourceType, ResourceError> {
    machine.pending_resource_type_at(&[
        ResourceStep::Field { constructor: 0, field: 0 },
    ])
}
```

Only after this succeeds may the Host acquire/register a NEW private entry and
call `domain.issue(&witness, key)`. Put that reference in the ordinary checked
Envelope shape and reply normally. The full concrete argument structure and nominal
stamps come from the snapshot, not current declarations or a late registration.
A witness is neither an ownership transfer nor a fresh grant. Same-typed occurrences
can reuse a still-valid alias under Host policy.

A fresh resource-bearing Packed needs a checked association, not descriptive Types.
`Packed::from_data` still refuses resource payloads. A Host can precompile a lawful
same-context converter, for example `Rd<Integer> -> (Rd<Integer> | String)`, **before**
the pending factory Call. Obtain the resource witness by a `Packed` path, acquire
and issue the NEW entry, then use another Machine's `run_with_input` on that
prechecked converter. Return its exact checked Packed to the original pending
Machine. All Programs must share the same checked Tables/context and the result
must pass the original frozen reply admission. This is not an arbitrary builder
for unseen types; a generic composite factory never falls back to an auxiliary
direct-resource call to obtain its witness.

The empty path reuses the cached direct accessor without work. `NoPendingCall`
also costs nothing. A whole frozen expectation proven unable to expose resources
returns `NotResourceResult` before validating any nonempty path. This includes
ordinary/data-only results, a whole zero-length resource array, and Function-only
or opaque-only roots, independently of unrelated registered resources. In a
resource-bearing tuple/record, however, selecting a zero array and then asking for
its `Element` is `InvalidPath` at that step. Other wrong kinds or ordinals report
`InvalidPath { step }` at the first zero-based bad step. An ordinary/data-only
exhausted leaf is `NotResourceResult`; missing required concrete resource identity
is `NonConcrete`, never a guessed witness. Such required unresolved identities
normally refuse the Host request during capture already.

A nonempty resource-relevant path pays 1 before each step inspection, then the
existing charged materialization of the selected subtree (including field formal
substitution). It pays 1 before inspecting the final leaf, followed by the existing
concrete-type and frozen-descriptor work. It does not copy unselected siblings or
expand recursive layouts eagerly. Successful and invalid lookups retain all spent
charges and leave the Call pending, so a corrected path can be retried.

On exhaustion the getter returns `ResourceError::Budget`, consumes the remaining
allowance, and latches that refusal on the pending Call. **Stop backend/effect work.**
Every subsequent root/path getter returns Budget without new work, even after
changing the configured budget. Supply the ordinary `Reply::Value(Ok(..))` or
`Reply::Value(Err(..))` (or stepped `answer`) to observe the captured original-site
Budget terminal; the supplied result cannot replace it or resume later effects.
The getter itself does not end the Call. Wrong-kind File replies remain driver
errors. Abandoning instead drops the pending refusal; a new run starts clean.

This prerelease adds `ResourceStep`, the method and exhaustive `ResourceError`
variants `InvalidPath` and `Budget`; Rust matches must account for them. No new
native/FFI wire representation, live schema API or backend cleanup hook follows.

## Stepping

~~~text
vm::Stop = Before(node) | After(node, Value) | Request(Request)
         | Done(Result<Value, Fault>)
Machine::begin(&mut self, program: &mir::Program)
Machine::next_stop(&mut self) -> Stop
Machine::answer(&mut self, reply: Reply)
Machine::globals(&self) -> impl Iterator<Item = (usize, &Value)>
~~~

A stepped run is `run` handed out stop by stop: `begin` starts it,
`next_stop` advances it to `Before` the next statement or terminator of the top
body frame (a block's charge is not one), `After` a write into a frame (an
assignment, or a call's result reaching its destination; a marked pipe's,
`||`'s and `&&`'s result whichever side ran), a host request, which `answer`
replies to, or `Done`. Between stops a driver reads `frames()` (each body
frame's locals and captures by slot), `globals()` (each stored value
definition's value), `lines()`, `charged()` and `budget()`; the trace so far is
the requests it answered. Stops are not observations: a stepped run makes the
same requests and charges as `run`, and an unstepped run pays nothing for the
boundary. `next_stop` without a stepped run, or with a reply owed, panics.

A compiled `mir::Program` also retains receiver-first adapter locators and
body-indexed invocation contexts. These are trusted compiler output, like its
bodies; hosts constructing Program literals must supply both collections.
Partial methods keep the original receiver in the ordinary prefix-filled
closure. On full application the captured receiver expectation is checked
before guards or body effects. Operation witnesses retain their original order
following the adapter's additional receiver witness. This does not transfer
ownership or replace Host access and liveness checks.

Programs sharing the same `Tables` `Rc` share one Machine runtime context:
globals, captured function bodies and initialized modules persist across those
session lines. Opening a program with a different `Tables` `Rc` starts a fresh
runtime context, clearing old indexed globals, initialization flags and caches;
returning to an earlier independent program is fresh again. Runtime closures are
not migrated between contexts. This does not change canonical file-module nominal
identity, undo effects or close Host resources. The driver still handles an active
or undelivered terminal run before switching programs.

## Abandon unfinished execution

A direct driver establishes its own fresh run identity before `Machine::run` or
`Machine::begin`. `Outcome::Done` and `Stop::Done` are execution terminals;
`Session` returning `Done(Report)` only completes checking. A successful VM result
includes a language `Err` value; it is distinct from a VM Fault.

`Machine::abandon() -> bool` stops an unfinished run, clearing transient frames,
environment, pending reply and stepping stops without calling the Host. First
invalidate the driver's pending-call association. On `true`, the driver can revoke
that run's newly created resources, then pair `Session::withdraw(accepted)` with
`Machine::withdraw(&withdrawn)` before accepting a replacement line. Earlier
committed globals and module initialization remain. The init of a module that
did not end runs again with the next run, which first forgets the values it
stored. Abandonment alone does not roll back partial bindings, output, writes,
explicit closes or any other effect; line values and charges remain available
for inspection, not as a resource ledger.

`false` changes nothing. If a stepped terminal is still pending, drain its
remaining stops to `Stop::Done` and handle the actual success/Fault;
a completed run must not be mislabeled abandoned. Calling `next_stop` again after
its terminal violates the stepping precondition. Repeated abandonment and an idle
machine also return false.

Reply matching remains the direct driver's responsibility. A reply with no owed
call panics; after a replacement run suspends, the VM cannot distinguish old reply
data from a current answer. Reject old-generation answers before `reply`/`answer`.
`Accepted` serials and cloning a Session do not supply run or authority identities.
Use explicit abandonment/withdrawal rather than treating `run`, `begin` or
`withdraw` as a cancellation protocol. No automatic Host cleanup or async token
API is implied; REPL lifecycle delivery is a separate contract.

## Going back

~~~text
CheckedMachine::checkpoint(&self) -> Result<Checkpoint, RunError>
Checkpoint::start(&self, fuel: Option<u64>) -> CheckedMachine
CheckedSession::checkpoint(&self) -> SessionCheckpoint
CheckedSession::go_back(&mut self, &SessionCheckpoint) -> Result<(), PrepareError>
CheckedMachine::take_call(&mut self, RunLimits) -> Result<CallId, RunError>
~~~

- A machine checkpoint can be taken whenever the host has control. A machine
  with a program of `begin_external` installed refuses with `InvalidCall`.
- It holds the machine's state and nothing of the host. No effect is undone.
- Each start gives a new machine. It refuses the call ids and transfer roots of
  every other machine. A waiting call is reported again, not dispatched.
- A session goes back to its own checkpoints only, and gives
  `InvalidTicket` for another's. A session and its machine go back together.
- After `go_back`, a resource made before it is refused as a reply
  (`InvalidReply`) and in the value of a line (`ValueProof`; a machine with
  `at_call` takes it there). A script can still pass it to a host call.
- `take_call` marks the waiting call dispatched and runs no handler. The reply
  is checked as one of a handler.

The items document the details; [Going back](../embedding.md#going-back) is the
guide.

## Offer a Rust function

Offer a member as a Rust function when its types are plain. The function takes
the host state and one argument for each parameter, and returns the result or
the text of a fault. This is the offer of
[`examples/custom_host_checked.rs`](../../examples/custom_host_checked.rs) for
`greet: String -> String`:

```rust
let offer = Offer::function(greet, |calls: &mut usize, name: String| {
    *calls += 1;
    Ok(format!("Hello, {name}!"))
});
let offer_rows = vec![offer.expect("the declared types")];
```

| Declared | Rust |
| --- | --- |
| `()` | `()` |
| `Bool` | `bool` |
| `Integer` | `i64` |
| `F64` | `f64` |
| `String` | `String` |

A type with a limit counts as the type below it, so `U8` is `i64` too. A host
can implement `HostValue` for a type of its own, such as one of its records.
A function takes at most four arguments after the host. A closure writes the
type of each, `&mut H` included.

A declaration `A -> B -> T` takes the arguments `A` and `B`. `() -> T` takes
one `()` argument, and a member that is no function takes none. The types are
compared when the offer is built: a difference is a `HandlerMismatch`
(`ADM037`), which names the member and both types. The transport is `Scalar`
when every type, a host's `declared()` too, is a plain one, else `Value`.

Two things are found only at the call, each a fault of the run: an `Integer`
argument that does not fit 64 bits, and a NaN or an infinity returned as
`F64`. A reply outside the limit of its declared type is a fault of the
program, as from any handler.

Use `Offer::new` for resources, arguments or results that are functions, type
parameters, one closure for many members, and a reply that the host gives
later. Its handler matches the `Value`s of a `HostCall` and states its
`Transport`.

## Guarded runs

The `Machine` above runs any compiled program. It does not check, before the
first effect, that the Host implements the members the run can reach:

- A missing handler is found only when its request arrives, after earlier
  effects; what happens then is the driver's choice.
- Callbacks a script passes as input, or a Host returns in a reply, are not
  traced before they run.
- A reply of the wrong shape, or with a NaN or an infinity, Faults the run
  (`Host`). Not always compared is what a function holds; never, at an
  opaque type, the content of a packed value with the type it states or the fields
  of a record. So a NaN in a function can be taken, and where a resource type is
  declared, one in a packed value. A reply with none owed or of the wrong kind
  panics; the driver matches replies to calls itself.

The guarded path in `fipe::admit` does those checks first, except for the
content of packed values and the fields of records at an opaque type. Its types
are exported flat from that module; [runtime admission](../runtime-admission.md)
owns its guarantees, lifecycle, limits and errors. Its run entry, with a handler
table built from the Host's own checked header:

~~~text
CheckedDeclarations::declaration(&self, selector: usize) -> Option<CheckedDeclaration>
Offer::function(CheckedDeclaration, Fn(&mut H, A, ..) -> Result<T, String>)
    -> Result<Offer<'p, H, R>, HandlerMismatch>
Offer::new(CheckedDeclaration, Transport, handler: Fn(&mut H, HostCall) -> R) -> Offer<'p, H, R>
Offers::new(CheckedDeclarations, Vec<Offer<'p, H, R>>, OfferLimits) -> Result<Offers<'p, H, R>, RunError>
CheckedSession::new(Declarations, check::Options, Limits, ProducerLimits)
    -> Result<CheckedSession, PrepareError>
CheckedSession::line(&mut self, &str) -> Outcome<Result<CheckedReport, PrepareError>>
CheckedMachine::new(Rc<Offers<'p, H, R>>, fuel: Option<u64>) -> CheckedMachine<'p, H, R>
CheckedMachine::at_call(self) -> CheckedMachine<'p, H, R>
CheckedMachine::run(&mut self, &Executable, RunLimits)
    -> Result<Outcome<Result<Value, Fault>>, RunError>
CheckedMachine::dispatch(&mut self, &mut H, RunLimits) -> Result<Dispatched<R>, RunError>
CheckedMachine::reply(&mut self, &CallId, Reply, RunLimits)
    -> Result<Outcome<Result<Value, Fault>>, RunError>
~~~

Build each `Offer` from a `CheckedDeclaration` selected from
`CheckedDeclarations`. It records the full declared contract, including
refinements. `Offers::new` returns `InvalidOffer` if the offer's selector
does not identify the same member with the same contract in those checked
declarations. This keeps each handler tied to its declaration.

```rust
use std::rc::Rc;
use fipe::admit::{
    CheckedMachine, CheckedSession, Offer, CheckedDeclarations, Limits, ProducerLimits,
    Offers, OfferLimits, RunLimits, Transport,
};
use fipe::{check, decl::Declarations, embed::{Outcome, Reply}, value::Value};

struct Counter { reads: i64 }

let header = || {
    let mut declarations = Declarations::new();
    declarations.module("io", "pub read: () -> Integer").unwrap();
    declarations
};

// The handler table: `read` is implemented by a closure over the Host.
let checked_declarations = CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
let read = checked_declarations.members().iter()
    .position(|source| source.member.name == "read")
    .and_then(|selector| checked_declarations.declaration(selector)).unwrap();
let offer_rows = vec![Offer::new(read, Transport::Scalar, |host: &mut Counter, _call| {
    host.reads += 1;
    Reply::Value(Ok(Value::Int(host.reads)))
})];
let offers = Rc::new(Offers::new(checked_declarations, offer_rows, OfferLimits::default()).unwrap());

// The script is checked by its own session.
let mut session = CheckedSession::new(
    header(), check::Options::default(), Limits::default(), ProducerLimits::default(),
).unwrap();
let Outcome::Done(report) = session.line("use io\n(io.read ()) + (io.read ())") else {
    unreachable!("no file modules are used")
};
let code = report.unwrap().into_executable().expect("the line checks");

// `run` refuses before any effect unless every reachable call is traced
// and served.
let mut machine = CheckedMachine::new(offers, None);
let mut host = Counter { reads: 0 };
let limits = RunLimits::default();
let mut outcome = machine.run(&code, limits).unwrap();
while let Outcome::Request(_) = outcome {
    // The handler runs once; its reply is checked before it is delivered.
    let (call, reply) = machine.dispatch(&mut host, limits).unwrap().into_parts();
    outcome = machine.reply(&call, reply, limits).unwrap();
}
assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(3)))));
```

A program that starts many times proves its run once: `Executable::admit`
returns an `Admitted` value, and each `Admitted::start` makes a new machine
with the run begun and no proof ([runtime admission](../runtime-admission.md#admitted)).

A program with a new source each time, such as a line of a session, has no proof
to keep. `CheckedMachine::new(offers, fuel).at_call()` makes a machine that
starts a run without following its calls and looks up the offer of each Host
call when `dispatch` gets it. A Host call with no offer is then refused by
`dispatch`, maybe after others were served.
[Runtime admission](../runtime-admission.md#when-host-calls-are-checked) compares
the three settings, and
[`examples/custom_host_at_call.rs`](../../examples/custom_host_at_call.rs) shows
them on one script.

A script read from files is checked with `Executable::check_script` (the
semantics of `check::check_at`), and stream input is read only after the gate
with `run_with_input_from`. Each handler receives a `HostCall` with the
call-site namespace and the run's tables. `abandon` cancels a paused run.
Runtime admission documents each operation.

A host that checks many scripts makes one `Scripts` from its declarations
(`Scripts::new`, or `Scripts::with_prepared` for a prepared library) and calls
`check(source, home, files, options)` for each script. A report equals what
`check_script` gives for the same inputs, with the same charges, in any order
of checking. `Scripts::new` checks the limits of the host declarations and the
Prelude on its own, once. The host declarations are then checked by the first
script with no files of its own and no syntax, name or type error; that check
covers the Prelude module again beside the host's modules, and later scripts
with no files reuse it. They also reuse each comparison of a Prelude type, as
checked with the host declarations, with the Prelude checked on its own, made
by the first of them that reaches it; types a script declares are not compared.
A script whose limits do not hold the charge of a kept check or comparison
makes it again and names the bound it would name alone. A check that is refused
is not kept, so the next such script checks again. A script that brings files
has its declarations checked with them, the Prelude module included, and
compares the Prelude types again, as `check_script` does. Every script still
pays for its own check, compile and publication, and for the comparisons of
Prelude members it needs. Each script has its own producer, so checking one
never leaves the executable of another out of date, and an executable admitted
after others were checked is not compiled again.

With a store a host keeps those checks from one start to the next:

~~~rust
let cache = Rc::new(Cache::at(directory)?); // fipe_host_runner::cache
let scripts = Scripts::with_store(declarations, limits, producer_limits, cache)?;
for plugin in plugins {
    let report = scripts.check(plugin.text, "main", plugin.files, options)?;
    // Admit and run the report's executable as before.
}
~~~

`Scripts::with_prepared_store` takes a prepared library. Whether a value reads
from the store is settled when it is made. Over a store without the Prelude, as
at a first start, it reads nothing: it checks every script given to it, the
same one a second time too, and puts them there for the next start. When the
store has the Prelude, `check` reads a script that an earlier check put there
with the same script, files, library, host declarations, options, limits and
build of fipe; the report is that of a new check, with its charges. In every
other case, and for an entry that is missing or damaged, it checks the script
and puts it there if it has no diagnostic. The Prelude and the host declarations
are read once for all scripts with no files; a script with files reads its own.
If one script is not in the store, the Prelude is checked for it, once for the
value.

- A script must not be able to write into the store: an entry has a checksum
  against damage, and no proof of who wrote it. `HostRun::with_cache` refuses
  script writes there. A host with its own handlers refuses them itself, and
  gives no other user of the machine the right to write there.
- `Cache` works on Unix. Elsewhere `Cache::at` refuses every directory, since
  the owner cannot be checked there; use `Scripts::new`, or a `Store` of your own.
- The store grows: each script puts entries of its own there, also one that
  `fipe_host_runner::load_checked_cached` loads with a library profile, where
  0.2.6 kept only the checked declarations. Neither an entry nor the whole has a
  limit on its size; `Cache::at` removes entries older than 30 days, once a day.
- The build in an entry is that of fipe as released. It does not see a change
  made by replacing single fipe crates with `[patch.crates-io]`; such a host
  uses another directory for each of its builds.
- Checked declarations for the offers come from the same store with
  `fipe::admit::check_cached`.

A handler may return any `R`; the driver turns it into a `Reply`. An admission
refusal of a run, a dispatch or a reply returns a `RunError` before any effect
of its own and leaves the machine, including any owed call, unchanged. A run
that reaches a walk the admission graph does not model yet, such as a free
`read` into a type with a written `read` row, is refused as `Incomplete`;
runtime admission lists those walks. A refinement's `where` test that runs at an argument, a gate
pattern or a `read` is traced like any other code.

### A minimal application Host

[`examples/minimal_host`](../../examples/minimal_host/main.rs) is a standalone
application Host on this path, with no Standard adapter. Its shared core,
[`host.rs`](../../examples/minimal_host/host.rs), needs only `core` and `alloc`.
It registers its declarations and portable sources from memory, grants one
read-only document store, takes the input and output streams from the
application, and leaves scheduling to the application. A run that can reach
the declared but ungranted `write` is refused before module initialization or
any handler. [`tests/embedding_fixture.rs`](../../tests/embedding_fixture.rs)
compares it with the trusted `Machine` driver: the same transform gives the
same result, Host steps and cleanup, and each operation rechecks the grant
and the handle's lifetime. Run it with `cargo run --example minimal_host`.
It has no debug controller and needs no `std.debug` module. It is a fixture,
not a real application consumer.

## Session

~~~text
session::Session::new(declarations: decl::Declarations) -> Session
line(&mut self, text: &str) -> Outcome<Report>
query(&mut self, text: &str) -> Outcome<Report>
reply(&mut self, reply: Reply) -> Outcome<Report>
withdraw(&mut self, line: Accepted) -> Option<Withdrawn>
withdrawn(&self, name: &str) -> bool
strict(&mut self, enabled: bool)
compile_budget(&mut self, units: u64)
checks(&self, name: Option<&str>) -> Vec<typed::Check>
settled(&self, name: Option<&str>) -> Vec<check::Settled>
source(&self) -> &str
lines(&self) -> impl Iterator<Item = &str>
~~~

A session holds the prelude and the host's declaration files, given at
construction, the accepted lines and the file modules loaded so far. A session
is a sequence of lines, each checked against the definitions accepted before it,
so a later definition of a name shadows for the lines after it and never changes
an accepted line's lexical identity. Claim uses select the current member,
including in earlier closure bodies, generated field expressions and written
member bodies reached through stored callables. Script and session checking
use the same derivation rule on both execution paths. With the same ready
claims and visible implementations, they select the same members. A pending
generic claim can acquire its written member on a later line.
The checked session can still
refuse some retained collection, repeated-call and generic written-member
shapes as `Incomplete`.

Run every accepted line in order on the same machine: later lines rely on
values and member bodies delivered by earlier ones. A `CheckedSession` may
check lines ahead of their runs: a run gets nothing of a line that has not
run. The code of a line that the session took back is refused. With a
plain `Session`, run the lines before checking one that writes an `impl`:
they would use its members, or panic. Within one line the rules are a
file's; an accepted line's declarations are the session's own, so a later
line may write an impl of its type or read its private fields. `line`
accepts a line when it has no diagnostic of its own; `query` checks
without accepting, and generalizes an expression line
where `line` defaults it, so its scheme is the line's `typed.binding`. A host
that edits an accepted line starts a new session over the lines before it, from
`lines`. The one line taken back is one whose run Faults
([host](../spec/09-host.md) §Compilation units): the host passes its
`Report::accepted` to `withdraw`, which leaves the session as if the line had
not been given, files it loaded and absent answers included, and gives the
`Withdrawn` that `vm::Machine::withdraw` takes. `withdraw` returns `None`,
changing nothing, unless the line is the last accepted one and not already
withdrawn; a refused line or a query in between leaves it the last. `withdrawn`
says whether a withdrawn line bound a name, so a host can word a later "unknown
name" for it; nothing else of the session remembers the line. A line awaiting a
reply is abandoned. `strict(true)` makes each open implicit entry a check error
in the line and its file modules; explicit gates remain allowed. It defaults to
false. `compile_budget(units)` sets the checker's steps each compile-time
evaluation of later lines may spend ([checking](07-check.md) §The compile
phase); it defaults to `check::COMPILE_BUDGET`. A line the compile phase refutes
is refused like any line with a diagnostic: the session is as before it.
`settled` lists the entries the phase proved, as `checks` lists the open ones.
The source is the accepted lines, each followed by a blank line; spans are in
the source followed by the line being checked. `lines` yields the accepted units
in order, keeping embedded blank lines.

A `use` of a module that is neither a host module nor loaded, in the line or a
loaded file, yields `Request::File`. A replied text is parsed and kept for the
session, and its resolve and type errors are reported once, with the line that
loaded it; `None` or text that does not parse leaves the `use` as
`UnknownModule` for that line. An absent or unparsable reply is remembered for
the session. A later line retries that stem only when it writes a `use` of it or
of a module whose imports reach it; other lines reuse the remembered answer and
report nothing new. `line` or `query` while a reply is owed abandons the owed
line; `reply` with none owed panics. Each file module is resolved and typed once
per checked unit; every use in that unit shares the result.

## Report

~~~text
Report { module: Option<ast::Module>, offset: usize,
         diagnostics: Vec<Diagnostic>, resolved: Option<resolve::Resolved>,
         typed: Option<typed::Typed>, checks: Vec<typed::Check>,
         settled: Vec<check::Settled>, warnings: Vec<typed::Warning>,
         unit: Option<hir::Unit>, accepted: Option<Accepted> }
Diagnostic = Syntax(parse::Error) | Resolve(resolve::Error)
           | Type(infer::Error) | File { stem: String, error: parse::Error }
           | FileResolve { stem: String, error: resolve::Error }
           | FileType { stem: String, error: infer::Error }
           | Compile { span: Span, what: check::Evaluated,
                       reason: value::Reason }
~~~

`module` is the line, parsed, with spans in the session's source followed
by the line; the line starts at `offset`, and `entries()` returns its
entries. `resolved` and `typed` index `module` once it resolves and types.
`diagnostics` are those of the files the line loaded, then the line's own,
which are empty exactly when it checks, spanned in the line's text, one
before the line clamped to its start. The three `File` forms carry a span
of the replied file; a reason's span stays in the text it was found in.
Resolve and type diagnostics within a file follow source order.

`unit` is present only when all checking stages succeed without any diagnostic
and the code it depends on has an emitted definition or checked source. Recovery
typing may accept a line without a unit; acceptance alone does not make that
binding executable. Later lines that depend on its unavailable code also have no
unit, without repeating the file's diagnostics.
`accepted` is present when `line` accepted the line, its token for `withdraw`.
It holds this line and indexes the tables retained by the session; values belong
to evaluation. [Checking](07-check.md) defines the intermediate form.

`warnings` never reject a line. `Warning { span, style: ast::CallStyle }`
marks a call whose argument-list and tuple readings both bind its spots;
double parentheses around a tuple suppress this warning. `Typed::warnings`
uses module spans; `Report::warnings` uses line spans. A failed written
reading whose alternative binds adds `Reason::CallReading { style }`.

`Type::Tuple` keeps its parts, including nested tuples. Array lengths are
boxed number types: `Number`, variables and canonical `Sum` nodes.
`Subst::settle_lengths` retries delayed sums; an unresolved equation is an
ambiguous length at generalization. A tuple part is `Place::Part(index)`.

`Session::documentation(&Report, ExprId)` returns the doc of a binding or
resolved declaration from the report, accepted lines, prelude, host or
loaded module. It reads syntax only and returns `None` without an owner.

## Open checks and known facts

`Typed::checks` and `Report::checks` list the open entries described by
[checks](../spec/07-checks.md), in entry order:

~~~text
typed::Check { place: Span, place_kind: typed::Place, limit: Span,
               phase, reason, frequency, test_count,
               place_origin, limit_origin, name, known, gate, when_integer, owner }
typed::Place = Binding(String) | Parameter(Option<String>) | Result
             | Field { owner: String, name: String } | Part(usize) | Element | Payload
~~~

The phase is compile, init or eval. `test_count` counts the owning type's
written tests, excluding its bases; when it exceeds one, `:checks` appends the
written test from `limit` to the type name. Reasons distinguish an unknown
input, no rule, compile-time evaluation and the budget. Frequency is once, per
call or per element. The place kind names a binding, parameter, result, field,
element or payload. Spans identify the place itself where written and belong to
the source containing the place or limit; imported declarations retain their
source identity. An entry refuted by the known facts is an error in every
session. `when_integer` marks a generic divisor check that runs only when its
instance meaning is `Integer`; it is listed once in the function, per call.
`owner` names the binding containing an entry, when one exists.

A binding also retains its earliest phase and holding across session
lines and file modules. `:t` prints `known at compile` or `known at init`
and a holding such as `held Size<3>` or `held Size<1>, 3 of 8 bits`.
Timings and holdings are checked and add no plan entry of their own.

Known facts are separate from the inferred type: exact values, Integer
ranges, names of limits passed, and construction parts. The REPL's `:t x`
prints only the facts held, one per line (`exact 300`, `range 200..300`,
`names Quad, U16`, `parts lo: 2, hi: ..`). `:checks [name]` prints the
open entries with the place in words, those same facts comma separated, and
the reason each remains open, after the entries the compile phase proved,
each with "proved at compile time on" and its value. Otherwise identical
entries include the place's line and column. Both REPL builds accept
`--strict` beside `--host <dir>` and `--cwd <dir>`; it enables strict
checking before input and survives `:host`. `--compile-budget <n>` sets
the session's compile budget, and survives `:host` too.

## Call binding

`Typed::bound` maps a call or stage's `(span.start, span.end)` to `Bound`.
`Bound::supplies` lists `(spot_index, Supply)` in source order; indices are
zero-based declaration positions. `Expression(ExprId)` is a written argument,
`Flag(Span)` a bare Bool flag, `Pipe(Span)` the input and `Head(Span)` the dot
receiver. Each `Element(ExprId)` appends one collected operand; interleaved
named arguments retain their source order. `Bound::defaults` lists `(spot_index,
DefaultValue)` in declaration order: `Declared { origin, value }` identifies the
expression in its declaring module, and `Type(Type)` selects the table default.
`Bound::open` lists unfilled positions in declaration order. A function value
keeps its types but no declaration's spot names or defaults. Evaluation consumes
this record; it does not bind again.

`decl::SpotProblem` distinguishes duplicate names, ambiguous Bool initials
and a supplied member's non-final `self`; declaration and inference reasons
carry it as `Spots { problem }`. `infer::Reason::NonBoolChaining` rejects
a valued chain or a chain naming a non-Bool spot. `Default { name }` reports
an invalid host default when a stage needs it. Program defaults are checked
at their declarations, with earlier spots in scope.

Written host values are typed in their home module and cached once per
checked unit alongside file modules. A failed value produces
`DeclarationValue { name, origin, declaration }` at its first use; the
origin and declaration span identify its binding. A default that needs the
failed value reports `Default { name }` for its own spot.

`Typed.casts` indexes expressions with optional `Cast { row, from, to }`.
`CastRow` is `Number`, `Read`, `Show`, `Codec`, `Bytes` or `Pack`; `can_fail()`
identifies number, read and codec casts for evaluation. Expression types retain
the source meaning; the cast gives the receiving place's type, whose limits are
checked after conversion. A fallible cast is not an open limit entry and does
not itself fail strict mode. `NothingPayload` and `OutcomeText { family }`
distinguish the outcome errors; the latter recommends `||` or `|:`.

## REPL driver

`fipe-repl-core::Repl::host_directory(&str) -> Result<Vec<Out>, DriveError>`
starts loading host files directly from a directory, without interpreting the
path as source or commands. Drivers call it before feeding session input and
service each `Out::File { id, path }` with `Repl::file(&id, &path, text)`.
Answer `Out::Call { id }` with `Repl::answer(&id)`. The REPL passes the
host and call to the handler supplied through `Repl::with_host(host, offers)`.
These methods return a `Result`. A stale or wrong-kind identity or an
incorrect file path gives `DriveError::WrongRequest` without changing the
request or invoking the host. Ordinary executable units yield `Out::Start { run, resume }`
before runtime execution and `Out::End { run, result, resume }` before
presentation, failed-line withdrawal or next buffered acceptance. Handle each
boundary and process `Repl::resume(&resume)` outputs in order; stale/foreign
continuations return `WrongContinuation` unchanged. `RunEnd::Success` includes
language `Err` data; Fault carries the actual VM fault; Abandoned reports an
unfinished run stopped by interrupt/close. Interrupt preserves an existing
terminal or Reset. File/Call IDs and boundary continuations are distinct.
Valid host replacement yields `Out::Reset` before old language state is
discarded; acknowledge after owner disposal, then replay proceeds through
Start/End using cached sources and refusing Host calls. Invalid declarations
preserve the old session. `close()` yields Exit Reset, possibly after an
Abandoned End; computed End/Reset returns Busy unchanged. `flush()` only
drains input: at EOF drain it, then close and drain Reset through Out::Exit.
Built-in EOF/error paths perform explicit closing; read errors retain exit2
after terminal restoration. After Exit, Vec APIs are inert, close is
idempotent and host replacement returns Closed. Start excludes bounded pure
checking/compile evaluation. The built-in Host adapter auto-acknowledges and
has no cleanup hook; actual resource owners need a lifecycle-aware repl-core
driver. No GC callback, physical cleanup, native preemption, rollback or owner
authorization is implied. The lifecycle conformance driver demonstrates actual
resource ownership using these boundaries; it does not install a universal
owner in the built-in adapter. Interior NUL in a host-directory path is
rejected.
