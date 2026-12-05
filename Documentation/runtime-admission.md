# Runtime admission

The guarded runtime proves a whole run before any Host handler runs. A run is
admitted only when every Host member it can reach, through its code, its input
and every callback a reply hands back, is implemented by the Host's handler
table with a compatible contract and a supported transport. Otherwise it is
refused with a typed error and the machine is left exactly as it was.

The legacy `vm::Machine` path in the [embedding API](api/09-embed.md) runs any
compiled program and discovers a missing handler only when its request arrives,
after earlier effects. The guarded path moves that discovery before the first
effect.

**Availability.** Every type on this page is exported flat from
`fipe::admit`, for example `fipe::admit::CheckedMachine`. The legacy
`Machine` path stays available beside it.

## Pieces

| Type | Role |
| --- | --- |
| `CheckedSession` | Checks source lines like `Session` and publishes each accepted line as an `Executable`. |
| `Executable` | Checked compiler output. One published by a `CheckedSession` is bound to that session. `Executable::check_script` produces one from a whole script, as `check::check_at` checks it; it belongs to no session. There is no conversion from a public `Unit` or `Program`. |
| `Interface` | The Host header, checked independently of the script's session. |
| `Entry`, `Profile` | The handler table: one entry per implemented member, with its transport and handler closure. |
| `CheckedMachine` | Owns a VM `Machine` and runs `Executable`s against one `Profile`. |
| `RunView` | A read-only view of a `CheckedMachine`'s installed tables and bodies. |

### Scripts

`CheckedSession` checks each source as one session line: its namespace is
`line N`, it has no owning file, so `self.child` does not resolve, and
documentation follows line rules. A script that `check::check_at` would check
uses the one-shot producer instead:

~~~text
Executable::check_script(source: &str, home: &str, files_text: Vec<(String, String)>,
                         Declarations, check::Options, Limits, ProducerLimits)
    -> Result<CheckedReport, PrepareError>
~~~

It parses `source` and every supplied file (stem, text) as files and checks
them with `check_at` semantics inside the producer's private boundary: the
entry is the `main` namespace, `home` is its stem, so `self.child` selects the
file `home.child`, and every diagnostic is returned, as `check_at` returns
them. The report's executable is present exactly when there are none; it has no
accepted line. The caller supplies every file the script uses; the producer
reads nothing. `Executable::check_source` keeps session-line semantics.

