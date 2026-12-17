# Checking and the intermediate form

[Checking](../spec/07-checks.md) precedes every program effect.

~~~text
check::check(module, declarations, files, options)
    -> Result<hir::Unit, Vec<check::Error>>
check::Options { strict: bool, compile_budget: u64 }
check::COMPILE_BUDGET: u64
check::Error::Compile { origin: resolve::Origin, span,
                        what: check::Evaluated, reason: value::Reason }
check::Evaluated = Entry { limit: String, value: Option<String> }
                 | Literal { meaning: String } | Demand
                 | Sequence { meaning: String }
check::Settled { check: typed::Check, value: String }
~~~

Every reason reads in words through `Display`: `resolve::Reason`,
`infer::Reason`, `decl::Reason` and `decl::SpotProblem`. A duplicate
says what is duplicated; where the first stands is the renderer's, from
its span. `Evaluated::describe(reason)` words a compile-time refutation
or Fault: "refuted entry against Even: 3".

Supplied claim member types are validated when declarations load. Inference
reports private fields with `PrivateField { field }`; a `Conversion` reason
keeps `source: Option<Type>` beside its target and candidates, distinguishing
an unknown source or target from a known source with no matching candidate.
`TypeDepth` reports an inferred type deeper than `parse::MAX_NESTING`;
substitution unification exposes this as `types::Mismatch::DepthLimit`.

The inputs are parsed modules and loaded declarations, as for resolution
and inference. The file-loading request loop belongs to `Session`.
Resolution, inference, limits and coverage precede lowering. An error
carries its stage and, for a file module, its stem. No unit accompanies an
error. A module or file module with error nodes ([parser](02-parser.md))
is refused: its syntax errors come first, then the diagnostics of the
rest of it. `resolve` and `infer` remain public; only `check` gives a unit.
Lowering cannot fail: checking has already recorded every choice.

## Contextual execution

`check::check_context(context, declarations, files, options)` checks an executable
fragment without reopening its original file as a different module. It returns
`Result<ContextUnit, ContextError>`. Core performs no source loading or I/O.

- `Context::File { stem, fragment }` takes a standalone parsed fragment and an
  original canonical owner supplied unchanged in `files`. The fragment sees the
  owner's final bindings, imports and private declarations. Its own bindings and
  imports take precedence and remain separate from the owner's exports and import
  graph. Original declarations retain `Origin::File(stem)` nominal identity;
  fragment-local declarations retain `Origin::This`. Private access is restricted
  to that owner and does not propagate into independently checked helper modules.
- `Context::Entry { module, fragment_start, home }` takes the parsed original entry
  text followed by a physical blank barrier and the fragment text. `fragment_start`
  is the fragment's UTF-8 byte offset and must not cross a top-level entry. Earlier
  bindings execute as setup; earlier standalone main expressions do not execute.
  Original positions and `This` type identity remain unchanged. The caller owns
  the real text and exact boundary; Core does not construct synthetic bindings.

`ContextUnit.unit` is normal backend input. `ContextUnit.origins` maps each runtime
`Fault.namespace` index to its exact `resolve::Origin`; use it instead of matching
namespace display labels. In particular `This` and a real `File("main")` can both
have the display label `main`. Every invocation owns a fresh file cache and emits
normal module initialization once per original module instance, even if the
fragment is constant. The caller supplies fresh VM and Host state for isolation.

`ContextError::MissingOwner(stem)` (`CHK010`) and `Boundary` (`CHK011`)
report invalid context requests without invented source spans.
`Diagnostics(Vec<check::Error>)` carries normal located errors.
`ContextError::entry()` and `kind()` describe the request problem or the
first diagnostic. Both return `None` for an empty list. When printing a
list, locate each diagnostic in its own source and keep its own entry.
Runtime and compile budgets retain their normal meanings. They do
not limit the time spent parsing, inferring types or waiting for I/O.

For file contexts, a `This` span belongs to the standalone fragment; a `File(stem)`
span belongs to the unchanged supplied source. For entry contexts, `This` spans
use the combined real source; the caller maps the fragment suffix through its
original text mapping. Documentation fence extraction and mapping through
`documentation::Text` belong to the explicit tool, not this checker API. Ordinary
checking, formatting and documentation rendering never execute documentation.

### Compile diagnostic migration

`check::Error::Compile` now includes `origin: resolve::Origin`. Add that field when
constructing diagnostics and accept it (or use `..`) in exhaustive patterns. Always
interpret `span` in the named source; byte offsets from different sources cannot
be compared. A fault in an imported helper keeps that helper's origin and fault
span rather than being placed in the caller's text. Existing `check`, `check_at`
and Session entry points retain their signatures.

## Queries

