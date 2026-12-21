# Embedding, modules and backends

A host embeds Fipe by providing declarations, environment, an optional
budget and input/output. No editor, OS or transport is prescribed. H1 in
[open decisions](11-open.md) holds what conformance still needs. The
[layer ownership guide](../architecture.md) separates Core and Embed from
application Hosts and the optional Standard implementation.

## Compilation units

A compilation unit is one complete line, or a module file with its resolved
imports. A file is a module named by its stem. A host may register declaration modules
with dotted names, such as `text.open`; these form nested host namespaces.
The host resolves file modules and loads sources before
evaluation. It supplies each module's identity, its stem in this draft:
one identity is one module within a run and a session.
A type declared in that file keeps its module and declaration name: `Point`
in `geometry` is `geometry.Point`, shared by every function returning it.
Repeated imports and preceding session lines do not change that identity;
the same source supplied under another stem belongs to another module.
Backend table indices are local references, not persistent type identities
or content fingerprints.

Child imports use an explicit `self.` prefix. In `feature.fipe`,
`use self.helper` selects `feature/helper.fipe`; inside that child,
`use self.detail` selects `feature/helper/detail.fipe`. Aliases, selections
and public imports compose: `pub use self.helper.[a as first,b]` exports
`first` and `b` with their original identities. `self` introduces no binding.
A directory alone is not a module, and children are not automatically exported.
A missing child is an error; it never falls back to a bare root or Host module.

Bare imports retain Host/root lookup and preceding module-alias bindings;
they do not search companion directories. The filesystem Host, LSP and DAP
map bare file roots beside their entry document, and explicit children beside
the owning file in its same-name directory. Adding a child cannot change the
meaning of an existing bare import. Explicit children can use the same name as
a Host module without selecting that Host namespace.

Core does not access the filesystem. Hosts supply child file identities as
`owner.child`, recursively, and the current owner through `check::check_at`,
`resolve::resolve_partial_at` or `analysis::Sources::current_file`. Session
file requests use these identities; anonymous Session input has no `self`
file context. A bare `use self` and leading-dot imports are invalid.

Items are collected before the executable top-level lines, the implicit
main. The whole unit checks before any effect; a source or API
that fails to resolve is a check error. A Rust driver supplies lines and
file sources through the [embedding API](../api/09-embed.md).

`use module` runs a module once per unit, where its first `use` stands:
its bindings in order, effects included; a later `use` of it only brings
names into scope. Numeric API versions are not import syntax.
A `use` path is followed through its module segments: `use text.open` binds
`open` to the submodule of `text`; `use text.open.new` imports its public
`new` declaration. Existing `use text.trim` imports `trim` when it is a
public declaration rather than a submodule. `use text` binds the parent,
so `text.open.new` names the same declaration. A module import binds its
last segment, not the module's exports. A path may have `as name`; subsequent
imports can use an earlier module alias as their root. `use text.[trim,wrap]`
binds just `trim` and `wrap`, while `pub use text.[trim as clean,wrap]` exports
`clean` and `wrap`. Public aliases preserve original value/type identity and
cannot bypass privacy. Duplicate import bindings in one namespace are errors;
a later ordinary binding retains the existing sequential shadowing rule.
Several paths may follow `use`. A session line whose unit
dispatches on a session meaning no earlier line fixed is the check error
naming it; any other line runs, and a value once computed is never
recomputed when a later line fixes the meaning. A session line whose run
Faults is withdrawn: its names, types and claims are as if it had not been
given, and its effects stand. A used module holds items and bindings
only; another top-level line in it is the check error "a used module has
no main", and a `use` that reaches its own module is the check
error "import cycle" at that `use`. What `pub` exports is
[syntax](02-syntax.md)'s §Definitions; a module exports its final bindings, a
name when its final binding is `pub`, and an exported host-callable
signature is monomorphic. `pub use module` re-exports the module binding;
`pub use module.name` re-exports that name with its original identity and
visibility. Public module chains retain their namespaces, for example
`foo.bar.baz.x`. Re-exporting a private name is a check error. There is no `mod`.