A `Profile` is immutable. The same entry table is used to prove membership at
admission and to dispatch the call later, so a run cannot be admitted against one
handler and served by another. An entry's handler may be a capturing closure; it
can borrow a specific provider for the profile's lifetime `'p`.

~~~text
Interface::provider(&self, selector: usize) -> Option<ProviderMember>
Entry::new(member: ProviderMember, transport: Transport,
           handler: impl for<'c> Fn(&mut H, Invocation<'c>) -> R + 'p) -> Entry<'p, H, R>
Profile::new(interface: Interface, entries: Vec<Entry<'p, H, R>>, limits: ProfileLimits)
    -> Result<Profile<'p, H, R>, RunError>
CheckedMachine::new(profile: Rc<Profile<'p, H, R>>, fuel: Option<u64>) -> CheckedMachine<'p, H, R>
Transport = Value | Scalar
~~~

`selector` is an index into `interface.members()`. `Interface::provider`
returns `None` for a selector that is out of range, names written Fipe code
rather than a provider, or does not come from a Host or `commands` module.
A `ProviderMember` records the member's selector and its full declared
contract, parameter and result types with their ranges and `where`
refinements, so an entry knows exactly which member it was built for.
`Profile::new` refuses, before any run, an entry whose member is not the
member at its selector in the profile's own interface with the same contract
(`InvalidProfile`), and a selector listed twice (`DuplicateEntry`). It
compares with the checker's own source comparison, the one dispatch uses to
map a call to its profile selector. So an entry built for one interface and
placed in a profile over another (members reordered, another module, arity
or scalar type, or only a refinement such as `U8` instead of `Integer`) is
refused, and an entry is only ever dispatched calls for its own member. Build
entries from the profile's interface, or from an equal one. `fuel` is the ordinary VM fuel budget;
admission work is metered separately (see [Limits](#limits)).

`Transport::Value` carries any checked value, including resources and
callbacks. `Transport::Scalar` carries only `()`, `Bool`, `Integer`, `F32`,
`F64` and `String` in every parameter and the result. A generic parameter or
result of a Scalar entry is checked at dispatch against the actual call.

Sources: [`Entry::new`](../driver/host-contract/src/profile.rs),
[`Profile::new`](../driver/host-contract/src/profile.rs),
[`CheckedMachine::new`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::prove_calls`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::dispatch`](../driver/admit/src/admit/runtime.rs).

## What admission guarantees

Every run entry, `begin`, `begin_with_input`, `run` and `run_with_input`, goes
through one gate. There is no shortcut entry and no placeholder that admits a
run while part of its graph is unchecked. The gate checks, in this order:

1. **Code.** The `Executable` comes from a live `CheckedSession`, and its indexes
   agree with the code this machine already joined. A new run selects the newest
   compatible published catalog of its session. Otherwise `MissingProducer`,
   `StaleContext` or `InvalidReference`.
2. **Input arity.** For an input entry, the last line must make a function with
   exactly one open spot, before the supplied value is looked at. Otherwise
   `InputArity { spots }`.
3. **Input value.** The value must fit the spot's type and domain. Callbacks
   inside it must have well-formed parts. Otherwise `InputMismatch` or
   `InvalidInputReference`.
4. **Graph.** The complete call graph is traced from the run's entries and the
   callbacks in its input, including dispatch rows and native callbacks. Code
   that runs at a site other than a call is entered as well: the `where` test
   bodies of an argument's entry, of a gate pattern and of a checked
   conversion, and the input guards of an admitted argument. Every Host call in
   the traced code is matched to a profile entry, its source contract is
   compared with the profile's header, and its transport is checked. Every
   intrinsic call in the traced code, and every intrinsic a witness selects, is
   checked against the session's intrinsic catalog.
   Otherwise `MissingMember`, `IncompatibleInterface`, `UnsupportedTransport`,
   `MissingIntrinsic` or `IncompatibleIntrinsic`. Then the trace itself must be
   complete: every call the run can enter has known targets, including, for an
   input entry, main's result applied to the input. A callable that arrives in
   the input or in a Host reply is traced as a root of its own, at entry or at
   the reply, so a call of it needs no target here. Otherwise
   `Incomplete { at }`, located at the first such call the graph does not model.
5. **Commit.** Natives are selected and the plan is installed. Only now does the
   run begin and is the input's VM fuel charged.

Every valid prelude intrinsic is installed, not only the traced ones: one that
corresponds to the session's catalog and names a known native. A walk by tag,
such as `show` or `==` over a packed `Vec<Show>`, picks a primitive row at run
time by whether its native is installed, so the install cannot follow the
trace. Prelude natives are pure, so the extras reach no Host. The install is
charged to the run's `RunLimits`. A prelude declaration that does not
correspond, or names no native, stays uninstalled. A traced use of it refuses
the run (step 4). So does a run with a traced call that walks by tag a member
it is a row of (`eq`, `cmp`, `show`, `default`, `add`, `zero`, `len`, `read`):
a derived walk, a native that walks (`show`, `==`, `sort`, `sum`, ...) or a
dispatch of that member. The walk would route a value's tag to the uninstalled
row, so the run is refused `MissingIntrinsic` or `IncompatibleIntrinsic`,
located at that call, before any effect. The check is per member, not per
walked type: with such a row in the program, every traced walk of its member
is refused. An invalid declaration no traced call can reach stays harmless.
This needs custom `Declarations` whose prelude differs from the bundled one;
with the bundled prelude every declaration is installed.

Known constructor values select only feasible continuations within each trace
context. Unknown replies, unresolved calls and guards retain both branches;
a declared outcome type alone never selects a constructor. Inactive compiler
`Lift` and marked-pipe copies preserve the original selected constructor when
its validated fields are unchanged, even if an unused type argument changes.
Other constructed values, inputs and replies keep their whole-type checks.

An idle main entry may also use generation-checked retained session values,
provided no module initializer is pending. These constructor facts describe
that run's initial state and stay with it through callable-reply and paused
profile re-proofs, which revisit main from its entry. Called contexts do not
inherit them. Completion, a runtime fault, abandon or withdrawal discards the
record; a later run collects fresh facts from its own entry state. A failed
binding ends its submission; a later arithmetic use of its skipped successful
binding remains `Incomplete`.

An input or reply callable at a receiver adapter must carry a resolved receiver
witness and a resolved peeled callable result, the two witnesses the run
projects at each adapter call. Otherwise `InvalidInputReference`, before any
effect.

The graph does not yet model every walk the VM can take. A run that reaches
one of these is refused as `Incomplete`, even when the ordinary `Machine` would
run it:

- a derived or native `==`, `<` or `show` walk (`show`, `==`, `cmp`,
  `count`) that meets a host-declared row, or a written row at a generic
  instance such as `B<Integer>` or at a value that is not data-only, such as
  a record holding a callable or a resource (written rows at data-only
  values are modelled, see below);
- `len` that meets a written or host-declared row, and `sum` whose written
  `add` or `zero` row is generic, guarded or not data-only, or whose zero
  initializer has local checked entries. A `sum` over a host-declared `add`
  or `zero` row, or over a written `Items` collection, also stays refused.
  For a concrete,
  data-only meaning, both the `add` body and the `zero` value's initializer
  are traced, including their nested calls. This covers empty and nonempty
  sums, conservatively tracing both possible routes;
- a `sort` whose keys meet a written row under sequence or array elements, a
  multi-constructor field or a recursive position, or a host-declared row;
- a written or host row selected by its witness alone, such as `Literal`;
- a free `read` whose target, the `T` of its `Result<T, ParseError>`, has a
  host `read` row, a written one that is not a plain function or that admits
  its input by a contract, or is not yet a known meaning. A written `read`
  row of a concrete target is entered (see below); the prelude's own
  readers (`Integer`, `F64`, `String`, ...) are admitted. A refinement such as
  `Natural` or `type Pos: Integer where 0 < self` is read by its base's reader,
  and its test then runs as an entry, traced as above. The prelude `default`
  native builds an empty sequence and enters no row;
- a read through a switch on a native's result that is not data-only (see
  below), and the elements of such a result, such as
  `fs | enumerate | map ((i, f) => f 1)` over callables;
- a read of a global callable after a call the graph cannot prove leaves the
  global unchanged, such as a `map` or a `sort --by` over written-row keys
  initializing another global of the same line. A complete native with no
  callback or member use preserves globals; its argument initializers and
  the selected guards are still traced;
- a read, not data-only, of a global this run's main stores, by code that
  may run before main returns: code main, a module init or a callable root
  can reach, such as a function main itself calls that returns a stored
  closure;
- higher-order use of a parameter inside an input or reply callback, as its
  arguments have no source;
- Host reply data that is not data-only (see below), such as a callable
  inside a vector or record, a resource, an opaque Host type or a packed
  value, when code needs its values.

Host reply data whose declared result type is data-only is modelled from
that type. A type is data-only when every part of it is a primitive scalar,
a number, a tuple, an array, a `Vec` or `Deque`, or a non-resource meaning
with constructors, each part data-only in turn; an open type parameter is
not, a concrete instance of a generic member is judged at its instance.
Such a value holds no code: the reply gate refuses a reply that does not fit
its result type, and data selects no row except by its static type. So a
field read, `first`, a comparison or `show` of reply data needs no value
source, and the same holds for data-only results of natives (`lines`,
`concat`, ...) whose arguments are prelude values at their top (a native
folds a written meaning through its `Items` implementation, which stays
unmodelled), data-only casts and conversions, data-only parameters with no
source, and data-only globals a call may rewrite (the slot must still be
set as the call found it).
A native that walks such data without knowing its elements (`map`,
`filter`, `sort`, `fold`, `then`) still enters its callback once with a
data-only element, so the code it would run on each element is traced. A
`map` or `then` whose callback returns something other than data-only over
such data stays refused, as its returns are not placed.

A written row a native meets is modelled from static types too. A
structural `show`, `==` or `cmp` walk, derived or native (`show`, `==`,
`cmp`, `count`), selects a written row by a value's tag; at a data-only
value of a meaning without type arguments that tag is the static type at
the walk's position. So each such row is selected by that type, as the walk
would select it, and its body is entered with its parameters read as
data-only, once the code holding the walk is entered by an ordinary run; a
walk in code reached only from an ordinary input or reply callable stays
refused. A retained preparation also collects these rows before entering
its root, so export covers their code and import proves their Host calls
against the destination profile. This includes `eq`/`count`, `cmp`, `show`,
written `read`, and the modeled `add`/`zero` paths of `sum`. Unmodeled rows
keep their ordinary invocation refusals. Every
position of the walked types is visited, also below a written row. A free `read` into a concrete meaning with a written `read` row
enters that row the same way, called with the text. The rows' own calls are
traced: a Host call in a row is matched to the profile like any other.

A data-only local checked by an entry that is not a function contract, such
as `n: I64 = round 2.5`, keeps its value: the entry tests it, entering any
`where` test body, and never replaces it, so the local's source is the value
before the entry. Such an entry at any other local stays refused.

A global that this run's main stores on every path to its return, and that
has no initializer body, holds what main stored once main has returned:
nothing else writes it. Code reached only from main's result applied to the
input runs after that, so its reads of such a global take the stored values
as their sources, as in `pat = first cli.args || ""` read inside a
function of the input. A reader that main, a module init or a callable
root can also reach is refused, as it may read the global unset. A
data-only read is not: it holds no code whenever it runs, and a global
without an initializer body runs none when read. So after `k = 6`, a
function main calls may return `k`.

An `Admit`, the step that binds one argument to a callee and runs that
spot's input guards, needs every source of its callee. The callee may be
the result of a call whose own calls are traced later, as in `f = mk 2`
followed by `f 1`, where `mk` returns a closure. The site is therefore
judged once the trace has settled, not when it is first reached.

Each prelude native is classified by the members it can enter: none, mapped
members whose walks are checked as above, or unmodeled. A native that is not
classified is refused.

Each statement, value and terminator form of the lowered code is classified the
same way, by the code it runs: none, a call the trace follows, test bodies or
guards the trace enters, or unmodeled. A reached unmodeled form, such as a
native computed as a value, is refused as `Incomplete` at its site. So every
form of a traced body that runs program code either leads into traced code or
refuses the run. The refusals listed above remain
imprecise: the walks are refused, not modelled.

The work to model those walks rather than refuse them is tracked as the
`core04-walk-precision` gate. It covers: derived and native walks that meet
host rows, or written rows at generic instances or at values that are not
data-only (`==`, `<`, `show`, `count`), written `len`, `sum` and `sort` key
rows, witness-selected rows, a free `read` into a host `read` row or an open
target, `read` used as a value, a native's non-primitive result read through
a switch, global reads after a call that may rewrite the global, reads of a
main-stored global that is not data-only by code that may run before main
returns, and
higher-order parameters of input and reply callbacks.

Earlier steps win: a wrong arity together with a missing member reports
`InputArity`, and a top-level type mismatch reports `InputMismatch` even when the
supplied function would call an absent member.

Every step before the commit reads the machine through shared borrows, and the
commit cannot fail. So a refusal leaves the whole old machine unchanged: its
owed call, queued stops, globals, caches and charged fuel. A refused new run does
not disturb a call the previous run still owes. The gate invokes no handler and
executes no program code; handlers run only from `dispatch`.

Sources: [`CheckedMachine::enter`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::prepare_code`](../driver/admit/src/admit/runtime.rs),
[`validate_join_keys`](../driver/admit/src/admit/runtime.rs),
[`Executable::in_latest`](../driver/admit/src/admit/producer.rs),
[`input_spot`](../driver/admit/src/admit/machine/prepared_programs.rs),
[`CheckedMachine::prove`](../driver/admit/src/admit/runtime.rs),
[`Trace::first_incomplete`](../driver/admit/src/admit/graph.rs),
[`Trace::data_only`](../driver/admit/src/admit/graph.rs),
[`Trace::walk_rows`](../driver/admit/src/admit/graph.rs),
[`walked_row`](../driver/admit/src/admit/machine/walked_rows.rs),
[`Trace::stored_by_main`](../driver/admit/src/admit/graph.rs),
[`Trace::early_stored_read`](../driver/admit/src/admit/graph.rs),
[`Trace::settle_admit`](../driver/admit/src/admit/graph.rs),
[`native_members`](../driver/admit/src/admit/machine/native_members.rs),
[`statement_code`](../driver/admit/src/admit/machine/native_members.rs),
[`Trace::site_code`](../driver/admit/src/admit/graph.rs),
[`begin_installed_with_input`](../driver/admit/src/admit/machine/prepared_programs.rs).