~~~text
resolve::resolve_partial(module, declarations, files)
    -> (resolve::Resolved, Vec<resolve::Error>)
Resolved::expr | pattern | ty (id) -> Option<&Target>
Resolved::site(&self, target: &Target) -> Option<token::Span>
Resolved::uses(&self, target: &Target) -> impl Iterator<Item = ast::Node>
Resolved::exports: Vec<resolve::Export>
Resolved::imports: Vec<resolve::Import { root, module, module_span,
                                         module_spans, name_span, alias_span,
                                         targets }>
infer::infer_partial(module, resolved, declarations, files)
    -> (typed::Typed, Vec<infer::Error>)
Typed::expr(id) -> Option<&types::Type>; binding(id) -> Option<&Scheme>
Typed::bound: BTreeMap<(start, end), typed::Bound>
decl::Namespace::value(name) -> Option<&Declared>; Kind::Function { spots }
~~~

The partial forms keep what each stage learned beside its errors, over a
partial module too: a name that failed has no target, a binding that
typed keeps its scheme when another failed, and an error node takes part
in neither. `site` is where a target of this module is defined: a
binding's pattern name, or a declared item's name, the later of two; a
target of another origin is answered by that module's resolution. `uses`
lists every node naming a target, itself or as the head of a member
chain or type member. `imports` gives each name of a `use` item whose
module resolved, in source order: the module, its segment's span, and
for `use m.name` the name's span and what it imports in each namespace
it is exported in. `Type` and `Scheme` display in the spec's type
syntax. A checked call's `Bound`, keyed by its span, gives its spots'
declaration sites and types, its supplies with the spot each fills, its
defaults and its open spots; a host or prelude function's labeled spots,
with their types and defaults, are its `Declared` kind's `spots`, and a
Bool spot is a flag.

## The compile phase

After lowering, the checker runs pure code on the machine
([MIR](08-mir.md)), each evaluation a node of the unit lowered alone as
the main of a program, on a fresh
`vm::Machine::new(Some(compile_budget))`: the budget is an allowance per
evaluation, counted in the checker's own steps, which are this machine's
units ([MIR](08-mir.md) §Running), and part of the checked unit.
`Options::default()` takes `COMPILE_BUDGET`, 2^20. In order:

1. Each literal whose reader runs, a program's `literal` or a prelude
   reader whose value is not finite, and each read or number cast of a
   written literal by the prelude's reader. A Fault is `Error::Compile`
   with `Evaluated::Literal`; a generic body's reader, which needs its
   caller's witness, runs when the literal does.
2. Each bracket of exact elements handed to a program's `sequence`. A
   Fault is `Error::Compile` with `Evaluated::Sequence`; a bracket of
   other elements runs its `sequence` when it is evaluated.
3. Each `Compile (value)` and each value a binding's place demands with
   `Compile & T`. A Fault, or the budget's end, is `Error::Compile` with
   `Evaluated::Demand`: a demanded value that cannot be ready is a check
   error. The value is exact from then on: the expression and its
   binding know it, so a later line reads it as exact.
4. Each plan entry with the reason `CompileTimeEvaluation`: its value,
   then its test on that value.
   - Proved: the entry leaves the plan and the open checks; a session's
     report lists it among `settled` with its value, and its `Enter`
     node keeps only the value, so no `Compile` entry reaches a body.
   - Refuted, or a Fault while computing the value or running the test:
     `Error::Compile` at the entry's place. `Evaluated::Entry` names the
     limit and the value tested, when computing it did not Fault;
     `reason` is the Fault, `Failed` for a refutation. A refuted entry
     inside the evaluated code is reported against its own limit, a
     refuted divisor as `DivideByZero`.
   - The budget runs out: the entry stays open with the reason
     `CompileBudget`, "compile budget exhausted", and is tested when it
     runs; a test written `Compile (test)` is then a check error.
   - A value that reads a local slot, a parameter, a witness its caller
     supplies or a part a destructuring line stores is not evaluated
     alone; its entry stays open with its reason.

A value with no closure and no witness becomes `hir::Constant` data in
`Tables.prepared`, by node index; the compiler lowers a prepared node as
that constant. Strict mode refuses only the entries the phase leaves
open. Purity was checked before, so an evaluation that reaches a host
declaration is a crate defect and panics.

## Units

A unit contains indexed tables of meanings, definitions, limit tests and
used modules, its main lines and its plan of open entries. Modules run in
dependency order, following the order of their first `use`. Every expression
keeps its source span and `hir::Type`; meanings are indices, never names to
resolve. A backend needs neither syntax, resolved names nor the typed tree.

