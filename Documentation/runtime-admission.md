# Runtime admission

The guarded runtime proves a whole run before any Host handler runs. A run is
admitted only when every Host member it can reach, through its code, its input
and every callback a reply hands back, is implemented by the Host's handler
table with a compatible contract and a supported transport. Otherwise it is
refused with a typed error and the machine is left exactly as it was. A host can
choose to have its calls checked [one by one](#when-host-calls-are-checked)
instead, as the run makes them.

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
| `Scripts` | Checks many whole scripts against one host's declarations, each as `Executable::check_script` does, sharing the work that is the same for them ([embedding API](api/09-embed.md)). |
| `CheckedDeclarations` | The host declarations, checked independently of the script's session. |
| `Offer`, `Offers` | Each offer pairs a checked declaration with its transport and handler. Together they describe what the host offers. A plain Rust function makes one with [`Offer::function`](api/09-embed.md#offer-a-rust-function). |
| `CheckedMachine` | Owns a VM `Machine` and runs `Executable`s with the host's offers. |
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

`Executable::check_script_cached`, and `check_prepared_script_cached` over a
prepared library, take a `Store` as well. They read the result of an earlier
check there when every input and the build are the same. Otherwise they make the
check and put its result there if it has no diagnostic. The report and its
charges are the same either way. The store holds no proof of host calls: a
loaded program is admitted against the offers of this process, as a program
checked now is.

`Offers` is immutable. Admission and dispatch use the same offers, so the
handler that serves a call is the one admission checked for that call.
A handler can capture a provider by reference for the lifetime `'p` of the
offers.

~~~text
CheckedDeclarations::declaration(&self, selector: usize) -> Option<CheckedDeclaration>
Offer::function(member: CheckedDeclaration,
                function: Fn(&mut H, A, ..) -> Result<T, String>)
    -> Result<Offer<'p, H, R>, HandlerMismatch>   // R: From<Result<Value, String>>
Offer::new(member: CheckedDeclaration, transport: Transport,
           handler: impl for<'c> Fn(&mut H, HostCall<'c>) -> R + 'p) -> Offer<'p, H, R>
Offers::new(checked_declarations: CheckedDeclarations, offer_rows: Vec<Offer<'p, H, R>>, limits: OfferLimits)
    -> Result<Offers<'p, H, R>, RunError>
CheckedMachine::new(offers: Rc<Offers<'p, H, R>>, fuel: Option<u64>) -> CheckedMachine<'p, H, R>
Transport = Value | Scalar | Data
~~~

`selector` indexes `checked_declarations.members()`.
`CheckedDeclarations::declaration` returns `None` if the selector is out of
range or the member is not an external declaration in a Host or `commands`
module. A `CheckedDeclaration` records the selector and the full declared
contract, including parameter and result types, ranges and `where` refinements.

`Offer::function` compares the Rust types of a function with the declared type
when the offer is built, and chooses the transport from them
([embedding API](api/09-embed.md#offer-a-rust-function)). Use `Offer::new` for
resources, functions, type parameters, one closure for many members and a
reply that comes later.

Build each offer from the same checked declarations you pass to `Offers::new`
or from equal ones. Before any run, `Offers::new` checks that each offer
matches the member and contract at its selector. It uses the same source
comparison that dispatch uses to find the selector for a call. Reordering
members, changing a module, arity or scalar type, or even changing a
refinement from `Integer` to `U8` can cause `InvalidOffer`. Listing a
selector twice gives `DuplicateOffer`.

`fuel` sets the ordinary VM fuel budget. Admission work has a separate
meter (see [Limits](#limits)).

`Transport::Value` carries any checked value, including resources and
callbacks. `Transport::Scalar` carries only `()`, `Bool`, `Integer`, `F32`,
`F64` and `String` in every parameter and the result. Dispatch checks each
generic parameter or result of a scalar offer against the actual call.
`Transport::Data` takes any argument, and its handler replies with data only:
scalars, records and containers of them, no function, packed value or resource.
A script's run that can reach offers of data only may pay a lower resource price,
if its types allow it too. With a proof, a reply is checked to be data
(`InvalidReply`) only in a run that gets this price; in any other it is compared
with its type. [At the call](#when-host-calls-are-checked) it is always checked.

Sources: [`Offer::new`](../driver/host-contract/src/offers.rs),
[`Offers::new`](../driver/host-contract/src/offers.rs),
[`CheckedMachine::new`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::prove_calls`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::dispatch`](../driver/admit/src/admit/runtime.rs).

## When Host calls are checked

The host chooses when the Host calls of a run are checked:

| Setting | The check |
| --- | --- |
| each run (the default) | `begin` or `run` proves all calls before the run starts. |
| once, kept | `Executable::admit` proves them once and each `Admitted::start` uses the result ([Admitted](#admitted)). For a program without an input, run many times. |
| at the call | `CheckedMachine::new(offers, fuel).at_call()` starts the run without a proof. `dispatch` looks up the offer of each call. |

~~~text
CheckedMachine::at_call(self) -> CheckedMachine<'p, H, R>
~~~

The setting is for the life of the machine. Everything on this page describes the
default; this section says what "at the call" changes.

**Always checked**, before the program uses the value or a handler runs:

- the code, the input's arity, and the type and content of the input;
- the type and content of each reply, and for an offer of `Transport::Data` that
  it is data;
- the parts of each function in an input or a reply;
- that no float in an input or a reply is a NaN or an infinity, also in a packed
  value and in what a function holds;
- for each call: that it has an offer (`MissingMember`), that the offer's
  declaration is the source's (`IncompatibleDeclaration`), and that a scalar
  transport can carry every argument and the result (`UnsupportedTransport`).

Not compared, in any setting, at an opaque type or a type parameter: the content
of a packed value with the type it states, and the fields of a record. A host
that builds such a value wrongly can make a run call a host member with a value of
another type, or stop with an internal error message. So can a right value that
[another script](#values-from-another-script) made.

A call that is refused stays waiting, and no handler runs for it. `dispatch` gives
the same error again, also after `replace_offers`, as a waiting call keeps its
offers. `abandon` ends the run, and the machine can start the next one.

A proof checks replies to be data only in a run that gets the lower resource price.
Nobody knows that at the call, so there each reply of an offer of data is checked,
also one that a proved run at the full price takes.

**Lost at the call:**

- [Delayed input](#delayed-input) is read before a later call is refused. With a
  proof the refusal comes first, and nothing is read.
- Earlier calls of the run may already have had their effects when a later one is
  refused.
- A program that a proof refuses starts: one with a call that has no offer, also
  if the run never makes it, and one refused as `Incomplete`, or for a
  `LimitExceeded` of the trace. A packed reply that a proof cannot follow is
  delivered.
- In the run that gets a packed reply, a proof refuses the use of a member such
  as `show` of it. At the call it runs, also when the reply is a record that
  [another script](#values-from-another-script) made.
- The proof also notices code that the compiler did not make right, such as a call
  without a known target or a Prelude member without its native. At the call this is
  not looked for: such a run ends with an error where it meets the code.
- A program that would pay the lower resource price, because every offer it
  reaches is known to return data only, pays the full price in VM fuel.

The machine keeps the offer it found, so a second call of a member is not looked up
again until `replace_offers`. `replace_offers` during a pause follows no calls:
each later one is looked up in the new offers. A machine made by
[`import`](#private-checked-transfer) of code holds only the code that a proof
reached, so its runs are always proved; one made by an import of plain data holds
none and takes the setting. `begin_external` refuses a machine with this setting
(`InvalidCall`), because the external engine needs the offers a proof finds.

[`examples/custom_host_at_call.rs`](../examples/custom_host_at_call.rs) runs one
script under the three settings. The host offers `save` and not `send`:

```sh
cargo run -p fipe --example custom_host_at_call
```

```text
each run: MissingMember, 0 saved
once, kept: MissingMember, 0 saved
at the call: MissingMember, 1 saved
the next run: Int(3), 2 saved
```

Sources: [`CheckedMachine::at_call`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::find_offer`](../driver/admit/src/admit/runtime/drive.rs).

### Values from another script

A value at an opaque type such as `Show` or `Eq` belongs to the script that made
it: its type is a number in the tables of that script, and another script can have
another type at that number, or none. A host that keeps such a value from one
script should not give it to another. It should have both declare the type of plain
data, such as `String` or `Vec<Integer>`, in place of `Show`. A record, a `Maybe`
or a union can be refused in another script also at its declared type.

At `Show`, most numbers and text, and lists and tuples of them, work in another
script. Some do not, depending on the lines of that script: `(1.5, "a")` can be
refused as an input, and stop the run as a reply. At `Eq` a comparison can end in
a Fault.

A record or a constructor, such as `Just 5` or `True`, can be read as another type.
This includes the types of a file module that both scripts use, and of the host's
own modules. Such a value can

- show as another type, as `String 5` for `Just 5`;
- stop the run with an internal error message;
- call a host member with a value of another type, such as a `String` where
  `Integer` is declared. [`Offer::function`](api/09-embed.md#offer-a-rust-function)
  refuses such an argument with a Fault; the handler of an `Offer::new` gets it.

As an input this can happen in every setting: `InvalidInputReference` refuses many
such values, not all. As a reply it can happen at the call, and in every setting
in a later line of a session that kept the reply. In the run that gets the reply,
a proof refuses the use of a member such as `show` of it, plain data included. So
no setting is a protection.

## What admission guarantees

Every run entry, `begin`, `begin_with_input`, `run` and `run_with_input`, goes
through one gate. There is no shortcut entry and no placeholder that admits a
run while part of its graph is unchecked. Only a machine set by
[`at_call`](#when-host-calls-are-checked) leaves step 4 out. The gate checks, in
this order:

1. **Code.** The `Executable` comes from a live `CheckedSession` that has its
   line, and its indexes agree with the code this machine already joined. A new
   run uses the catalog that its line was checked in. A machine that ran later
   lines runs an earlier one again in the catalog that it and the session both
   have. There is none if each of the two has a line that the other has not, as
   when the machine was not told of a withdrawal and a new line waits. So a run
   gets no file, no member and no meaning of a line that did not run yet.
   Otherwise `MissingProducer`, `StaleContext` or `InvalidReference`.
2. **Input arity.** For an input entry, the last line must make a function with
   exactly one open spot, before the supplied value is looked at. Otherwise
   `InputArity { spots }`.
3. **Input value.** The value must fit the spot's type and domain. Callbacks
   inside it must have well-formed parts. A NaN or an infinity fits no type.
   Otherwise `InputMismatch` or `InvalidInputReference`.
4. **Graph.** The complete call graph is traced from the run's entries and the
   callbacks in its input, including dispatch rows and native callbacks. Code
   that runs at a site other than a call is entered as well: the `where` test
   bodies of an argument's entry, of a gate pattern and of a checked
   conversion, and the input guards of an admitted argument. For every Host
   call in the traced code, admission finds an offer, compares its declaration
   with the source contract and checks that the transport can carry the call. Every
   intrinsic call in the traced code, and every intrinsic a witness selects, is
   checked against the session's intrinsic catalog.
   Otherwise `MissingMember`, `IncompatibleDeclaration`, `UnsupportedTransport`,
   `MissingIntrinsic` or `IncompatibleIntrinsic`. Then the trace itself must be
   complete: every call the run can enter has known targets, including, for an
   input entry, main's result applied to the input. A callable that arrives in
   the input or in a Host reply is traced as a root of its own, at entry or at
   the reply, so a call of it needs no target here. Otherwise
   `Incomplete { at }`, located at the first such call the graph does not model.
   In `n * (fact (n - 1))` the product waits for a result that is the product
   itself. When the trace can add nothing more and a call still waits, plain
   data that such a call gives back counts as known. The targets of every call
   must still be known, so a run that would call a function or a packed value
   which came back this way is refused.
   A call made inside a running call of the same function, with the same
   types, is traced with the running one: a parameter or a captured value there
   may be what any of these calls brought. So a recursion is traced once,
   however many rounds it takes, also when each round makes a new record, list
   or function. That trace does not know which values came together in one
   round. If it refuses, each call is traced apart, and the run starts if that
   proof holds ([limits](#limits)). A few programs stay refused
   ([known limits](#known-limits)).
   A function that is handed on, as in `[f, g] | map (x => count 2 x)`, is also
   traced where it is kept, with an `x` that is not known there. What that code
   calls is traced apart from the calls of the run, so it does not refuse them.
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
that run's initial state. When a reply carries a callable or the offers
change during a pause, admission revisits main with those facts. Called
contexts do not inherit them. Completion, a runtime fault, abandon or withdrawal discards the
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
- `len` that meets a written or host-declared row by its static type, and `sum` whose written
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
- a read of a global callable that a line stores, not a module, after a call
  the graph cannot prove leaves the global unchanged, such as a `map` or a
  `sort --by` over written-row keys initializing another global of the same
  line. A complete native with no callback or member use preserves globals;
  its argument initializers and the selected guards are still traced;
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
against the destination host's offers. This includes `eq`/`count`, `cmp`, `show`,
written `read`, and the modeled `add`/`zero` paths of `sum`. Unmodeled rows
keep their ordinary call refusals. The walk visits every position of the
types, including those below a written row. A free `read` into a concrete
meaning with a written `read` row enters that row with the text. Admission
also traces the rows' own calls and looks up an offer for each Host call.

A place of a member limit, such as `x: Show` or the elements of a
`Vec<Eq>`, holds a packed value: the walk selects the row by the tag of the
value inside, which no static type names. When a traced `show`, `==`, `cmp`
or `len` walk meets such a place, admission does not enter a row there. It
reads the code of every written and host-declared row of the member instead,
and finds each declared member that this code may call: directly, in the
bodies, `where` tests and dispatched members it names, and in the walks it
makes. The run needs an offer for each of them, so it is refused with
`MissingMember` when one is absent, and with `UnsupportedTransport` when the
offer cannot carry it. A row may also be generic, or belong to a type that
holds a function.

Such code names what it calls, except when it calls a function value:

```fipe
show = self => [1] | map (n => show n) | join ""  # a function this body made
show = self => self.f 1                           # any function of the run
```

A function value counts as known only when the calling body itself made or
named it, and only for as many arguments as it takes; what a call returns, a
part of a value, a parameter, a capture and a global are not known. The same
holds for the function that a native such as `map` or `fold` is given. An
unknown function may be any one the run can hold. Then the code that the run
refers to counts too, with the functions kept in the globals that code reads,
the functions they capture and the `where` tests attached to them.

An operator such as `+`, `<` or `==` in a function without a concrete type is
a call of an unknown function: the function is generic and gets the code of the
operator from its caller. Then every function of the run counts, though the
row calls none of them. A written type removes the need:

```fipe
show = self => { f = n => n + self.n                      # `+` is unknown
show (f 1) }
show = self => { f: Integer -> Integer = n => n + self.n  # `+` is known
show (f 1) }
```

So a run needs more offers than its calls. Code that does not run needs one
in these cases:

- the row of a type that is never packed, when the run walks a packed value
  by that row's member, or by another member that has the same name;
- each row of a member that read code walks or calls by its limit;
- a branch, or a function made but not called, in code that is read;
- every function the run refers to, when read code calls an unknown function,
  an operator in a function without a concrete type among them;
- every row of every member and every function the run refers to, when read
  code uses `read` at a type parameter (`rd: Read a => ...`), because the row
  is then not known.

A function that neither the run nor a row refers to needs no offer, unless a
global they read holds it.

This work is charged to the run's `RunLimits`. The read code is paid for once,
and so is the offer of each member it calls, for each line whose code calls it;
a call that the trace has proved needs no second lookup. A run that almost
reaches a limit without a packed value may therefore be refused with
`LimitExceeded` when it walks one. This can also come at a Host reply, after
the call was made, when the reply brings a function that walks a packed value.
In a session of several hundred lines that each have a row with a Host call,
such a reply costs clearly more, as each line counts on its own. The call then
still waits, and the host can answer it again with a larger limit.

A packed Host reply, in the run that gets it, and `==` called on two packed
values rather than on what holds them, stay refused as `Incomplete`.

A function in a Host reply is traced when the reply arrives, so a missing
offer for its calls stops the run there with `MissingMember`. That trace does
not take up the functions of earlier replies again. When such a function
receives a later reply and calls a function from it, a call that is only
reached this way stops the run with `InvalidContract`. A machine made by
[`at_call()`](#when-host-calls-are-checked) runs such a program, as it looks up
the offer of each call when the run reaches it.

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

A global of another module, such as `helper.n`, is stored by the init of that
module and by nothing else. A read of it in a run that starts this init takes
the init's stores as its sources, so `helper.n + 1`, `helper.xs | map f` and a
call of a function that `helper` stored are followed, and the Host members
such a function calls must be offered. A call or a test before the read does
not change the value. When the init ended with an earlier run, the read sees
the value in the slot.

No such read is refused for coming too early. A row or a function of the
module may run before the line that stores the value; the read then ends the
run with the fault "`x` has no value". The trace has named every member the
run can call before and after it.

This needs a slot to be empty until the init of this run stores it. An init that
did not end (a fault, `abandon`, or another run begun in its place) runs again
with the next run, so as a run starts the machine forgets the values of every
module whose init has not ended. Until then they can still be inspected. The
proof of a new run comes before that and leaves these values out of account.
Such an init may have stored a function or a packed value from a Host reply.
The Host may give another one this time, so the next run is refused as
`Incomplete` before the start if it needs that value to follow a call.

A function of another module that main lists, returns or passes on, such as
`helper.k` as the last line, may be called later. It is followed in full, also
when nothing in this run calls it: the members it calls must be offered, and
its code counts against the `RunLimits`, as in one file. What counts is the
code of all these functions together, long or short: with the default limits
it may hold some 70 to 90 lines like `[1, 2] | map f | filter g | sum`.
Each place that passes such a function on counts as well.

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
[`Executable::to_run`](../driver/admit/src/admit/producer.rs),
[`input_spot`](../driver/admit/src/admit/machine/prepared_programs.rs),
[`CheckedMachine::prove`](../driver/admit/src/admit/runtime.rs),
[`Trace::first_incomplete`](../driver/admit/src/admit/graph.rs),
[`Trace::data_only`](../driver/admit/src/admit/graph.rs),
[`Trace::walk_rows`](../driver/admit/src/admit/graph.rs),
[`walked_row`](../driver/admit/src/admit/machine/walked_rows.rs),
[`row_calls`](../driver/admit/src/admit/machine/row_reach.rs),
[`Trace::stored_by_main`](../driver/admit/src/admit/graph.rs),
[`Trace::early_stored_read`](../driver/admit/src/admit/graph.rs),
[`Trace::stored_by_module`](../driver/admit/src/admit/graph/globals.rs),
[`Machine::forget_unfinished`](../backend/vm/src/vm.rs),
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
CheckedMachine::replace_offers(&mut self, Rc<Offers<'p, H, R>>, RunLimits) -> Result<(), RunError>
CheckedMachine::withdraw(&mut self, &CheckedWithdrawal) -> Result<(), RunError>
CheckedMachine::abandon(&mut self) -> bool
CheckedMachine::take_call(&mut self, RunLimits) -> Result<CallId, RunError>
CheckedMachine::checkpoint(&self) -> Result<Checkpoint<'p, H, R>, RunError>
Checkpoint::start(&self, Option<u64>) -> CheckedMachine<'p, H, R>
~~~

`Checkpoint::start` proves nothing again. The new machine has the installed
code, the offers and the handlers that admission found before the checkpoint,
and it goes on inside the same run without passing the gate. A later `begin` on
it passes the gate as on any machine. `take_call` runs the checks of `dispatch`
and no handler, and its call is answered through the same preflight. See
[Going back](embedding.md#going-back).

This stepped run is refused until the host offers `read`. Once it does,
admission succeeds and the handler serves the call.

```rust
use std::rc::Rc;
use fipe::admit::{
    CheckedMachine, CheckedSession, Offer, CheckedDeclarations, Limits, ProducerLimits,
    Offers, OfferLimits, RunError, RunLimits, Transport,
};
use fipe::{check, decl::Declarations, embed::{Outcome, Reply}, value::Value, vm::Stop};

struct Counter { reads: i64 }

let header = || {
    let mut declarations = Declarations::new();
    declarations.module("io", "pub read: () -> Integer\npub write: Integer -> ()").unwrap();
    declarations
};
// Check the declarations and build offers only for the members in `names`.
let offers = |names: &[&str]| {
    let checked_declarations = CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
    let offer_rows = names.iter().map(|name| {
        let selector = checked_declarations.members().iter()
            .position(|source| source.member.name == *name).unwrap();
        let member = checked_declarations.declaration(selector).unwrap();
        Offer::new(member, Transport::Scalar, |host: &mut Counter, _call| {
            host.reads += 1;
            Reply::Value(Ok(Value::Int(host.reads)))
        })
    }).collect();
    Rc::new(Offers::new(checked_declarations, offer_rows, OfferLimits::default()).unwrap())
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
let mut machine = CheckedMachine::new(offers(&["write"]), None);
// Refused before any effect: nothing implements `read`.
assert!(matches!(machine.begin(&code, limits), Err(RunError::MissingMember { .. })));

machine.replace_offers(offers(&["read"]), limits).unwrap(); // idle: taken as is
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
   (`InputArity`), and the graph is proved
   ([at the call](#when-host-calls-are-checked) it is not). For a `String` or
   `Vec<U8>` spot the graph includes main's result applied to an empty input of
   that kind, which carries no code. No handler and no reader runs.
2. The reader is called exactly once with the spot's `InputDescriptor`: `Text`,
   `Bytes` or `Other`. Core performs no I/O.
3. The complete gate of `run_with_input` proves the actual value against the
   current source and offers, then commits the run.

A last line that takes no input runs as `run` (or `begin`); the reader is never
called. A withdrawal of the line by the reader is seen in step 3; a line that the
reader checks gives this run nothing. A refusal is `AcquireError::Refused(RunError)` and a reader failure is
`AcquireError::Reader(E)`; either leaves the machine, any owed call, module
inits and the Host untouched. Input the reader consumed is not rolled back.

A caller that holds its input in memory asks `Executable::input_descriptor` for
the same descriptor without a machine, then calls `begin_with_input`. It
describes; it admits nothing. It cannot know of a machine that ran a later line
which fixes a type that this line left open; the reader gets the fixed type
there.

~~~text
Executable::input_descriptor(&self, RunLimits) -> Result<Option<InputDescriptor>, RunError>
~~~

### Admitted

`begin` proves the run again on every start. A host that starts the same
program many times makes the proof once with `Executable::admit` and starts
each run from the value it gets:

~~~text
Executable::admit(&self, &Rc<Offers<'p, H, R>>, RunLimits) -> Result<Admitted<'p, H, R>, RunError>
Admitted::start(&self, fuel: Option<u64>, RunLimits) -> Result<CheckedMachine<'p, H, R>, RunError>
~~~

`admit` refuses with the error `begin` gives on a new machine with the same
offers, and its proof is the one `begin` makes: a run with no input, also for a
program whose last line takes an input. `start` makes a new machine with those
offers and the run begun, so the proof holds by construction and no check of the
machine or its offers is needed: the machines of one value share no globals,
module initializers, owed calls or faults. A start pays a fresh meter for what it
does, which is a check that the producer has published and withdrawn nothing
since the admission; `start` refuses with `StaleContext` if it has, and with
`LimitExceeded` if the limits are too small for the check. A script's own
producer publishes once; the check for a newer source concerns session lines.
`begin` of the same code still runs it while the session has the line.

A run with an input is proved each time, by `begin_with_input` on a machine from
`CheckedMachine::new`: the value is part of what the trace reads, since it enters
a callback over the items of a sequence only for the items that exist. The pure gate
of [delayed input](#delayed-input) is an early refusal only.

The tables of the program are shared and writable. A native engine that writes
them through `external_program` after `admit` makes a change the proof does not
cover, and no start proves it again. [`examples/custom_host_checked.rs`](../examples/custom_host_checked.rs)
runs one script through `begin` and twice from one admitted value.

### next_stop

`next_stop` steps from the current state. On a Host request it finds the
handler admitted for that declaration. It keeps the emitted `Request`,
the handler and a fresh `CallId` until the call is answered. Meanwhile,
`next_stop` reports the same `Request` again without stepping. If no run
has begun or the run has ended, it returns `InvalidCall`. A request without
an admitted handler would give `InvalidContract`. Admission traces every
call and finds a handler or refuses the run as `Incomplete`. At the call,
`next_stop` reports the request and `dispatch` finds the handler.

### dispatch

`dispatch` checks, without side effects: a call is owed (`InvalidCall`), it was
not dispatched yet (`AlreadyDispatched`), and each generic Scalar transport fits
the actual arguments (`UnsupportedTransport`). At the call it first finds the
call's offer. It then marks the call dispatched and invokes the call's original handler exactly once. A repeat, even after a
handler panic, cannot run it twice. The result is `Dispatched<R>`: the handler's
own `R`, unchecked, and the call's `CallId`.

The handler receives a `HostCall` with the declaration, its selector, the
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
4. When the value carries a function, admission traces its graph against
   the current offers. The same `Incomplete` refusal applies. The run keeps
   the handlers found for the new calls. At the call this step is left out.

The preflight reads the machine through shared borrows, so every refusal leaves
the waiting call, the owed call, the offers and fuel intact, and the same call
can be answered again. `answer` then delivers the value and stops. `reply`
also reserves the next step's handler lookup before it delivers, then runs on
to the next `Request` or `Done`. An accepted reply is never rolled back: a
refusal from a later `next_stop` leaves it delivered.

### replace_offers

Between runs, the machine accepts new offers immediately. The next `begin`
checks them. An ended run with its terminal result still queued counts as
between runs. Replacement leaves the result queued and needs no new proof.
In that same state, `withdraw` still returns `RunPaused` until `next_stop`
consumes the terminal result.

A run is paused from `begin` until it ends, even when no call is owed and no
stop is queued. Before changing any state, the machine checks the paused
run against the new offers ([at the call](#when-host-calls-are-checked) it does
not). It revisits the graph traced from the run's entries, input and every accepted reply that carried a callback. The same
`Incomplete` refusal applies. On success the epoch advances and subsequent
requests and reply code use the new offers. A call already owed keeps
its `CallId` and original handler until it retires, even if dispatch has
yet to happen. A refusal leaves the machine, owed call, offers and epoch
unchanged.

The re-proof covers everything the run could reach, not only what lies after
the current position. A replacement that drops a member the run used only
earlier is therefore refused while the run is paused.

### abandon

`abandon` ends the run in progress without invoking the Host or undoing any
effect. The owed call, dispatched or not, is dropped: its `CallId` is stale, and
a late `reply`, `answer` or `dispatch` is `InvalidCall`. The machine is no
longer paused, so `withdraw` is accepted. Nothing else changes: globals, module
inits, lines, charges, the offers and the installed code stay. It returns true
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
  `replace_offers` already accepts a replacement without re-proof while that
  terminal result is queued.

An admission refusal of `begin` or `run` does not withdraw the refused line
from its `CheckedSession`. The line stays published, so the next admitted run
selects a catalog that includes it and runs its module initialization. A
caller that wants to drop the line withdraws it with `CheckedSession::withdraw`
only, while it is still the session's last accepted line. The machine never
joined the line, so there is nothing to apply to the machine.

If a new source revision appears during a pause, replies and changes to
the offers still use the catalog in effect when admission succeeded.

Sources: [`CheckedMachine::next_stop`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::dispatch`](../driver/admit/src/admit/runtime.rs),
[`HostCall`](../driver/host-contract/src/offers.rs),
[`CheckedMachine::preflight`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::answer`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::reply`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::run`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::replace_offers`](../driver/admit/src/admit/runtime.rs),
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

`strict` and `compile_budget` apply to future lines and queries. Accepted
lines keep their checks. The session checks declarations using only the
declarations, files and `Limits`. Intrinsic comparisons depend only on
those checked declarations. Changing either option leaves the cache intact.
A subsequent line gives the same result and charges as in a session built
with the new option. The operation that builds the cache still pays for it
(see [Limits](#limits)).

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
is `Send`. Machines, values, handlers and offers stay with their owner.
Import constructs fresh local allocations:

~~~text
CheckedMachine::import(packet, destination_offers, fuel, TransferLimits)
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
checked source products and proves retained code against the destination
host's offers. The original handlers stay on the source thread. Values, captures,
constants and nominal witnesses preserve shared allocations and distinct equal
allocations. Nominal records, callables, Meaning and Packed values retain their
checked catalog and compiler metadata. Actual resources refuse `Affinity`,
including nested ones. Non-finite floats, non-canonical Big integers (values
that belong in the small integer representation), and malformed creation
generation/revision counters refuse `InvalidPacket`. There is no public raw
Value, Program or byte-to-packet constructor.

`begin_root` proves the retained result against the machine's current offers
before changing its run. A callable accepts exactly its zero or one remaining
spot; data accepts no input and returns directly. Covered pending module
initializers run once before a callable, then the existing VM call machinery
enters that callable. Source main is never replayed. `next_stop`, `dispatch`,
`answer`, `reply` and `replace_offers` during a pause drive and re-prove the same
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
allocation requests, including reallocations. The import measurement excludes
the cost of building the offers. The import charges below give the minimum
successful allocation allowance, found by an exact/one-less binary boundary
search. Packet bytes
are the structured content counter; this private Rust packet has no
serialized wire length.

| Program | Packet bytes | Export allocation charge | Import allocation charge |
| --- | ---: | ---: | ---: |
| Captured Text closure | 5,155,709 | 144,881,434 | 170,742,419 |
| Integer identity | 5,150,813 | 144,006,757 | 145,593,868 |
| Standard `wc.fipe` | 6,193,848 | 166,207,110 | 373,473,965 |
| Prelude map/filter/sort | 5,178,070 | 164,260,654 | 252,801,091 |

## Call identity

A `CallId` identifies the issuing machine, the run, the request within
that run and the epoch of the offers. Two ids are equal only when all four
match, and the machine part compares by owner identity, so an id with equal
numbers from another machine is still foreign. The fields are public only
because `fipe-admit`, another crate, issues the ids. They are hidden from the
documentation and a field may change in any release. Supported code obtains a
`CallId` only from an issued call.

- Each request gets a fresh id; a finished call's id is never current again.
- Each `begin` starts a new run. The epoch advances when the new run uses
  different offers or a paused run accepts `replace_offers`.
- An id issued before a replacement stays current for its own call; it does not
  move to the new epoch.

Sources: [`CallId`](../driver/host-contract/src/offers.rs),
[`CheckedMachine::current`](../driver/admit/src/admit/runtime.rs),
[`CheckedMachine::enter`](../driver/admit/src/admit/runtime.rs).

## Limits

Admission work is counted in logical units on a meter, separately from VM fuel.
Each attempt gets a fresh meter: every `CheckedSession` line, reply or
withdrawal, every `Offers::new`, and every `CheckedMachine` call that takes
`RunLimits`. `run_with_input_from` and `begin_with_input_from` pay a meter for
the gate before the read and a fresh one for the gate after it.
`CheckedMachine::withdraw` takes none: it validates its ticket in
constant work and then does the ordinary `Machine::withdraw` work.

A start, a reply that holds a function, new offers for a paused run, an export
and an import are each proved with the calls of a recursion joined. If that
refuses, for any reason, the whole operation is made once more with each call
traced apart, and it succeeds if this does. The limits hold for each of the two,
so a refused operation does up to twice the work. The charges are those of the
one that counts, as if the other had not been made. The refusal shown is that of
the second, unless it ends at a limit and the first does not; then it is that of
the first.

A run that started can still be refused at a reply that holds a function, as only
such a reply is proved again.

A run that started by the joined trace may keep more members than the calls
traced apart reach, and each later step and reply pays a little work for each. A
host whose limits are the exact charge of 0.2.7 therefore gives a little more,
or a reply can be refused.

| `RunLimits` field | Default | Counts |
| --- | --- | --- |
| `nodes` | 1,000,000 | graph and copy nodes |
| `edges` | 4,000,000 | graph edges and associations between calls and handlers |
| `members` | 65,536 | member comparisons |
| `work` | 100,000,000 | all logical work, including each node, edge and member |

`ProducerLimits` and `OfferLimits` are the same type with the same defaults.
`CheckedDeclarations` has its own `Limits`. Bounds are inclusive. The meter
reserves each charge before work begins. Exceeding a bound gives
`LimitExceeded { bound }` and the entry's usual refusal guarantees. Every entry
charges before its first mutation, and `begin`'s proof already pays at least
each later step's handler lookup, so a run that `begin` admitted does not exceed
the same limits while stepping. At the call, `dispatch` pays the lookup of a
member's first call on its own meter and can give `LimitExceeded`; the call then
waits for a `dispatch` with a larger limit.

A `CheckedSession` checks its declarations once per file set. The line,
reply or withdrawal that builds the cache pays for the whole check on its
own meter, with the same refusal at its limit as without caching. On
commit the session keeps the checked declarations and the results of
intrinsic comparisons against them. It never caches errors. A later
operation with equal declarations, files and `Limits` reuses those results
and pays only for its own work. A changed file set requires a fresh check
at full cost. A refusal leaves the session and cache unchanged.

Reuse can only reduce charges. A limit that refuses an operation on a cache
hit also refuses it on a rebuild. Comparing the cache key is free because
the session paid for the declarations at creation and the files on receipt.

`Offers::new` charges `OfferLimits` for comparing each offer's contract
just as dispatch does. This costs much more than the node, edge and member
for the offer itself. A single offer for `good: Small -> U8`, with
`Small: Integer where self < 10`, needs about 1,700 nodes and 20,000 work.
Too small a limit gives `LimitExceeded`, never `InvalidOffer`.

These are logical quotas. They do not bound CPU time, heap, stack depth or
latency.

Sources: [`RunLimits`](../base/src/meter.rs),
[`RunMeter::reserve`](../base/src/meter.rs),
[`CheckedSession::line`](../driver/admit/src/admit/producer.rs),
[`lookup`](../driver/admit/src/admit/runtime.rs).

## Known limits

A proof refuses the programs below on every checked route: `fipe run`, the
REPL, the debug adapter, and checked scripts and `CheckedSession`s in an
embedding. The refusal comes before any effect: no host call runs, so nothing
is written. The ordinary `Machine` runs them, and an embedding can run them on
a machine set to [`at_call()`](#when-host-calls-are-checked), which starts a
run without the proof and gives up what that section lists.

**The trace does not end within the default limits**, and the refusal is
`LimitExceeded { bound: Nodes }`. In each program every pass finds one more
function or list, made at the same place from those of the pass before.

- `json.parse` and `json.stringify` from `std.codec.json`, and so `decode` and
  `encode`, which call them:

  ```fipe
  use std.codec.json
  limits = json.ParseLimits 4096 32 1024 1000000
  json.parse limits "[1]" | { Ok _ => 1, Err _ => 0 }
  ```

- A recursion that gives back a function composed with its own result:

  ```fipe
  compose = f g => { x => f (g x) }
  c0: Integer -> Integer = n => n + 1
  chain: Integer -> (Integer -> Integer) = k => if k == 0 { c0 } else { compose c0 (chain (k - 1)) }
  chain 2 5
  ```

- A `fold` whose result is a function made from the one before:

  ```fipe
  compose = f g => { x => f (g x) }
  all: Integer -> Integer = [(x => x + 1), (x => x * 2)] | fold (x => x) (acc f => compose f acc)
  all 5
  ```

- A recursion that gives back what `map` makes of its own result:

  ```fipe
  up: Integer -> Vec<Integer> = n => if n < 1 { [1] } else { (up (n - 1)) | map (x => x + 1) }
  up 3 | sum
  ```

**The trace does not follow a call**, and the refusal is `Incomplete`.

- A list of functions made with `++`:

  ```fipe
  more: Vec<Integer -> Integer> -> Vec<Integer -> Integer> = l => l ++ [(x => x + 1)]
  more [] | map (f => f 1) | sum
  ```

- A recursion that makes its next record from the fields of the last one, when
  one of them is a function. A helper or a method that makes the record does not
  change this. It runs when a pattern takes the fields out, as in
  `h | { H { f, v } => b (n - 1) (H f (v + 1)) }`:

  ```fipe
  type H { f: Integer -> Integer, v: Integer }
  b: Integer -> H -> Integer = n h => if n < 1 { h.f h.v } else { b (n - 1) (H h.f (h.v + 1)) }
  b 3 (H (x => x) 0)
  ```

- Steps that hand a value to the function that makes the next step, one inside
  the other, such as those of a parser. One such step runs, and so do several in
  the REPL when earlier lines made the steps:

  ```fipe
  type S { run: Integer -> Integer }
  bind: S -> (Integer -> S) -> S = m f => S (s => (f (m.run s)).run s)
  get: S = S (s => s)
  put: Integer -> S = v => S (s => v)
  (bind get (n => bind get (m => put (m + n)))).run 1
  ```

- A function without a written type that calls a member of a field. With
  `more: P -> Vec<Integer>` it runs:

  ```fipe
  type P { xs: Vec<Integer> }
  more = p => p.xs | map (n => n + 1)
  more (P [1, 2, 3]) | sum
  ```

**The proof cannot type a kept value**, and the refusal is `ValueProof`. This is
so in a script that folds over a kept list of functions without written types:

```fipe
relay = callback => callback
choices = [relay, relay]
all: Integer -> Integer = choices | fold (x => x) (acc f => f acc)
all 5
```

**The run is asked for an offer it does not use**, and the refusal is
`MissingMember`. Here `call` only ever gets `id`, and `net.a` only goes to
`skip`, which does not call it. The trace with the rounds of `b` joined also
reads `call net.a`, and the trace of each round apart does not end, as each
round makes a function. With `h k f g` in the last line of `b` the run starts
without the offer:

```fipe
use net
call: (Integer -> Integer) -> Integer = g => g 1
skip: (Integer -> Integer) -> Integer = g => 0
id: Integer -> Integer = n => n
b: Integer -> ((Integer -> Integer) -> Integer) -> (Integer -> Integer) -> ((Integer -> Integer) -> Integer) -> (Integer -> Integer) -> Integer =
  n f g h k => if n == 0 { f g } else { b (n - 1) h (x => k x) f (x => g x) }
b 2 call id skip net.a
```

A fix for the JSON codec is tracked for a later release; until then it runs on
the ordinary `Machine` or at the call. The checked qualification transform from
stdin to stdout uses `std.path` only.
[tests/admission_known_limits.rs](../tests/admission_known_limits.rs) pins the
JSON calls, the chain and a fold.

## Errors

`RunError` refusals come before effects, except at the call, where a later call
can be refused after earlier ones were served. A runtime failure after admission is a
`vm::Fault` inside `Outcome::Done`, never a `RunError`.

| `RunError` | Meaning |
| --- | --- |
| `MissingProducer`, `StaleContext`, `InvalidReference`, `InvalidContract` | The code or the machine's state does not authenticate. |
| `InputArity { spots }`, `InputMismatch`, `InvalidInputReference` | The supplied input is refused. |
| `ValueProof { at }` | Admission cannot validate an internal value, type or provenance proof; this does not identify a bad launch input. The original locator is retained, including when it has no source location. |
| `MissingMember`, `IncompatibleDeclaration`, `UnsupportedTransport` | A reached Host member is absent, its contract differs, or its transport cannot carry the call. |
| `MissingIntrinsic`, `IncompatibleIntrinsic` | A reached intrinsic is absent from, or differs from, the session's catalog. |
| `Incomplete { at }` | The run reaches a walk the graph does not model, so not every reached call is proved. |
| `InvalidOffer { selector }`, `DuplicateOffer { selector }` | `Offers::new` requires an external host declaration with the same member and contract at the offer's selector. Each selector may occur only once. |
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
inside used modules and the prelude. Several open spots give an admission
refusal with `error[ADM010] admission.input-arity`. Reader and output
refusals keep the located `Host` Fault at the last line.


`PrepareError` is the source side's refusal:

| `PrepareError` | Meaning |
| --- | --- |
| `InvalidDeclarations(Error)` | `CheckedSession::new` refused the declarations. |
| `InvalidState` | The session is in the wrong state for the call, for example `CheckedSession::reply` with no file request owed or with a non-file reply. |
| `InvalidTicket` | `CheckedSession::withdraw` with a ticket from another session or for a line that is not its last published one; `CheckedSession::go_back` to a checkpoint of another session. |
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
- **Handler behavior.** Admission proves that an offer exists, matches the
  declared contract and can carry the call. It cannot guarantee the handler
  will return correct data or succeed. The handler checks grants per call. A
  handler that refuses returns `Reply::Value(Err(..))`, which is a runtime
  Fault at that call.
- **Rollback.** Effects of accepted dispatches and replies are not undone by a
  later refusal or Fault.
- **Consumed input.** A delayed-input entry refused after its read, or whose
  reader fails, does not restore the input the reader consumed.
- **Other routes.** Standard's `HostRun::run` and thus `fipe run` use this path.
  `HostRun::run_trusted` keeps the legacy one. FFI providers can build offers
  for checked dispatch with `Provider::bind`. The C/Rust provider proof
  exercises this path. The REPL and the debug adapter also use this path
  ([client/repl-core/README.md](../client/repl-core/README.md),
  [language-support/dap/README.md](../language-support/dap/README.md)). The native and LLVM backends
  do not use this path yet.