## Lifecycle

A run is either driven to its next Host request with `run`, or stepped stop by
stop with `begin` and `next_stop`. Each owed call is then dispatched once and
replied to once.

~~~text
CheckedMachine::begin(&mut self, &Executable, RunLimits) -> Result<(), RunError>
CheckedMachine::begin_with_input(&mut self, &Executable, Value, RunLimits) -> Result<(), RunError>
CheckedMachine::run(&mut self, &Executable, RunLimits)
    -> Result<Outcome<Result<Value, Fault>>, RunError>
CheckedMachine::run_with_input(&mut self, &Executable, Value, RunLimits)
    -> Result<Outcome<Result<Value, Fault>>, RunError>
CheckedMachine::begin_with_input_from(&mut self, &Executable, RunLimits,
                                      impl FnOnce(InputDescriptor) -> Result<Value, E>)
    -> Result<(), AcquireError<E>>
CheckedMachine::run_with_input_from(&mut self, &Executable, RunLimits,
                                    impl FnOnce(InputDescriptor) -> Result<Value, E>)
    -> Result<Outcome<Result<Value, Fault>>, AcquireError<E>>
CheckedMachine::next_stop(&mut self, RunLimits) -> Result<Stop, RunError>
CheckedMachine::dispatch(&mut self, &mut H, RunLimits) -> Result<Dispatched<R>, RunError>
CheckedMachine::answer(&mut self, &CallId, Reply, RunLimits) -> Result<(), RunError>
CheckedMachine::reply(&mut self, &CallId, Reply, RunLimits)
    -> Result<Outcome<Result<Value, Fault>>, RunError>