The unit declares the main's free meaning parameters, such as the element
meaning of `[]` or `Nothing`. These unconstrained parameters never supply
a hidden meaning a body needs, so running the main needs no argument for
them. No default element meaning is invented.

A generic definition has one body. A member with no receiver to inspect,
such as `Self.literal`, `Self.read` or `Self.zero`, takes a hidden meaning
parameter; other generic members dispatch on the value's tag. A definition
reference supplies those hidden parameters. `Local` and `Capture` references
supply them in the same way, including when a function is passed without
being called. A function body declares its hidden parameters. Supplying
meanings preserves the closure's captured environment; it never rebuilds
that environment from the caller's slots. A nongeneric reference or a
lambda-bound name supplies no hidden meanings.
A definition records the value slot holding its closure, so indexed
references retain the environment created by its binding.

Each call owns its instantiated defaults, keyed by call and spot; a default
may read the spots filled before it and module-level names, never an
enclosing function's locals. This does not duplicate a
generalized function's body or introduce a default thunk. Exact constants
and literals share the same indexed node across calls.

The unit also holds indexed member-dispatch row sets. A row records its
receiver tag, the receiver spot when there is one, an overload argument
meaning when needed, and a definition
index, supplied or host declaration index, or a derived operation (`eq`,
`cmp`, `show`, `default`) over the type table. `Dispatch` references its
row set by index; a known head references its definition directly. A row
may instead target a field index in its receiver layout: the dot reads a
field first, else a member. A known record head uses `Field` directly.
`Derived { kind, ty }` directly references a derived operation at a known
head and is called like any other callable. A unit that packs a value
records, for its tag, the rows of each member limit of the packed type,
since a later line reaches the value through the packed type alone.

## Nodes

| Node | Recorded decision |
| --- | --- |
| Literal | written form, meaning, and its literal member |
| Local, Capture | value slot and hidden meanings |
| Definition | definition index and hidden meanings |
| Declared | supplied or host namespace and declaration index |
| Construct | meaning, constructor, fields in declaration order |
| Constructor | callable constructor and physical field index per spot |
| Ordering | checked comparison result and accepted constructor indices |
| Field | receiver and field index |
| Tuple, Array | ordered parts |
| Dispatch | member selected by a value tag or a supplied hidden meaning |
| Call | callee; owned value slots; supplies in source order with spots; defaults and open spots in parameter order |
| Function | hidden parameters, captures and ordered arms, with patterns, guards and bodies |
| If, Block, Bind, With | their checked parts |
| Lift | good-side binding, value and remaining body |
| Marked | selected side, left, stage and rebuild: direct, wrap or discard |
| Or, And | fixed Bool, same-family or payload mode |
| Cast | closed cast-table row, both meanings and selected reader or show operation |
| Pack | value's meaning as tag |
| Enter | shared entry index, component path and checked value |
| Repeat | array length and the default operation for each element |
| Timing | compile or initialization demand and operand |

A bracket at a place whose type claims `Sequence` by a program's member
is a `Call` of that member, its one spot the `Array`; at the prelude's
`Vec`, `Deque` or an array it is the `Array` itself.