## The entry

The entry is the file or text the caller hands to a tool or to the API. The
caller names it by handing it over; the tool marks that module as the entry
and no module is the entry because of its name. `fipe run`, `fipe check`,
`fipe build` and the debugger's `program` take a file; the REPL has no entry,
each line being a session line.

`main` is an ordinary module name. A host declaration module and a file
module may be named `main`, beside an entry of any name, and each loads, runs
and faults as it would under another name. A fault line names its module by
label (`fault in main at 2:37: ...`); the entry's label is `main` too, so the
line and column are read in the text of the module that holds the fault, and
a debugger shows that module's file. In a fault line the entry is labelled
`main`, and a module named `main` prints the same label; `fipe run` prints
no file name, so the two differ only by the line and column, which are read
in the source, while the REPL and the debugger show the file. No error id
is raised for the name `main`: HST004 stays in the catalogue because an id
is permanent.

The entry may end with a function that leaves one spot open. A `String` spot
takes the input as UTF-8 text and a `Vec<U8>` spot takes its bytes. `fipe run`
and a built executable read the input from standard input; a debugger launch
takes it from its `input` field. An entry with no open spot ignores the input.
A refused input ends the run before any effect, and `fipe run` exits with
status 2:

| Input | Error |
| --- | --- |
| standard input that is not UTF-8, for a `String` spot | HST008 `host.input-utf8` |
| a spot of another type | HST006 `host.input-spot` |
| more than one open spot | ADM010 `admission.input-arity` |

A debugger launch with a spot of another type or with two open spots fails,
with the same message. A built executable with a spot of another type exits
with status 2 and the same message, and `fipe build` does not build an entry
with two open spots. `fipe check` does not fill spots, so it accepts both
entries. Otherwise `fipe run` exits 0 with a value, 1 with an `Err` or a
fault, and 2 when it could not run, as when the file cannot be read.

## Nested host namespaces

A host registers each module by its full dotted identity, for example
`Declarations::module("text.open", source)`. Every segment must be a lowercase
Fipe name, with no empty segment or surrounding whitespace. `prelude` and
`commands` are reserved root identities. Missing parents are empty namespaces;
a host may supply declarations for a parent before or after its children.

Submodules are visible namespace members. A submodule and a declared value
cannot share a name in the same parent; registration rejects either ordering
of that collision without replacing existing declarations. Replacing a valid
module preserves its children. Export privacy still applies to declarations
inside a module. A missing child or private export is a check error.

For a host supplying `text.open` and `client.open`, these names remain distinct
through checking and execution. A host call's declaration identifies its full
module, so both modules may export `new` without a wire-name collision.

```text
use text.open
text.open.new h
open.new h
```

All three lines above assume the host declares `new` and the program binds
`h`. A local value named `text` shadows that module in expressions; the dot
then accesses value members. This feature adds no `mod` item or filesystem
search convention: a file module is still supplied by its stem. Tool hosts
that load declaration files by filename may use `text.open.fipe` for the
`text.open` identity.

## Host declarations

A host declares in Fipe, with the declaration forms of
[syntax](02-syntax.md): one file per host module, named by the module, and
one for the command namespace, holding bare commands, bindings and the
types they share. A declaration is a signature with labeled spots and
defaults, an opaque type, a type, which may carry limits, or an impl; a
name or impl member with no value is implemented by the host. Each reply
is checked against the declared result's shape, then against that type's
own limit where the call returns: `pub small: Integer -> U8` answering 300
Faults `Failed` naming the entry and the value at the call. Only the
result's own limit is tested, not its parts': the elements of a `Vec<U8>`,
a record's fields and a `Maybe<U8>` payload stay untested, as do the
results of a generic declaration and of the host's `show`, `eq`, `cmp` and
`default` rows. A host
declaration with a written value, such as `pub max_port = 65535`, is
an exact compile-time constant and belongs to the checked unit. No Rust,
kernel or transport type is part of Fipe type identity unless a
declaration admits it. A host default is typed in its declaring module
when a stage first needs it; a failure names its spot at that stage. A
program default is checked at its declaration.

