# Embed Fipe in your application

Use this walkthrough when your application supplies the effects. It starts with
pure evaluation, then a host call, then a small no_std application Host with memory
sources, private resource payloads and per-call permission checks. You do not need
Standard, a terminal REPL, a native provider or an OS integration to embed Core.

This guide follows the checkout. The registry commands require the exact
version in the manifest below to be published first. For runnable checked
examples in this checkout, see the
[README](../README.md#embed-in-rust).

## Choose who performs effects

| Your application needs | Choose | Who owns effects |
| --- | --- | --- |
| Evaluate checked pure code | `fipe` alone | There are no declared Host effects. |
| Expose application or Kernel operations | `fipe` alone, your declarations and request driver | Your Host owns payloads, permissions, output and cleanup. |
| Run scripts against files, arguments and environment | `fipe-host-runner` with `fipe-host` (Standard) | Its documented OS operations, sink and policy apply. |
| An input loop without terminal I/O, or the source-continuation query | Optional `fipe-repl-core` | Your driver handles its request and boundary tokens. |

Core and the embedding contract are `no_std` + `alloc`. Standard is an alternative
Host, not something a custom Host must link or inherit. It is not a universal
sandbox or permission check. Its current unmarked `Rd<Api>` path contract is not
the marked `Value::Resource` carrier used by the application example below.

Before combining Core and Standard, check that both packages are available
at the same version. See
[layer ownership](architecture.md), the [Standard contract](../adaptor/host/host/README.md)
and the [support policy](development.md#compatibility-and-support).
Native/LLVM executables currently reject marked resource programs; the resource
example below uses the VM.

## Create an independent project

Use installed Rust 1.98.1 or the supported toolchain described in the support
policy. Start in an empty directory outside the Fipe checkout. Copy these files,
creating the destination directories as needed; use your editor or your platform's
copy command. Keep the fixture package name for this walkthrough, since its tests
import that name.

| Source asset | Destination in your project |
| --- | --- |
| [Custom Host manifest](../tests/fixtures/custom-host/Cargo.toml.in) | `Cargo.toml` |
| [Actual no_std Host](../tests/fixtures/custom-host/src/lib.rs) | `src/lib.rs` |
| [Five contract tests](../tests/fixtures/custom-host/tests/contract.rs) | `tests/contract.rs` |
| [Pure program](../examples/embed_checked.rs) | `src/main.rs` |

The manifest, Host, tests and example follow the current checkout. These links
do not imply that the fixture is included in a published crate.

The manifest is a template only to keep the checked-in fixture from becoming a
nested Cargo package. Once copied as `Cargo.toml`, it defines a normal independent
project, `fipe-custom-host-proof`, with exactly one dependency:

```toml
[dependencies]
fipe = { version = "=0.2.8-dev", default-features = false }
```

Copy the whole manifest, including its independent `[workspace]`; do not add
`[patch]`, `path`, Git overrides or Standard. Do not import the Host library with a
module path or `include_str!` pointing back into the Fipe checkout. Your copied
application files must stand alone. For your own application, rename the package
and its imports together after this baseline works.

**Do not copy the fixture's Cargo.lock.** That lock was generated for a source-patched
proof and has no registry source/checksum association for Fipe. Once the
pinned version is available, generate a fresh lock in your external project.

```sh
cargo +1.98.1 --config 'resolver.incompatible-rust-versions="fallback"' generate-lockfile
```

Keep this registry lock for subsequent `--locked` commands. Do not change the
pin to dev.2 to make the custom Host compile; the APIs must match the example.

## First run: pure code

With `examples/embed_checked.rs` copied to `src/main.rs`, run:

```sh
cargo +1.98.1 run --locked
```

The program checks a pipeline into an `Executable`. It declares no Host
members, so it runs a `CheckedMachine` with empty `Offers` and asserts
the result is `Value::Int(12)`. It prints `Int(12)` using
Rust Debug. Standard's textual output policy is not involved. A program that does
not check must not be run; applications should present the diagnostics rather than
copying the example's `expect` calls as an error-handling policy.

## Answer one Host call

Replace only `src/main.rs` with the
[checked custom Host example](../examples/custom_host_checked.rs), then run the
same command. It registers `app.greetings`, checks the script, and first handles
admission refusal with no bound `greet`. It then binds a handler to that member,
admits the script and dispatches the request through the bound handler. The
reply is checked before execution resumes, and the example asserts `Hello, Fipe!`.

Each offer pairs a declaration with the handler that serves it. Admission
checks every reachable host call against the offers before the first effect.
Handlers still own permission and liveness checks and correct replies.
[Runtime admission](runtime-admission.md) defines these guarantees;
[the embedding API](api/09-embed.md#requests-and-replies) owns request and reply
contracts.

The legacy [pure](../examples/embed.rs) and
[custom Host](../examples/custom_host.rs) examples retain the trusted
`check` + `compile` + `Machine::run`/`reply` route. There the driver chooses a
handler when each request arrives, without a pre-execution membership proof.

## Exercise an application-owned Kernel

The `src/lib.rs` copied earlier is the complete small Host implementation. It is
`#![no_std]` with `alloc`, not a no_std wrapper around a std callback. The separate
integration tests supply their test executor and allocator; the Host itself owns
its checked session and machine loop, in-memory sources, typed output, permissions and private
payload slots. Run them from your external project:

```sh
cargo +1.98.1 test --test contract --locked
```

All five tests assert runtime outcomes, rather than just compiling API signatures:

1. **Namespace, source and output.** `text.open` and `client.open` each declare
   `read`. Requests reach the correct full namespace. A genuine acquired Buffer
   reads the Kernel's actual private `String`: one member returns its text, the
   other its length. `use config` requests source by stem, answered from memory
   exactly once. Ordinary lines `1` and `2` go to the driver's typed output vector;
   Core does not print them or choose a sink.
2. **Denied call.** The Buffer is correctly typed, but the Kernel removes its
   current read grant. The first read returns a located Host Fault before touching
   the payload or calling the later member. Restoring the grant permits a healthy
   read of the same retained entry.
3. **Failed run cleanup.** An earlier successful Buffer remains live. A later run
   acquires a new entry and then fails; the Host revokes and physically drops only
   that run's new payload, withdraws the latest accepted language line, and can
   still read the older entry. Previous Host effects are not rolled back.
4. **Aliases and disposal.** Functions reuse the acquired entry, and containers
   retain the same Resource Rc without another acquisition. Dropping language
   state does not release the Kernel-owned entry. A real retained Rust alias is checked directly by that
   Kernel after language disposal; this is not a fresh-Tables VM invocation.
   Explicit owner disposal releases the payload once, and a later policy check
   rejects the closed entry before payload access.
5. **Refusal before effect.** A Host whose handler table lacks `client.open.fail`
   runs a cell that acquires a Buffer and then calls `fail`. Admission refuses the
   whole cell before the acquisition: no Kernel call, entry or event besides the
   line's withdrawal.

The Kernel issues a `Value::Resource` only after a real acquisition Call provides
its pending checked type witness. Its entry key and payload stay Host-owned; a
script cannot automatically fabricate one through structural construction or
byte decoding. A Host may explicitly supply a factory, `Read` or `Default`
operation that accepts data and returns an issued reference; its reply is still
validated. The witness proves language identity, not grants or liveness. Cloning
a reference transfers no ownership. See [resource identity](spec/03-types.md#resource-identity)
and [resource projection](api/09-embed.md#new-resources-inside-composite-replies) for
full generic and composite-result contracts.

A source request is not necessarily a filesystem operation. Answer
`CheckedSession::line`'s `Request::File` with the text for that stem, then continue
the session until it yields a checked report. Run only a report with an
`Executable`. Passing the same file text directly as a session line does not give
it a file module's identity. The host checks the same declarations and
builds one `Offer` for each member it implements. Before any effect, `begin`
admits the cell against these offers. Until the run reports Done, dispatch
each owed call to its handler, which applies your policy, and answer using
its `CallId`. The example's checked-source `expect` calls
are fixture assertions, not a production policy for arbitrary invalid user input.

The driver chooses when to collect `CheckedMachine::lines`, how to present values and
Faults, and whether to perform a requested effect. Core is not an implicit printer.
On success the Host retains entries; on Fault or abandonment it revokes only the
run's new entries, preserving earlier successful ones. The fixture tests Fault
cleanup; the broader [embedding lifecycle contract](api/09-embed.md#abandon-unfinished-execution)
also defines abandonment. Explicit close/disposal logically revokes aliases even
if physical release fails. This small fixture does not implement a general lease,
cleanup-retry, async or cooperative-cell manager.

## Check the same Host without std

The runtime tests above execute the no_std Host library under a normal test
harness. If the bare target is already installed, also check that same library:

```sh
cargo +1.98.1 check --lib --target thumbv7em-none-eabihf --locked
```

This checks the entire Host implementation, not only a pending-witness helper.
It does not execute on hardware or supply an allocator for your target. Keep the
library's `core`/`alloc` boundary and put your application's platform work behind
its own driver. Consult the support policy for selected and qualified targets;
missing target components are prerequisites, not passing checks.

## Going back

A host can keep the state of a run at one moment and return to it later. Some
uses:

- A debugger that steps back.
- A REPL that undoes several lines.
- An editor that undoes what a script did.
- A review of an agent's work, where a call gets another answer.

The calls are [`CheckedMachine::checkpoint`](../driver/admit/src/admit/runtime/checkpoint.rs),
`Checkpoint::start`, and for lines of a session
[`CheckedSession::checkpoint` and `go_back`](../driver/admit/src/admit/producer/checked_session.rs).
[The checkpoint example](../examples/checkpoint.rs) is a whole program with a
text buffer as the host's state: `cargo run -p fipe --example checkpoint`.

### Take and start

Run each script as one line, of any length, of one `CheckedSession`, on one
machine.

```rust
use std::rc::Rc;

use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, CheckedSession, Limits,
        OfferLimits, Offers, ProducerLimits, RunLimits,
    },
    check,
    decl::Declarations,
    embed::Outcome,
    value::Value,
};

/// Check a line, run it and give its value. These lines call no host member.
fn run(
    session: &mut CheckedSession,
    machine: &mut CheckedMachine<'_, (), ()>,
    line: &str,
) -> Value {
    let Outcome::Done(Ok(report)) = session.line(line) else {
        panic!("{line}");
    };
    let code = report.into_executable().expect("the line checks");
    match machine.run(&code, RunLimits::default()).unwrap() {
        Outcome::Done(Ok(value)) => value,
        other => panic!("{other:?}"),
    }
}

let declarations = Declarations::new();
let checked =
    CheckedDeclarations::check(&declarations, &[], Limits::default()).unwrap();
let offers = Offers::new(checked, vec![], OfferLimits::default()).unwrap();
let mut machine = CheckedMachine::new(Rc::new(offers), None);
let mut session = CheckedSession::new(
    declarations,
    check::Options::default(),
    Limits::default(),
    ProducerLimits::default(),
)
.unwrap();
run(&mut session, &mut machine, "n = 1");

// Take both.
let kept = (session.checkpoint(), machine.checkpoint().unwrap());
run(&mut session, &mut machine, "m = n + 1");

// Go back with both.
session.go_back(&kept.0).unwrap();
let mut machine = kept.1.start(None);
// The session is back at one line, so `m` is gone.
assert_eq!(session.lines().count(), 1);
run(&mut session, &mut machine, "m = n + 10");
assert_eq!(run(&mut session, &mut machine, "m"), Value::Int(11));
```

To undo what a script did in your application:

1. Before the script, keep the session checkpoint, the machine checkpoint and a
   copy of your own state, together.
2. Run the script.
3. To undo, call `go_back`, call `start`, and put your copy back. Go on with
   the machine that `start` gave.

A start gives a new machine each time, so one checkpoint serves any number of
times. `start` takes the fuel, as `CheckedMachine::new` does; `None` is no
limit. A host that runs one checked script and no session needs only the
machine's checkpoint.

### What is kept

The machine's checkpoint has the script's values, its frames (the calls in
progress), a host call that waits, the fuel spent and the offers. The session's
checkpoint has the accepted lines and the files they loaded.

- Your own state is not in either. Copy it yourself.
- Effects are not undone. What a handler wrote stays written.
- A resource is a reference. The checkpoint does not keep what it refers to,
  and a resource your host closed stays closed.
- A run that ends with an error (a Fault, a spent budget included) loses its
  frames. Take the checkpoint before it.

After `go_back`, a resource made before it is refused as a reply
(`InvalidReply`) and in the value of a line (`ValueProof`; a machine with
`at_call` takes it there). A script can still pass it to a host call.

### Both or neither

A line taken back with `withdraw` has to leave the machine too: give the
`CheckedWithdrawal` that `withdraw` returns to the machine's `withdraw` before
it runs another line.

If only the session forgets a line, through `withdraw` or `go_back`, the machine
either refuses all later lines with `StaleContext` or runs them and gives right
values. A line that gives a name a value, loads a file or a prepared module,
writes an `impl` with members or declares a type with a test of its values
(`where self < 5`) always leads to the refusal. `1 + 1` and `use net` do not.
Others can too: `len "abc"` does when it is the first to use a limited type. You
cannot tell this from the text of a line, so go back with both.

While each of the two has a line that the other has not, as when a new line
waits for its run, the machine refuses with `StaleContext` a line that was
checked before the last one it ran: tell it, or run a line checked after that
one. Once it has run any line after the `withdraw`, also an earlier one again,
the machine can no longer be told (`InvalidWithdrawal`).

The code of a line that the session does not have is always refused.

If only the machine goes back, later lines run. One that needs a value stored by
a line the machine no longer has is refused, or ends with a Fault.

### A call that waits

At a `Request::Call` the host has control, and a checkpoint taken there keeps
the call. A machine started from it reports the call again from `next_stop`, not
yet given to a handler. It refuses the `CallId` of any other machine with
`InvalidCall`.

`dispatch` runs the handler.
[`take_call`](../driver/admit/src/admit/runtime/drive.rs) gives you the `CallId`
and runs no handler. Then answer with `reply` or `answer`; the reply is checked
like a handler's.
`Request::Call` names the member by number;
`machine.view()?.tables().declarations[declaration].label` is its name. A `Bool`,
a record, `Maybe` or `Result` as an answer needs those tables too (for a `Bool`,
`value::Prelude::new(tables).bool(true)`).

A run from a checkpoint asks again for the calls made after it. To run forward
without repeating their effects, record each reply and give it with `take_call`.

A reply that is a resource needs a resource value. A handler gets its type from
`HostCall`. After `take_call` there is no `HostCall`:

- For a type without parameters, find the type and issue the value yourself:

  ```text
  use fipe::value::resource::{ResourceDomain, ResourceType};

  let view = machine.view().expect("a run");
  let ty = ResourceType::registered(view.tables(), "res", "File")
      .expect("a resource type");
  drop(view);
  // `domain` is your `ResourceDomain`, `key` the bytes that name your entry.
  let value = domain.issue(&ty, key);
  let call = machine.take_call(limits).expect("the call waits");
  ```

- For a type with parameters, such as `Rd<Integer>`, `registered` returns
  `NotMonomorphic`. Give a value recorded from an earlier call of the same
  session, but [not one made before a `go_back`](#what-is-kept).

A resource recorded in another session is refused with `InvalidReply`, also
when both sessions ran the same text.

### What it costs

Figures of a release build on one machine. No `RunLimits` bound the cost.

| Checkpoint | Time |
| --- | --- |
| A small machine | 0.5 us |
| A machine with 2,000 frames | 0.7 to 6.6 ms |
| A session of 1 line | 0.33 ms |
| A session of 20 lines | 1.5 ms |
| A session of 200 lines | 13.5 ms |

Inside `map`, `filter`, `sort` and `count` a checkpoint also copies the results
so far. At 10,000 items of a `map` that is 230 us, and one checkpoint kept at
each host call of that `map` holds 793 MiB in all. So keep a limited number.
A session checkpoint grows with the session: taking one before each line is a
choice to make.

## When you need Standard or a REPL

For an application that wants the existing filesystem/environment/arguments host,
use matching versions of the [runner](../runner/host/README.md) and the
[provider](../adaptor/host/host/README.md). The provider supplies `Policy`.
The runner supplies `load_checked` and `HostRun::run`, which proves a run
before its first effect. Trusted callers can use `load` and `HostRun::run_trusted`. A custom Kernel supplies its own modules and write policy.
This walkthrough intentionally declares its
own `text.open` and `client.open`. Only `prelude` and `commands` are reserved.

For a REPL, [repl-core](../client/repl-core/README.md) is an optional no-I/O facility.
Its `RequestId` and boundary `ResumeId` have different jobs: acknowledge actual
Start/End/Reset gates after your owner actions, and reject stale File/Call replies.
The pure
`source_continuation` query does not construct a Session or perform I/O; it reports
whether to submit for diagnostics, not that the text is valid.

## Qualification and limits

The custom Host source has passed its five runtime tests, the same-library
bare-target check and a two-package graph check without Standard. Those checks
used a source override. The registry-only walkthrough has not yet been verified,
and the fixture source is newer than the prepared candidate archives.

After publication, check your fresh project's resolution:

```sh
cargo +1.98.1 metadata --locked --format-version 1
```

It should contain only your project, the pinned registry `fipe` and its 20
pipeline crates, without a path/Git override or Standard. Check the lock's
registry checksum against the published artifact, then run the commands above.
A source-patched success does not establish this registry association.

The [API reference](api/09-embed.md), [language specification](spec/README.md) and
[publishing procedure](publishing.md) describe the detailed contracts. This guide
adds no permission grant, payload schema or native resource transport.

## Explicit child module sources

For a file-backed entry with identity `feature`, `use self.helper` selects the
supplied file key `feature.helper`. A child can in turn import `self.detail`,
selecting `feature.helper.detail`. Pass the entry identity with
`check::check_at(..., Some("feature"))` or `resolve::resolve_partial_at`;
`analysis::Sources::current_file` serves the same purpose for analysis.
`resolve::imported_modules` retains lexical roots such as `self.helper`, and
`resolve::module_key` maps them using the owning file identity without any I/O.
Your Host chooses how those keys map to memory, storage or files.

`self.` selects exactly one child. It cannot fall back to a bare supplied root
or same-named Host namespace. Anonymous Session lines have no file owner;
loaded Session files request children by their canonical key. Existing bare
imports and the original checking APIs keep their root lookup behavior.

## Prepare supplied source modules

`fipe::library::prepare` selects and checks an immutable source dependency closure
without filesystem access, module initialization or provider calls. Its returned
`Vec<(String, ast::Module)>` goes directly to `check::check` or `check::check_at`.
For example, register a real companion source rather than a Host declaration:

```rust
use fipe::{decl::Declarations, library::{prepare, Limits, Source}};

let sources = [
    Source {
        name: "supplied",
        text: "pub use self.child",
        dependencies: &["supplied.child"],
    },
    Source {
        name: "supplied.child",
        text: "pub answer: Integer -> Integer = n => n",
        dependencies: &[],
    },
];
let modules = prepare(
    &sources,
    &["supplied"],
    &Declarations::new(),
    Limits { modules: 2, source_bytes: 256 },
)?;
# Ok::<(), fipe::library::Error>(())
```

Checking `use supplied\nsupplied.child.answer 7` against those modules and then
running its compiled program produces `7`. Preparing the modules alone executes
nothing. A source dependency needs an explicit import and its exact canonical
identity in `dependencies`; aliases and `self.child` follow normal source lookup.
Host imports use the supplied `Declarations` and are omitted from source dependency
lists. Duplicate dependencies refuse. Dotted roots retain their owning namespace;
source import shadowing keeps the existing language semantics.

`Limits` bounds unique selected modules and their UTF-8 source bytes, inclusively,
before parsing. Omitted module bodies are not parsed or checked. All descriptor
identities must be valid and unique, even when omitted. Empty selections accept
zero limits. Typed errors distinguish invalid names, duplicates, missing/cyclic
sources, limits, source/Host collisions, dependency mismatches, syntax and normal
checking diagnostics; located diagnostics retain the relevant source identity.

A selected source cannot replace a same-name Host namespace. Compose shared
source/effect facades under an explicit identity contract. `prepare` and
`prepare_bound` accept source bytes only. `library::prepare_paired` also takes a
`library::Pair` (the `.fipei` bytes, the package name and revision, and the
limits) and returns the `Prepared` only when the file parses and belongs to the
sources; it gives `Error::Artifact` or `Error::Pair` with the catalogue entry of
the cause. None of them admits a checked program against different offers. The
driver still checks authority and liveness.


## Portable slash paths without a filesystem

The shipped `fipe::library::path::SOURCES` bundle contains only the `std` facade
and ordinary `std.path` source. Prepare it from memory with the `std` root and
empty application declarations, then check and run this source normally:

```fipe
use std.path
p = path.parse "assets/config.json" | {
    Ok value => value,
    Err _ => fault "invalid path",
}
(path.text p, path.name p, path.extension p)
```

The result is `("assets/config.json", Just "config.json", Just "json")` with no
Host call, Standard adapter, filesystem, codec, scheduler or C FFI dependency.
`parse`/`text` preserve spelling; `components`, `parent`, `name`, `stem`,
`extension` and `normalize` are lexical. `join base right` refuses an absolute
right operand. Dotfile-only names have no extension; a trailing dot has an empty
extension. Normalization preserves leading relative `..` and clamps parents at
the portable root. It proves neither confinement nor filesystem equivalence.

`Path` uses UTF-8 text with `/` as its only separator. Backslash and colon are
ordinary characters. Its checked constructor rejects NUL and more than **4096
Unicode scalars**, independently of native OS path limits. `parse` returns typed
`InvalidPath` or `LimitExceeded`; `join` reports `AbsoluteRight` or refuses an
oversized result before constructing it. A direct invalid `Path` constructor
refuses at its normal checked entry, which may be a runtime Fault. The size bound
permits up to 16384 UTF-8 bytes; VM fuel is a separate execution limit. Windows
and opaque non-text native paths need a separately supported representation.

The path-only facade exports no codec module and needs no filesystem grant.
Passing a portable Path to a future filesystem adapter still requires that
adapter's explicit flavor support and current permission. These bounds do not
promise constant allocation, a hardware port, or that the compiler/VM fits a
particular embedded heap.

## Portable JSON from supplied text

The eight modules in `fipe::library::json::SOURCES` include `std`, `std.codec`,
`std.codec.json`, `std_codec_json_types`, `std_codec_json_scan` and the parser, encoder and
numbers children of `std.codec.json`. Prepare the `std` root with empty
application declarations and enough source-byte allowance. JSON has no path,
filesystem, Standard, network or C FFI dependency.
Run the codec on the ordinary `Machine`. As in 0.2.2, a checked script or
`CheckedSession` refuses any call to `json.parse` or `json.stringify` before
its first effect. The fix is tracked for a later release
([known limits](runtime-admission.md#known-limits)).

```fipe
use std.codec.json
limits = json.ParseLimits 4096 32 1024 1000000
json.parse limits "{\"count\":2}"
```

The result is `Ok (json.Object [("count", json.Number "2")])`. Documents need no
schema merely to inspect them: `Value` has `Null`, `Boolean`, `Number`, `Text`,
`Array` and ordered `Object` alternatives. `get key document` returns
`Ok Nothing` for a missing key, `Ok (Just Null)` for a present null, and a typed
conversion error for the wrong container or duplicate object keys. No lookup
loads external data.

`Number` retains the exact JSON numeric spelling; document equality compares
that spelling, so use checked numeric conversion for numerical comparisons. `integer` validates a manually
constructed number and converts integral decimal/exponent values exactly,
including values beyond i64; fractions refuse rather than round through a float.
Its `IntegerLimits digits work` bounds expanded decimal digits before allocation.
Zero requires one digit and does not expand a large exponent. Invalid manual
numbers also refuse during encoding; a public data constructor is not a bypass.

Explicit checked converters provide typed `decode` and `encode` without
reflection or an implicit schema:

```fipe
use std.codec.json
parse_limits = json.ParseLimits 4096 32 1024 1000000
integer_limits = json.IntegerLimits 128 1000000
encode_limits = json.EncodeLimits 4096 32 1024 1000000
json.decode (json.integer integer_limits) parse_limits "9007199254740993"
json.encode (n => Ok (json.Number (show n))) encode_limits 42
```

These return `Ok 9007199254740993` and `Ok "42"`. The conversion functions are
explicit application code: their effects and work belong to the caller.
`DecodeError` separates parse failures from conversion failures. `EncodeError`
preserves a converter's `ConversionError` in its `conversion` field; encoding
failures carry their own reason and field/index path. Explicit converters may
report `MissingField`, `UnknownField` or `InvalidValue` without an automatic
unknown-field policy. A field decoder prefixes its own field/index context to
a nested conversion error; `integer` itself reports a root conversion path.

Parsing follows [RFC 8259](https://www.rfc-editor.org/rfc/rfc8259.html), with an
explicit stricter profile: duplicate keys, BOM and unpaired surrogate escapes
refuse. Only JSON whitespace is accepted; the whole input must be one complete
value. Parse errors include a byte offset and 1-based line/Unicode-scalar column.
The encoder preserves object order and numeric spelling, emits no insignificant
whitespace, leaves non-ASCII UTF-8 intact, and uses lowercase `\u00xx` escapes
for control characters. It validates and measures the complete document before
rendering, including hand-built values and duplicate keys.

`ParseLimits` bounds `input_bytes`, `depth`, `nodes` and logical `work`;
`EncodeLimits` bounds `output_bytes`, `depth`, `nodes` and `work`. Bounds are
inclusive. The root has depth one; every value and object key counts as a node.
Parsing charges byte visits, key comparisons and immutable buffer copies before
the work. Parsing, number validation and quote measurement conservatively charge
four units per Unicode scalar before creating each UTF-8 byte vector. Scalar
ingress validation is a separately bounded scan; these units are not exact CPU
accounting or hard preemption. Encoding measures first and reserves `8 * measured_output_bytes * (measured_nodes + 1)`
work units for nested rendering copies; VM fuel remains a separate limit.
`IntegerLimits` additionally charges digit scanning/copying, zero expansion and
a conservative quadratic bound before parsing an expanded integer.

Input validation checks scalar length before expanding UTF-8 bytes, then checks
the exact byte count. This temporary vector can contain up to four times the
input-byte limit in runtime byte values. Structural/work bounds constrain copies;
they are not an exact allocator-byte ceiling or a throughput promise. No partial
document or successful partial output is returned on refusal.

## Portable text without a Host

`fipe::library::text::SOURCES` selects exactly the `std` facade and ordinary
`std.text` source. Prepare the `std` root with empty declarations, then use
`std.text` normally. The selected closure excludes path and codec modules;
the package still ships its ordinary library assets.

`split`, `join`, `replace`, `starts_with`, `ends_with`, and `lines` reuse bulk
prelude operations through a source facade with canonical String/Vec identity,
generic `Items<String>` join, and existing parameter labels. Split retains trailing empty fields; an empty
separator splits at Unicode scalar boundaries with empty ends. Lines recognizes
LF and CRLF, keeps lone CR, and omits the final empty line. Replace uses all
nonoverlapping matches, including scalar-boundary insertion for an empty pattern.
Empty prefixes and suffixes match.

`trim: String -> String` removes only leading/trailing values from Unicode
6.3.0's explicit 25-scalar White_Space set (see the official
[PropList](https://www.unicode.org/Public/6.3.0/ucd/PropList.txt)). Interior text,
U+180E, U+200B, and U+FEFF remain unchanged. Input is valid UTF-8; bytes still use
the existing fallible `utf8` boundary. These functions require no provider calls.
Trim splits once into scalar strings, folds bounds, then takes, drops and joins;
it allocates intermediate collections and uses the existing VM fuel budget.
This is no zero-copy, allocator ceiling, throughput, or hardware-fit guarantee.

## Portable time arithmetic with supplied declarations

Register each `(namespace, text)` in `fipe::library::time::DECLARATIONS` with
`Declarations::module`, in list order: `time_types`, then `time_effects`.
Prepare `fipe::library::time::SOURCES` with the `std` root to select exactly
`std` and `std.time`. Duration uses unsigned 64-bit integer nanoseconds;
Timestamp uses signed 64-bit Unix-epoch nanoseconds. Their checked constructors
and arithmetic run without handlers, clocks or timer initialization.

The original Host `Instant` and effect signatures are declarations only.
`now` aliases `monotonic_now`; reachable monotonic, wall and sleep calls need
separately installed handlers.

After `use std.time`, construct or match a `time.Error` with
`time.Range`, `time.Overflow`, `time.Order`, `time.Domain`, `time.Retired`,
`time.Denied`, `time.Unavailable`, `time.ClockRollback` or `time.Provider`.
With `use time_types`, `time_types.Range` names the same constructor as
`time.Range`. A local constructor named `Range` keeps its unqualified name.
The combined profile below does not select time.

## Supplied execution environment

Register `fipe::library::env::DECLARATIONS` with `Declarations::module`, then
call `library::prepare_bound` with `env::SOURCES`, the `std` root and
`env::BINDINGS`. After `use std.env`, `env.args`, `env.get` and `env.vars`
call the corresponding supplied handlers. `env.cwd ()` parses the handler's
text into the original `std.path.Path`, preserving its slash spelling.
Errors from the handler pass through. A path parse error gives `env.LimitExceeded`
for oversized input and `env.InvalidPath` otherwise. For a path-free facade
with just `args`, `get` and `vars`, use `env::SOURCES_NO_CWD` and empty bindings.

The [outside environment Host](../tests/fixtures/env-host/src/lib.rs) uses
Core and `alloc` to serve the arguments for a run, a live variable map and a
portable cwd. An application can install just the cwd handler to use
`path.name` on its supplied base without filesystem or process services.

## Combined path-and-JSON source profile

The nine modules in `fipe::library::SOURCES` combine `std.path` with the JSON
sources above. A single `std` facade exports path and codec, and codec exports
json. Prepare the profile from memory as follows.

```rust
use fipe::{decl::Declarations, library::{self, Limits, SOURCES}};

let modules = library::prepare(
    SOURCES,
    &["std"],
    &Declarations::new(),
    Limits {
        modules: SOURCES.len(),
        source_bytes: SOURCES.iter().map(|source| source.text.len()).sum(),
    },
)?;
# Ok::<(), library::Error>(())
```

Check ordinary source importing `std.path` and `std.codec.json` against `modules`
and run its compiled program. The focused `library_bootstrap` integration test
parses a nested escaped-Unicode record, normalizes and joins its path, converts
`9007199254740993` exactly, and emits
`{"path":"reports/résumé.json","count":9007199254740994}` without a Host request.
Its application converter explicitly adds `Field("entry"), Field("count")`
context and distinguishes missing fields from wrong types. Callback conversion
policy remains application code.

The independent `path::SOURCES` and `json::SOURCES` bundles keep their separate
closures. Choose one profile; concatenating those two bundles refuses their
conflicting `std` identities. Aliases and reexports preserve the identities of
`std.path.Path` and `std_codec_json_types.Value`. No OS adapter, provider, filesystem,
network or C ABI is required. Path operations remain lexical and grant no
confinement or permission.

Registration checks the same parsed source bytes; it reads no `.fipei` (use
`library::prepare_paired` to load one with the sources) and makes no authority
claim. Selected source bytes, package contents and final linked-image contents
are separate properties: the package contains all shipped assets even when a
consumer selects path only. Hosted release-image measurements and bare-target
compilation do not establish an allocator ceiling, hardware execution or
production throughput.

### Portable CSV, YAML and combined codec profiles

`library::csv::SOURCES` selects 7 modules and `library::yaml::SOURCES` selects
10. The 21 modules in `library::codec::SOURCES` provide JSON, YAML and CSV
under one `std` facade. JSON types have the same identity as in the
9-module default path-and-JSON profile. Use `library::prepare` with one
profile at a time. See the [codec profiles](codecs.md) for shared source names.

These are ordinary source parsers over supplied UTF8 memory. YAML has its own
Document AST and CSV its own Row/Table, explicit delimiter/header/newline
options, typed errors and inclusive limits. Checked conversions are explicit
source callbacks and do not provide reflection or implicitly discard extras.
The [codec contract](codecs.md) records the accepted grammar, unsupported
refusals, coordinate/path conventions, manual encoding checks and resource
scope. The YAML profile is Data Grammar v1, not full YAML conformance; whole
document/bulk processing is not resumable streaming.