Patterns are `Any`, `Slot`, `Literal`, `Constructor`, `Record`, `Side`,
`Gate` with its tests, `Tag`, `List` and `Tuple`. A pipe stage remains a node
so a debugger can step by stage: a stage that calls lists the piped value,
cast to its spot, among its supplies and is typed as its result; a stage
that is a function value keeps its function type and the pipe is a
`Call` of it, the piped value its one spot.
The plan retains the phase, reason and frequency of each open test.
Everything a tool shows of a run is read from the tables: each node's
span in the source `namespace` names; a pipe's mark from its kind
(`Pipe`, `Marked` with its side, `Or`, `And`); an arm's span and its
patterns' spans; a slot's name (`Slot.name`: the namespace and span the
source binds it to, `None` for a slot the checker made for a call's
spot, a selector's input or a piped value), which a body's local
reaches by `mir::Local.slot` and a closure's capture by the function
node's `captures`; and constructor and field labels in `Tables.meanings`.
`value::structural::show` renders any value with those labels.

A session unit holds its current line and indexes tables the session keeps.
`Unit::tables()` reads those shared tables, including `session_meanings`;
an unfixed meaning slot reads as `None`.
Earlier values are evaluation's responsibility. A weak monomorphic type
uses a session-owned meaning slot, distinct from a definition's bound
parameter. Its state is readable and may be unfixed; a later checked line
fills it, and prior units see that meaning without being lowered again.
A file unit has no session meaning slots. `:ir` displays a checked
line in words on both REPL builds, without internal byte offsets.

A literal pattern retains its prepared literal and its meaning's selected
`eq` callable, including the receiver spot. Preparation uses `Literal`;
comparison requires `Eq`, as it does for the equality operator.

`Convert` is a callable adapter around the selected conversion. It records
whether to return directly, wrap in `Ok`, Fault on `Err`, or perform a
bounded numeric check, and retains the parameter and target predicates.
Gate predicates compose indexed tests with conjunction, disjunction and
complement; each generic test reference carries its meaning arguments.

Record defaults carry indexed constructor calls, including private fields;
field defaults read the owning call's earlier slots. A written `Default`
member is selected directly. Array defaults retain a repeated element
operation and their checked length. No backend looks up a field default.
An entry's component path distinguishes record fields, tuple parts,
container elements and outcome payloads. `Enter` indexes `Tables.entries`,
so an older session definition keeps its entry identities in later units.

A sum's unknown constructor uses a `CaseField` entry projection: visit
that field only for the indexed constructor. Nested `Lift` bodies retain
the type of the remaining sequence, including any later lift.
An open check records its producing expression separately from its
reported place, so a field default is tested on its value. Instantiated
default expressions retain their own indexed entries.
Retracting a session line also removes the dispatch choices learned from
that line. Table identities remain allocated; surviving units keep their
indices.

## Offline analysis snapshots

The development API `fipe::analysis::analyze` accepts an already parsed main
module, admitted `Declarations`, supplied file modules, a `Sources` catalog and
`analysis::Options`. It performs no file/provider I/O and does not execute Host
calls. The returned `Snapshot` contains partial `Resolved` and `Typed` stages
plus structured diagnostics; invalid source does not issue an executable unit.
This API is a development addition, not part of the published dev.2 API.

`SourceId` is a `usize` index into the caller's exact UTF-8 text slice.
`Sources::origins` maps File/Host/Commands/Prelude origins onto those indices;
`current` identifies This, and `current_file` maps an import cycle back to the
current document. Modules and texts must represent the same source snapshot.
Locations are raw byte spans, including unchanged CRLF offsets and real
zero-width EOF spans. Each related location has its own source, span and message.
Paths, URI/UTF16 conversion and revision identities belong to the caller.

Each diagnostic carries a catalogue entry. Read `diagnostic.entry.code`
for the dotted code and `diagnostic.entry.id` for the stable ID. For example,
a type mismatch has code `type.mismatch` and ID `TYP004`. Both identify the
cause independently of message wording.

Severity is Error, Warning, Information or Hint. The checker emits only the
first two. Syntax errors use `syntax.*` (lexical causes `lex.*`), resolution
uses `resolve.*`, typing uses `type.*` and compile evaluation uses `check.*`.
Documentation warnings use `doc.*` and ambiguous calls use
`warning.ambiguous-call`. File wrappers preserve the inner entry and actual
file location, with the reaching import as related information.

`Options::checking` preserves the normal strict/compile-budget policy. Optional
`Limits` cap individual/total source bytes and source count before analysis;
None defaults preserve existing admission. These are input bounds, not a total
inference-work bound, cancellation facility or latency guarantee. The caller
must check untrusted byte limits before lexing if it also needs to bound its
own parsing allocations. There is no diagnostic truncation.

`InputError` implements `Display` and `core::error::Error`. Use `entry()` for
the catalogue entry, `kind()` for its kind and `diagnostic()` to print the
label and detail. A source map error has code `analysis.input`. The three
limits use `analysis.source-limit`, `analysis.total-limit` and
`analysis.source-count-limit`. The total must fit in `usize` even without
a configured limit. Report an input error for the current revision and
keep any older snapshot under its original revision.
Session analysis, navigation/completion and owned runtime fault traces remain
separate APIs/work; this snapshot exposes no Unsupported placeholders for them.

Core snapshots retain every individual file diagnostic and code. The LSP
presents one summary per broken used file: its first record supplies the
primary code/severity, and every actual grouped error is preserved with its
own source location/message in related information. This grouping changes
presentation only; library consumers retain the full per-record vector.

The std Host's `Graph` retains actual paths/text/parsed modules through its
existing loader. Its independent `with_imports` overlay uses
`resolve::imported_modules_after(fragment, prior)` to discover fragment imports
after the owner's final private lexical value definitions. The helper shares
ordinary lexical import scanning and pattern binding traversal, including
nonmodule shadows; it performs no source I/O or export widening.

`Graph::with_imports` interprets the spans of import refusals in the
owner's text. When the fragment uses separate offsets, pass
`Graph::with_mapped_imports` a mapping from each fragment import span
to a byte range in the original owner. `Ok(None)` means an import lacks
a mapping or the mapped range is outside the file or splits a UTF-8
character. Owner resolution errors and imports discovered in other
files retain their original locations.