A declaration file keeps Markdown docs on its tree. After optional
indentation, `- ` then a one-segment lowercase name and `:`, then a space or
the line's end, documents a spot, as `- depth: …`; other heads, including
`*`, are opaque. Every declaration file (prelude, commands and host modules)
checks these names on top-level signatures and supplied impl members against
their labeled spots, including `self`. An unknown spot is a declaration
error naming it. Program docs are never checked; nothing else reads docs for
a rule. The prelude and every host declaration carry a doc. The REPL prints
a name's doc above its type with `:t name`.

## Name lookup

Bindings and `use` are sequential in every scope: a name is visible from
its line onward, so a use above its binding or `use` does not see it;
`type` and `impl` are order-free, and the members of one `impl` see each
other. For a name in expression position: the nearest lexical binding,
then this module's items and imports, then the prelude, then a host
module's name, then the host's command namespace. An unbound name in an
argument position is text; anywhere else it is the check error "unknown
name". Shadowing is lexical: `cat x` uses a bound `x`, `cat "x"` forces
text. One dot serves every namespace. For `x.a`, resolve `x` as above,
then [members](04-members.md) §The dot; `m.T.a` reads the namespace of the
module `m`'s type `T`, as `T.a` does. A lowercase type argument naming a
`use`d module, `fs` in `Rd<fs>`, is an API reference ([types](03-types.md)
§Type forms). A value named `fs` hides the module `fs` in its scope, so
`fs.list` on a value without that field is a check error, never a module
call. `::` has no meaning in this draft and stays free for a later `mod`
and namespace form such as `std::fs`.

The prelude is implicit: the language's primitive types, members,
constructors and functions. `fs`, `sys`, `cli`, `root`, `env`, `Rd`, `put`
and `append` are host declarations, not reserved words; the conformance
host declares exactly those the corpus uses. Host PATH is a policy for
the command namespace, not a requirement.

Standard declares the `text`, `fs`, `sys` and `cli` modules and the `Rd`
constructor. Each application host chooses its own declarations. Only
`prelude` and `commands` are reserved root identities.

## Environment and resources

The host environment is separate from bindings; `cwd = x` never changes
it. `with key value { body }` evaluates its body under a child environment
for that evaluation only; lookup, mutation, fallback and permissions are
declared host operations.

A trusted Host or `commands` module marks a reference with `type resource
Rd<T>`. An unmarked opaque type is ordinary data. A supplied factory may take
a number, word or other data, but only the Host can authorize an entry and
issue its genuine reference. Scripts have no resource literal or structural
constructor. Returned references carry exact checked context and generic
identity, not payloads or addresses; the backend admits them against the
call's frozen expected type.

The Host owns private payloads, issuer/domain and entry generations,
current-call grants, liveness, borrow/access leases and cleanup. It checks
these before payload access on every operation; a correctly typed alias may
still be closed or denied. Cloning, capturing or dropping a Fipe alias neither
transfers ownership nor closes an entry. A successful run retains its new
entries in the owning session until explicit close or disposal. Fault or
abandonment revokes only entries newly created by that run, including entries
not returned; earlier successful entries survive. Explicit close logically
revokes every alias even if physical release fails. Outstanding leases may
delay release, and cleanup failure cannot restore authority. Earlier Host
effects and explicit closes are not rolled back.