CheckedMachine::replace_profile(&mut self, Rc<Profile<'p, H, R>>, RunLimits) -> Result<(), RunError>
CheckedMachine::withdraw(&mut self, &CheckedWithdrawal) -> Result<(), RunError>
CheckedMachine::abandon(&mut self) -> bool
~~~

This stepped run is refused while the profile lacks `read`, then admitted and
served once `read` is registered:

```rust
use std::rc::Rc;
use fipe::admit::{
    CheckedMachine, CheckedSession, Entry, Interface, Limits, ProducerLimits,
    Profile, ProfileLimits, RunError, RunLimits, Transport,
};
use fipe::{check, decl::Declarations, embed::{Outcome, Reply}, value::Value, vm::Stop};

struct Counter { reads: i64 }

let header = || {
    let mut declarations = Declarations::new();
    declarations.module("io", "pub read: () -> Integer\npub write: Integer -> ()").unwrap();
    declarations
};
// A profile over its own checked header, implementing only `names`.
let profile = |names: &[&str]| {
    let interface = Interface::check(&header(), &[], Limits::default()).unwrap();
    let entries = names.iter().map(|name| {
        let selector = interface.members().iter()
            .position(|source| source.member.name == *name).unwrap();
        let member = interface.provider(selector).unwrap();
        Entry::new(member, Transport::Scalar, |host: &mut Counter, _call| {
            host.reads += 1;
            Reply::Value(Ok(Value::Int(host.reads)))
        })
    }).collect();
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
};

let mut session = CheckedSession::new(
    header(), check::Options::default(), Limits::default(), ProducerLimits::default(),
).unwrap();
let Outcome::Done(report) = session.line("use io\n(io.read ()) + 1") else {
    unreachable!("no file modules are used")
};
let code = report.unwrap().into_executable().expect("the line checks");

let limits = RunLimits::default();
let mut host = Counter { reads: 0 };
let mut machine = CheckedMachine::new(profile(&["write"]), None);
// Refused before any effect: nothing implements `read`.
assert!(matches!(machine.begin(&code, limits), Err(RunError::MissingMember { .. })));

machine.replace_profile(profile(&["read"]), limits).unwrap(); // idle: taken as is
machine.begin(&code, limits).unwrap();
let result = loop {
    match machine.next_stop(limits).unwrap() {
        Stop::Request(_) => {
            let (call, reply) = machine.dispatch(&mut host, limits).unwrap().into_parts();
            machine.answer(&call, reply, limits).unwrap(); // stops; next_stop resumes
        }
        Stop::Done(result) => break result,
        Stop::Before(_) | Stop::After(..) => {}
    }
};
assert_eq!(result, Ok(Value::Int(2)));
assert_eq!(host.reads, 1);
```

`run` and `run_with_input` are `begin` or `begin_with_input` followed by stepping
to the first `Request` or `Done`, so they have no admission path of their own.

An admission refusal keeps the line published; see [`withdraw`](#withdraw).

### Delayed input

A caller that reads input from a stream should read only once the run can take
it. `run_with_input_from` and `begin_with_input_from` take a reader instead of a
value and keep this order:

1. The pure gate: the code authenticates, the last line takes exactly one input
   (`InputArity`), and the graph is proved. For a `String` or `Vec<U8>` spot
   the graph includes main's result applied to an empty input of that kind,
   which carries no code. No handler and no reader runs.
2. The reader is called exactly once with the spot's `InputDescriptor`: `Text`,
   `Bytes` or `Other`. Core performs no I/O.
3. The complete gate of `run_with_input` proves the actual value against the
   current source and profile, then commits the run.

A last line that takes no input runs as `run` (or `begin`); the reader is never
called. A source revision published or withdrawn by the reader is seen in step
3. A refusal is `AcquireError::Refused(RunError)` and a reader failure is
`AcquireError::Reader(E)`; either leaves the machine, any owed call, module
inits and the Host untouched. Input the reader consumed is not rolled back.

A caller that holds its input in memory asks `Executable::input_descriptor` for
the same descriptor without a machine, then calls `begin_with_input`. It
describes; it admits nothing.

~~~text
Executable::input_descriptor(&self, RunLimits) -> Result<Option<InputDescriptor>, RunError>
~~~

### next_stop

`next_stop` steps from the current state. On a Host request it binds the call to
the entry admitted for its declaration and keeps the emitted `Request`, that
binding and a fresh `CallId` while the call is owed. Until it is replied to,
`next_stop` reports the same `Request` again without stepping. Without a run
that can stop (none begun, or already ended) it refuses with `InvalidCall`. A request with no admitted binding is
`InvalidContract`. An admitted run cannot reach one: admission traced and bound
every call, or refused the run as `Incomplete`.

### dispatch

`dispatch` checks, without side effects: a call is owed (`InvalidCall`), it was
not dispatched yet (`AlreadyDispatched`), and each generic Scalar transport fits
the actual arguments (`UnsupportedTransport`). It then marks the call dispatched
and invokes the call's original handler exactly once. A repeat, even after a
handler panic, cannot run it twice. The result is `Dispatched<R>`: the handler's
own `R`, unchecked, and the call's `CallId`.

The handler receives an `Invocation` with the declaration, its selector, the
original source site and its namespace (`namespace()`, an index into the
tables' namespaces: `main`, a file module's stem or a session line), the run's
tables borrowed for the call only (`tables()`), the actual arguments and `with` environment, the
instantiated parameter, result and witness types, and the pending resource
projections `pending_resource_type()` and `pending_resource_type_at(path)`.
Those projections read the frozen expectation and charge the dispatch meter,
never VM fuel. When a handler exhausts that meter, it receives a projection
error; the call stays dispatched.

### answer and reply

Both take the call's `CallId` and run the same preflight first:

1. The id names this machine's current, dispatched call. A stale, foreign,
   undispatched or already replied id is `InvalidCall`.
2. `Reply::File` is `InvalidReply`. `Reply::Value(Err(message))` is accepted and
   becomes the ordinary runtime Fault (`Reason::Host`) at the call.
3. A value must fit the owed result's frozen shape and domain; otherwise
   `InvalidReply`. A resource issued for another session is refused here.
4. When the value carries a function, its graph is traced and proved against
   the run's current profile, as at admission, including the `Incomplete`
   refusal. A new binding becomes part of the run.

The preflight reads the machine through shared borrows, so every refusal leaves
the waiting call, the owed call, the profile and fuel intact, and the same call
can be answered again. `answer` then delivers the value and stops. `reply`
also reserves the next step's binding lookup before it delivers, then runs on
to the next `Request` or `Done`. An accepted reply is never rolled back: a
refusal from a later `next_stop` leaves it delivered.

### replace_profile

Between runs, the new profile is simply taken; the next `begin` proves
against it. An ended run with its terminal result still queued counts as
between runs: replacement needs no re-proof and leaves that result queued.
In that same state, `withdraw` still returns `RunPaused` until `next_stop`
consumes the terminal result.

A run is paused from `begin` until it ends, even when no call is owed and no
stop is queued. A paused run is first re-proved, purely, against the new
profile: the graph admission traced from its entries, its input and every
accepted callback-carrying reply, with the same `Incomplete` refusal.
On acceptance, later
requests and reply code bind to the new profile under the next profile epoch. A
call already owed, dispatched or not, keeps its `CallId` and its original
handler until it retires: an issued operation is never retargeted. A refusal
leaves the machine, owed call, profile and epoch unchanged.

The re-proof covers everything the run could reach, not only what lies after
the current position. A replacement that drops a member the run used only
earlier is therefore refused while the run is paused.

### abandon

`abandon` ends the run in progress without invoking the Host or undoing any
effect. The owed call, dispatched or not, is dropped: its `CallId` is stale, and
a late `reply`, `answer` or `dispatch` is `InvalidCall`. The machine is no
longer paused, so `withdraw` is accepted. Nothing else changes: globals, module
inits, lines, charges, the profile and the installed code stay. It returns true
when a run was abandoned. False, as for `Machine::abandon`, leaves an already
queued terminal stop intact; consume it with `next_stop`.

### Observation

~~~text
CheckedMachine::lines(&self) -> &[(usize, Value)]
CheckedMachine::frames(&self) -> &[vm::Frame]
CheckedMachine::globals(&self) -> impl Iterator<Item = (usize, &Value)>
CheckedMachine::charged(&self) -> u64
CheckedMachine::budget(&self) -> Option<u64>
CheckedMachine::set_budget(&mut self, Option<u64>)
CheckedMachine::view(&self) -> Option<RunView<'_>>
RunView::{tables, bodies, receiver_contexts, main}
~~~

These read the machine as the `Machine` methods of the same names do;
`set_budget` sets the VM fuel of the runs to come. `RunView` borrows the
installed code: `tables()` is a shared `&hir::Tables`, never the code's shared
table cell, and the view cannot be held across a mutation of the machine. There
is no `&mir::Program`.

### withdraw

`withdraw` applies a `CheckedWithdrawal` from `CheckedSession::withdraw`, as
`Machine::withdraw` follows `Session::withdraw`. The machine forgets the
withdrawn line's definitions, globals, tests and module initialization; the
live prefix stays usable and later lines may reuse the freed indexes.

- `InvalidWithdrawal`: the ticket is from another session, names a line this
  machine never joined, was already applied, or the machine has since joined a
  later line. Apply a withdrawal before running newer code.
- `RunPaused`: a run is in progress, even with no owed call or queued stop.
  Paused code may still reach the line. Even after the run ends, consume its
  queued terminal result with `next_stop` before retrying the same ticket.
  `replace_profile` already accepts a replacement without re-proof while that
  terminal result is queued.

An admission refusal of `begin` or `run` does not withdraw the refused line
from its `CheckedSession`. The line stays published, so the next admitted run
selects a catalog that includes it and runs its module initialization. A
caller that wants to drop the line withdraws it with `CheckedSession::withdraw`
only, while it is still the session's last accepted line. The machine never
joined the line, so there is nothing to apply to the machine.

A source revision published while a run is paused does not change that run:
replies and profile replacement keep using the catalog the run was admitted
with.

Sources: [`CheckedMachine::next_stop`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::dispatch`](../driver/admit/src/admit/runtime.rs),
[`Invocation`](../driver/host-contract/src/profile.rs),
[`CheckedMachine::preflight`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::answer`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::reply`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::run`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::replace_profile`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::withdraw`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::run_with_input_from`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::abandon`](../driver/admit/src/admit/runtime.rs),
[`RunView`](../driver/admit/src/admit/runtime.rs),
[`InputDescriptor`](../driver/admit/src/admit/input.rs),
[`Executable::check_script`](../driver/admit/src/admit/producer.rs),
[`CheckedMachine::prepare_installed`](../driver/admit/src/admit/runtime.rs),
[`CheckedSession::withdraw`](../driver/admit/src/admit/producer.rs).

### REPL views

A REPL reads its session through `CheckedSession` the way it reads a legacy
`Session`.

~~~text
CheckedSession::query(&mut self, &str) -> Outcome<Result<CheckedReport, PrepareError>>
CheckedSession::source(&self) -> &str
CheckedSession::lines(&self) -> impl Iterator<Item = &str>
CheckedSession::withdrawn(&self, &str) -> bool
CheckedSession::checks(&self, Option<&str>) -> Vec<typed::Check>
CheckedSession::settled(&self, Option<&str>) -> Vec<check::Settled>
CheckedSession::documentation_view(&self, &CheckedReport, ExprId) -> Vec<LogicalBlock<'_>>
CheckedSession::strict(&mut self, bool)
CheckedSession::compile_budget(&mut self, u64)
CheckedReport::{module, entries, resolved, typed}
~~~

Each returns what the `Session` method of the same name returns over the same
lines. The getters borrow the session and pay nothing. The report views borrow
the report; neither a report nor a view holds a Unit or the session's tables.

`query` checks a line without accepting it. It runs on a scratch copy of the
session, so it publishes nothing, accepts nothing and changes nothing a later
line reads: the next line and its charges are those of a session that never
queried. A file the query loads stays in the copy, and a later line that uses
it asks for it again. A file request is answered with `reply`. A later `line`
or `query` abandons it once that call has paid for its text (and, for a query,
its copy), even if it is refused later; so does a `withdraw` that succeeds. A
call refused before that point keeps the waiting query.

A query pays a fresh meter at the producer limits, all before the copy is made:

- four units of work a byte of text, as a line does;
- the copy: one unit of work a byte of text the session holds, each byte once
  (its source, its lines, each declaration module, each loaded file, the
  absent and withdrawn names, and a waiting line's text and stems). A line's
  parsed module adds nodes, not bytes, so the charge grows linearly with the
  session;
- the copy's entries in nodes, each also one unit of work: the parsed nodes of
  every line, file and declaration module, the frame's bindings, the
  declared-expression cache, the settled entries, the table nodes and a
  waiting line's file errors (each error also pays its file's stem in bytes),
  and the type nodes of each line's expressions and bindings, of the frame's
  bindings and of the weak variables. Types are unshared trees and `(a, a)`
  doubles the type of `a`, so a line's types can far outgrow its parse;
- then its checking and compile phase.

A query that a limit refuses is `LimitExceeded`. Refused before its copy, it
changes nothing, a waiting query included. Refused later, it has abandoned the
waiting query and changed nothing else.

`strict` and `compile_budget` set the options of the lines and queries to
come; accepted lines keep their checks. The session interface cache and its
intrinsic comparisons read neither option: an interface is built from the
declarations, files and interface limits only, and a comparison's verdict
depends only on the interface. The setters therefore leave the cache as it
is, and a line after a change equals, charges included, the same line in a
session built with the new option. The builder still pays, as in Limits.

`:ir` and `:mir` are not views: a REPL keeps a display-only legacy compile for
them, which never runs.

Sources: [`CheckedSession::query`](../driver/admit/src/admit/producer.rs),
[`CheckedReport`](../driver/admit/src/admit/producer.rs),
[`tests/admission_repl_views.rs`](../tests/admission_repl_views.rs).

## Private checked transfer

`CheckedMachine::retain_result()` explicitly retains its latest successful
result as an opaque `TransferRoot`. The machine records only a weak terminal
receipt before returning the ordinary Value: this adds no payload retention or
admission charge to ordinary runs. If all ordinary owners drop or detach that
allocation before retention, `retain_result` refuses `InvalidCall`. A new run
expires the receipt. An explicitly retained root owns its result independently.

`CheckedMachine::export(&root, TransferLimits)` produces a move-only
`TransferPacket` only for a root belonging to that quiescent machine. The packet
is `Send`; Machines, Values, handlers and Profiles remain owner-local. Import
constructs fresh local allocations:

~~~text
CheckedMachine::import(packet, destination_profile, fuel, TransferLimits)
    -> Result<(CheckedMachine, TransferRoot), ImportFailure>
ImportFailure::into_parts(self) -> (TransferPacket, TransferError)
TransferPacket::charges(&self) -> TransferCharges
CheckedMachine::begin_root(&root, input: Option<Value>, RunLimits)
    -> Result<(), RunError>
CheckedMachine::run_root(&root, input: Option<Value>, RunLimits)
    -> Result<Outcome<Result<Value, vm::Fault>>, RunError>
~~~

Every failed import returns the original packet for recovery. Export/import run
no source, initializer, predicate or host handler. Import reconstructs the
actual checked source products and proves retained code against the destination
profile; the source profile's bindings do not cross threads. Values, captures,
constants and nominal witnesses preserve shared allocations and distinct equal
allocations. Nominal records, callables, Meaning and Packed values retain their
checked catalog and compiler metadata. Actual resources refuse `Affinity`,
including nested ones. Non-finite floats, non-canonical Big integers (values
that belong in the small integer representation), and malformed creation
generation/revision counters refuse `InvalidPacket`. There is no public raw
Value, Program or byte-to-packet constructor.

`begin_root` proves the retained result against the machine's current profile
before changing its run. A callable accepts exactly its zero or one remaining
spot; data accepts no input and returns directly. Covered pending module
initializers run once before a callable, then the existing VM call machinery
enters that callable. Source main is never replayed. `next_stop`, `dispatch`,
`answer`, `reply` and paused profile replacement drive and re-prove the same
run. A later input or callable-carrying reply cannot use omitted code, constants
or globals. A failed gate preserves the old run; a stale or foreign root cannot
authorize entry.

Transfer limits independently bound logical packet bytes, decoded payload,
conservative allocation charges, path depth and roots, together with ordinary
graph/work quotas. They do not promise heap, CPU or latency bounds. Transfer is
not persistence or native-resource sharing.

The allocation default is 512 MiB of conservative logical cumulative allowance,
charged before allocation. It is not allocator bytes or resident memory. A
callable packet includes the checked evidence the destination uses to prove and
run it, including Prelude. The parser trivia, diagnostics, documentation and
original catalog text stay with the producer. Compiled limit-test entries and
their executable bodies travel with the program. The default is sized from
the four measured builds below; callers transferring larger builds must raise
it explicitly. The transfer defaults are 64 MiB each for packet bytes and
decoded payload, 512 MiB for allocations, depth 256, and 65,536 roots. Ordinary
graph/work quotas also apply independently.

Controlled buffers prepay their element layouts and requested capacities,
including coexistence, growth and iterative cleanup. Transfer type-copy and
value-fit buffers also prepay their layouts, boxes and limbs. Appended vectors
reserve four element slots per element, with a minimum capacity of four (eight
for byte elements), to cover cumulative geometric reallocations. Prepaid
copier, index and traversal counter work is exempt from the observer only
during its atomic reservation; opaque proof callbacks retain the observer.
That observer conservatively reserves 512 bytes per scratch slot, eight slots
per graph node/member, four per edge, and 64 bytes per work unit. Both methods
share the same transfer allocation ledger and reserve before allocation. They
deliberately overcount comparisons and possible simultaneous buffers; they do
not measure the allocator. Ordinary admission has no transfer observer.

Measured with Rust 1.98.1, 64-bit debug builds and independent fresh
export/import meters. An external counting allocator checked cumulative
allocation requests, including reallocations; import excludes profile
construction. Import charges below are the minimum successful allocation
allowance, found by an exact/one-less binary boundary search. Packet bytes
are the structured content counter; this private Rust packet has no
serialized wire length.

| Program | Packet bytes | Export allocation charge | Import allocation charge |
| --- | ---: | ---: | ---: |
| Captured Text closure | 5,155,709 | 144,881,434 | 170,742,419 |
| Integer identity | 5,150,813 | 144,006,757 | 145,593,868 |
| Standard `wc.fipe` | 6,193,848 | 166,207,110 | 373,473,965 |
| Prelude map/filter/sort | 5,178,070 | 164,260,654 | 252,801,091 |

## Call identity

A `CallId` binds four things: the machine that issued it, the run, the request
within that run, and the profile epoch. Two ids are equal only when all four
match, and the machine part compares by owner identity, so an id with equal
numbers from another machine is still foreign. Its fields are hidden from the
documentation and are outside the supported API. They are public only so that
`fipe-admit` can issue ids across the package boundary. Their visibility is to
be narrowed in 0.2.6. Supported code obtains a `CallId` only from an issued
call.

- Each request gets a fresh id; a finished call's id is never current again.
- A new `begin` starts a new run. The epoch advances when a run begins under a
  different profile or a paused run accepts `replace_profile`.
- An id issued before a replacement stays current for its own call; it does not
  move to the new epoch.

Sources: [`CallId`](../driver/host-contract/src/profile.rs),
[`CheckedMachine::current`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::enter`](../driver/admit/src/admit/runtime.rs).

## Limits

Admission work is counted in logical units on a meter, separately from VM fuel.
Each attempt gets a fresh meter: every `CheckedSession` line, reply or
withdrawal, every `Profile::new`, and every `CheckedMachine` call that takes
`RunLimits`. `run_with_input_from` and `begin_with_input_from` pay a meter for
the gate before the read and a fresh one for the gate after it.
`CheckedMachine::withdraw` takes none: it validates its ticket in
constant work and then does the ordinary `Machine::withdraw` work.

| `RunLimits` field | Default | Counts |
| --- | --- | --- |
| `nodes` | 1,000,000 | graph and copy nodes |
| `edges` | 4,000,000 | graph edges and bindings |
| `members` | 65,536 | member comparisons |
| `work` | 100,000,000 | all logical work, including each node, edge and member |

`ProducerLimits` and `ProfileLimits` are the same type with the same defaults.
The source `Interface` keeps its own `Limits`. Bounds are inclusive. Each charge
is reserved before the work it pays for; exceeding one gives
`LimitExceeded { bound }` and the entry's usual refusal guarantees. Every entry
charges before its first mutation, and `begin`'s proof already pays at least
each later step's binding lookup, so a run that `begin` admitted does not exceed
the same limits while stepping.

A `CheckedSession` builds its source interface once per file set, and the
builder pays. The line, reply or withdrawal that builds it is charged for the
whole build on its own meter, and is refused at its limit exactly as if
nothing were cached. When that entry commits, the session keeps the interface
and every intrinsic comparison verdict reached against it (errors are never
kept). A later entry whose declarations, files and interface `Limits` are all
equal reuses them and pays only its own work. A changed file set rebuilds and
pays again. A refused entry keeps nothing, so the session and what it keeps
stay as they were. Reuse only removes charges, so any limit that refuses a
reusing entry also refuses the same entry when it rebuilds. Comparing the
reuse key is not charged: the declarations were charged when the session was
created, and the files when their replies arrived.

`Profile::new` also charges each entry's contract comparison, the one
dispatch uses, to its `ProfileLimits`. That costs far more than the entry's
own node, edge and member: one entry for `good: Small -> U8`, with
`Small: Integer where self < 10`, needs about 1,700 nodes and 20,000 work.
Too small a limit gives `LimitExceeded`, never `InvalidProfile`.

These are logical quotas. They do not bound CPU time, heap, stack depth or
latency.

Sources: [`RunLimits`](../base/src/meter.rs),
[`RunMeter::reserve`](../base/src/meter.rs),
[`CheckedSession::line`](../driver/admit/src/admit/producer.rs),
[`lookup`](../driver/admit/src/admit/runtime.rs).

## Known limits in 0.2.2

Admission cannot prove these shapes within the default `RunLimits`, so
every checked route refuses them: `fipe run`, the REPL, the debug adapter
and checked scripts and `CheckedSession`s in an embedding.

- A call to `json.parse` or `json.stringify` from `std.codec.json`, and so
  to `decode` or `encode`, which call them.
- A recursive function that returns composed callables, such as
  `chain: Integer -> (Integer -> Integer) = k => if k == 0 { c0 } else { compose c0 (chain (k - 1)) }`.
- A fold over a stored collection of callables when one of them returns a
  fresh closure over its argument, such as
  `relay2 = callback => (n => callback n)`.

The cause is the re-expansion of call contexts while admission traces
where each operand comes from (`source_work`): the codec's call graph, and
each pass over the higher-order shapes, add contexts until the node limit
is reached. The refusal is `LimitExceeded { bound: Nodes }`, except that a
checked script with the fold is refused earlier with `ValueProof`. Either
way it comes before any effect: no host call runs, so nothing is written.
The ordinary `Machine` runs the same programs. So in 0.2.2 the JSON codec
runs only on the ordinary `Machine`, and the checked qualification
transform from stdin to stdout uses `std.path` only. A fix is tracked for
0.2.3. [tests/admission_known_limits.rs](../tests/admission_known_limits.rs)
pins each shape.

## Errors

`RunError` refusals come before effects. A runtime failure after admission is a
`vm::Fault` inside `Outcome::Done`, never a `RunError`.

| `RunError` | Meaning |
| --- | --- |
| `MissingProducer`, `StaleContext`, `InvalidReference`, `InvalidContract` | The code or the machine's state does not authenticate. |
| `InputArity { spots }`, `InputMismatch`, `InvalidInputReference` | The supplied input is refused. |
| `ValueProof { at }` | Admission cannot validate an internal value, type or provenance proof; this does not identify a bad launch input. The original locator is retained, including when it has no source location. |
| `MissingMember`, `IncompatibleInterface`, `UnsupportedTransport` | A reached Host member is absent, its contract differs, or its transport cannot carry the call. |
| `MissingIntrinsic`, `IncompatibleIntrinsic` | A reached intrinsic is absent from, or differs from, the session's catalog. |
| `Incomplete { at }` | The run reaches a walk the graph does not model, so not every reached call is proved. |
| `InvalidProfile { selector }`, `DuplicateEntry { selector }` | `Profile::new` refused an entry: its member is not a host provider, or not the member and contract at its selector in the profile's interface; or its selector is listed twice. |
| `InvalidCall`, `AlreadyDispatched`, `InvalidReply` | A step, dispatch or reply does not match the current call. |
| `InvalidWithdrawal`, `RunPaused` | The withdrawal ticket is never valid here, or is valid only after the run ends and any queued terminal result is consumed. |
| `LimitExceeded { bound, at }` | A logical limit was reached. |

Migration: `RunError::ValueProof` is a new public variant. `RunError` is not
`#[non_exhaustive]`, so downstream exhaustive matches must add this variant
or a fallback when updating.

`required` in member errors is the member's selector in the code's own source
catalog. Most variants also carry `at: Locator`, bounded coordinates of the
refusal: optional body, block, node, source and member indexes, plus a source
span. A locator copies no source text or values. The Standard host cannot prove
which file owns a locator's span, so `fipe_host_runner::HostRun::run` and `fipe run` omit admission
sites and show the entry path as run context:
`the run is not admitted for FILE: <why>`. This also applies to refusals
inside used modules and the prelude. Guarded input and output refusals
retain the trusted runner's wording.


`PrepareError` is the source side's refusal:

| `PrepareError` | Meaning |
| --- | --- |
| `InvalidDeclarations(Error)` | `CheckedSession::new` refused the declarations. |
| `InvalidState` | The session is in the wrong state for the call, for example `CheckedSession::reply` with no file request owed or with a non-file reply. |
| `InvalidTicket` | `CheckedSession::withdraw` with a ticket from another session or for a line that is not its last published one. |
| `InvalidSource { site }` | Checked source could not be published, for example `Executable::check_source` on source with diagnostics. |
| `LimitExceeded { bound }` | The producer's logical limit was reached. |
| `RevisionExhausted` | The session's revision counter overflowed. |

A line with diagnostics is not an error: its `CheckedReport` lists them and has
no `Executable`.

`AcquireError<E>` is the refusal of a delayed-input entry: `Refused(RunError)`
from either gate, or `Reader(E)` from the reader.

Sources: [`RunError`](../driver/admit/src/admit/runtime.rs),
[`Locator`](../driver/admit/src/admit/runtime.rs),
[`PrepareError`](../driver/admit/src/admit/runtime.rs),
[`CheckedSession::reply`](../driver/admit/src/admit/producer.rs),
[`Executable::check_source`](../driver/admit/src/admit/producer.rs),
[`CheckedSession::finish`](../driver/admit/src/admit/producer.rs).

## What admission does not guarantee

- **Resources.** CPU time, heap, stack depth and latency are not bounded; the
  limits are logical quotas.
- **Handler behavior.** Admission proves that an entry exists, matches its
  contract and can carry the call. It does not prove that the handler returns
  correct data or never fails. Grants are the handler's per-call policy: a
  handler that refuses returns `Reply::Value(Err(..))`, which is a runtime
  Fault at that call.
- **Rollback.** Effects of accepted dispatches and replies are not undone by a
  later refusal or Fault.
- **Consumed input.** A delayed-input entry refused after its read, or whose
  reader fails, does not restore the input the reader consumed.
- **Other routes.** Standard's `HostRun::run`, and so `fipe run`, uses this path;
  `HostRun::run_trusted` keeps the legacy one. FFI providers can bind entries
  through `Provider::bind` for checked dispatch; the C/Rust provider proof
  exercises this path. The REPL and the debug adapter also use this path
  ([client/repl-core/README.md](../client/repl-core/README.md),
  [language-support/dap/README.md](../language-support/dap/README.md)). The native and LLVM backends
  do not use this path yet.