Resource-relevant result layouts, required identities and the diagnostic call
site are frozen before a Call. A required nonconcrete resource identity
refuses before the callback. A Host can issue a registered monomorphic type or
obtain a generic witness from that pending frozen expectation, including
inside composite results; the Rust spelling and path/error rules belong to
[embedding](../api/09-embed.md#new-resources-inside-composite-replies).
Snapshot evidence does not grant access or prove backend portability. Offline
Unit or source transport may preserve declarations without loading/executing
providers or granting authority. Core stores no payload or automatic owner
ledger.

A closure captures values, not the environment: called after its `with` ended,
it sees the environment open at the call.

## Input, output and observation

A host provides optional byte input and success and error output. Host
input enters the one open spot of the function the unit's last top-level
line makes ([checks](07-checks.md)), decoded by the host to the spot's
type and checked against its shape as a reply is: a misfit Faults `Host`
"the input is not a T" at that line before the run starts. Once the
modules have run, the input passes the spot's own limit as an argument
would, before the function's body: a failure Faults `Failed` naming the
entry and the value at that line. As for a reply, only the spot's own
limit is tested. A last line of another open arity, or one that is not
such a function, is refused before any effect.
A host may reject implicit top-level output, as a callback-only module
does.

Writing is a declared host command with a value-last spot, never an
operator; values stay typed data until the host's sink policy applies; a
sink that cannot format or write a value fails that command, which Faults
`Host` at the write.
The host specifies output formatting, outcome unwrapping, exit codes,
streaming and diagnostic presentation. Compare backends using the same
host and the same rules for presenting results.
The std host is a tool, not part of this specification: `adaptor/host/host`
declares its own modules and documents its contract in its
[README](../../adaptor/host/host/README.md).

## Budget

The host may supply a budget before a run; a script cannot raise it. With
none, the run is unbounded. With one, the run Faults `Budget` before the first
action it cannot pay, with that action's source location; earlier effects
stand. Newly introduced resource capture, selected projection and admission
work is charged before expansion, copying or comparison. A refusal before a
Call prevents that callback; reply admission follows any effect the Host has
already performed. Projection Budget refusal remains pending until normal
reply/answer or abandonment, and increasing the budget does not clear that
latch. This is not a bound on external Host work, physical release, or every
historical ordinary shape/metadata traversal. What one unit measures is the
backend's and is documented with it: the VM's is in the [MIR
chapter](../api/08-mir.md) §Running. A unit common to every backend, and
limits on memory or time, are open (H1).

A compiler-owned standalone program keeps ordinary VM prices when its
checked types, input and Host transport exclude resource-bearing values and
witnesses. The compiler or admission meter pays for this proof. An open
boundary, arbitrary mutable MIR or shared Session keeps full resource
pricing under a marked header. The header alone selects no surcharge for a
proved standalone run. Resource projection and callable guards retain their
charges.

The host also sets the compile budget and the strict session
([checks](07-checks.md) §Modes). The compile budget bounds each
compile-time evaluation in the checker's own steps, 2^20 unless the host
sets another; it is part of the
checked unit, as host constants are, so every backend receives the same
acceptance.

## Backend equivalence

Given the same checked unit, host responses, input and environment, a run that
no budget stops produces the same observation on conforming backends which
support that unit:

```text
observation = (returned value OR source-located Fault,
               ordered host-call/effect trace,
               success/error output bytes)
```

Where a budget stops a run is the backend's.

Addresses, allocation and instruction layout are not observations; a backend
may optimize only while preserving the observation. The checker emits one
typed intermediate form. The VM is the first backend and the oracle; the
native backend (`backend/codegen-x64-elf`, x86-64 Linux) is the second, and supported
runs preserve the VM's observation, not necessarily its budget units. LLVM is
a separate implementation in `backend/codegen-llvm`. Native and LLVM accept
compiler-owned programs under a marked header when the compiler proves
ordinary pricing and transport of their external values.
Their emitters and startup reconstruction refuse an unproved program with a
source location before reading input or invoking a provider. The trusted raw
MIR entry points retain the whole-header refusal. The source packet carries
no pricing permission. Host nondeterminism is open in H1.
