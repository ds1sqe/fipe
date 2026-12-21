# Documentation API

`documentation::parse(text)` reads a parser-owned documentation string into a
borrowing `Document`: `entries`, `examples` and `links`. It requires no Host,
source lookup or standard library, and executes nothing. The
[documentation structure](../spec/02-documentation.md) defines the forms.

An `Entry` has `Kind::Parameter(name)` or `Kind::Return`, its complete `span`
and borrowed Markdown `description`, including indented continuations. Entries
retain source order and duplicates. Consumers choose how to validate or show
them. Declaration checking validates parameter heads against declared labeled
spots; LSP parameter help uses the first matching entry.

An `Example` retains trimmed `info`, borrowed `code`, the whole block `span`,
the `code_span` and `closed`. Code keeps its original indentation and line
endings. `is_test()` recognizes only the two metadata words `fipe test`; this
classification does not execute it. An unclosed fence extends to the text's end.

A `Link` retains the target spelling and the complete `` [`target`] `` span.
Extraction excludes code and ordinary Markdown links. It does not resolve the
target or assert its visibility.

Every span is a half-open byte range in the documentation string passed to
`parse`, **not in the original `.fipe` file**. The lexer strips documentation
markers and the parser joins doc lines, so source tools must map those offsets
before reporting locations. Parsing borrows its text and leaves all other
Markdown untouched.

## Original source locations

AST documentation fields own a `Text { text: String, lines: Vec<Line> }`.
`Text` dereferences to `str`. Each `Line { text: Span, source: Span }` maps a
normalized line to its original content, excluding markers, the optional
stripped space and the CR in CRLF. The parser retains these maps while joining
doc lines; Session input shifts only source coordinates into the accumulated
Session source.

`Text::source_span(span)` maps a normalized range to its original envelope;
multiline envelopes include intervening markers and line endings.
`source_offset` and `text_offset` map individual positions in either direction,
including line-end positions. Marker bytes have no text mapping. Invalid ranges,
non-UTF-8 boundaries and missing maps return `None`.

`Module::documentation_text_at(offset)` retrieves the mapped text for a named
definition. `documentation_blocks()` returns `Block { owner, name, text }`
records: `owner` identifies the owning syntax, `name` its declared name or
binding pattern when present, and `text` the actual attached `Text`. Module
documentation has neither span. Unnamed impl/constructor owners have no name
span. Blocks from malformed entries are excluded.

`Text::from(String)` constructs prose without inventing source coordinates.
Tools changing `text` must replace or clear the old `lines`; those maps describe
the original text. Structural parsing still accepts an ordinary `&str`.

## Resolution

`resolve::Resolved::documentation_links` contains `DocumentationLink` records
with an original-source `span` for the bracketed link, `name_span` for the
target spelling, an optional resolved `target`, and separate `errors`.
Unresolved documentation never enters the program's resolution-error vector.
Unmapped synthetic prose does not fabricate source records.

`Resolved::references` includes successful documentation name segments and
their import-alias provenance. `documentation_uses(target)` returns exact
documentation spelling ranges, including the member segment of a type-qualified
field or method. These are source references, not AST expressions: `uses` still
iterates program nodes. A `Target::Members` chain requires typing before its
member tail can be navigated.

`Typed::documentation` records checked value-member links separately from
executable decisions. Each `typed::DocumentationLink` retains the original
bracketed `span`, per-tail `DocumentationMember { span, destination }` records,
and separate `issues`. A destination gives the `(Origin, Span)` of the
selected implementation. Field selection uses the inferred nominal owner,
arguments and field index. Unresolved, rigid or derived meanings without
a unique written implementation retain `None` and a `DocumentationIssue`. Earlier
proven segments remain navigable when a later segment fails; the whole Markdown
link resolves only when every tail is proven without issues.

Queries reuse code's member selection and visibility in a disposable inference
context and independently owned cache. They cannot add executable types,
obligations, defaults, constructor dependencies or initialization. `Core` remains
free of third-party dependencies and performs no I/O or evaluation.

`resolve::resolve_declared_source(module, declarations, home)` resolves an
admitted declaration AST in its actual `Origin::Prelude`, `Origin::Commands` or
`Origin::Host` namespace. It returns the resolved metadata and the existing
per-lazy-group errors. Documentation links retain the declaration's namespace
and type/impl `Self` scope; their errors stay separate. This operation performs
no I/O or evaluation. Pass the actual namespace's AST rather than treating a
declaration file as an ordinary script.

`infer::infer_declared_documentation(declarations, home)` provides the same
checked member-link records for an admitted prelude, command or Host namespace
in its actual home. It returns no records for an absent or unsupported home.
An implementation-local head without checked lexical type facts stays
unresolved; documentation lookup does not pre-type unrelated lazy bodies to
manufacture those facts. Checked main/file locals retain their exact schemes
and binding sites.

## Editor presentation

LSP hover keeps code/type cards separate from attached Markdown. Resolved symbol
links use their mapped owner's resolution and original target source, including
import aliases and public re-exports. Parameter cards retain only the matching
entry and its links. Module prose is not inherited by a definition.

Both documentation-owner and target locations pass the existing source checks
before a link is emitted; stale selected-declaration-file metadata cannot invent a
destination. Unresolved links and literal Markdown remain readable. The legacy
`Analysis::hover` String API remains available; the wire representation is
Markdown with separately fenced Fipe code.
`Analysis::definitions_at(host, offset)` includes checked documentation tails;
`targets_at` retains resolver identities for references and head/alias rename.
Field rename remains unsupported.

## Parameter ownership migration

`ast::Arm` now has `documentation: Vec<ParameterDocumentation>` for bodies
written inside its actual header. Rust struct literals must initialize the
field (usually `Vec::new()`). `ParameterDocumentation` retains `target`
(`ParameterTarget::Named` or `Slot`), original `style`, normalized mapped `text`
and original header `span`. These are attachment metadata, never new bindings.

Raw AST `doc` fields, `Block`, `documentation_blocks`, `documentation_at` and
`documentation_text_at` retain their borrowed source-preserving behavior. They
do not aggregate header docs or promise unique logical body enumeration.
Use `Module::logical_documentation_blocks()` for owner-aware tooling. Its
`LogicalBlock { owner, name, parameter, text: Cow<Text> }` partitions canonical
entry bodies from definition prose, includes header bodies and preserves module
prose as one module body. It returns source-ordered fragments; do not combine
reordered fragments into one original-source `Text`. Header bodies borrow AST
text; canonical normalized bodies own their suffix-mapped rows.

`parameter` retains attachment spelling or a proven name, requested/proven slot,
unique `PatternId`/arm span when one arm proves them, and presentation style.
Unknown names retain their spelling; destructuring has no synthesized name;
compatible multiple arms retain a slot without pretending one pattern owns all
arms. Consumers must preserve ambiguous bodies rather than guessing a name.

Call `documentation::parse_body` on each logical block. It extracts examples
and links while treating every parameter/return-looking Markdown head as body
text. Do not parse both raw parent text and its logical children: that would
resolve links or extract examples twice. `documentation::parse` remains the
raw structural reader and keeps borrowed descriptions with continuation
prefixes; the logical view removes the explicit rich transport prefix and
legacy continuation container indentation with truthful source suffix maps.

`Module::documentation_issues()` returns source-mapped `Issue` records with
`IssueReason::{UnknownParameter, AmbiguousParameter, MissingParameter,
DuplicateParameter, DecreasingDepth}`. Unmapped synthetic prose has no invented
issue location. `analysis::analyze` publishes these as `doc.*` warnings, separate
from executable checking errors; LSP publishes warning severity. Existing Host
declaration unknown-spot validation remains an error in its existing boundary.

The canonical rich prefix `  \ ` is newly reserved only inside an active
parameter entry. Its required separator preserves legacy escaped links
(`  \[`), UNC paths (`  \\server`) and their hard-break spaces from being decoded as
transport. See the specification for quoting a literal reserved-prefix row.
Staircase boundary quoting is confined to validated actual lambda headers;
raw lexer-map validation still precedes decoding. Removed ASCII prefixes have
no content offsets, while every payload byte retains equal-length mappings,
including Unicode, CRLF input and accumulated Session source coordinates.

`Session::documentation_view(report, id)` follows the same resolved owner as
`Session::documentation`, returning logical blocks including header-only docs.
The older borrowed method remains raw. REPL help and AST views show parameter
bodies; both interactive continuation and the source continuation query accept
completed headers and keep pending trailing documentation open.

In an admitted written-value declaration, a direct annotation label and its
actual lambda binding name may differ. The shared view matches canonical declaration entries against public labels and
named header entries against actual lambda pattern names, retaining an explicit
`Parameter::label` alongside attachment spelling. These separate contexts remain
deterministic even when public labels and actual names cross. Duplicate checking
and LSP parameter help use proven slot/site identity rather than string equality. Host canonical entries still pass existing
public-spot validation. Opaque type aliases do not manufacture label evidence.
`slot` retains a requested guide depth even when invalid; `pattern` and separate
issues distinguish a proven actual attachment from an out-of-range request.

Labeled function-type parameters remain declaration-only. Metadata recovery
from a partial script AST does not admit such annotations as executable script
syntax or change its existing `DeclarationForm` diagnostics.

`Namespace::signature(name)` exposes a written binding annotation through the
same structural signature reader as declarations, without alias resolution or
inference. Editor help uses it for admitted annotated written-value functions.
Host admission validates unknown canonical public labels and unknown/missing
new header attachments. Undocumented and skipped parameters remain permitted.

Grouped simple patterns retain their binding name through the outer pattern
identity. Constructor patterns, wildcards and destructuring retain whole-slot
identity without inventing a binding name. A requested nonexistent depth never
acquires a label from extra arrows describing a returned function.

## Parameter documentation formatting

`format::Options.docs: Option<documentation::ParameterStyle>` selects an
explicit parameter presentation. `None` keeps the current spelling;
`Some(Entries | Staircase | StaircaseNamed | Beside)` selects one of the four
concrete forms. The shared option setter accepts
`docs=preserve|entries|staircase|staircase-named|beside` for CLI/LSP callers.
The selected default is `Some(StaircaseNamed)`. The other defaults are
`signature=shared`, `fields=value-end`, `body=expanded`, `pipes=indented`, width100.
Explicit preserve styles retain the earlier formatting policy.

```rust
let options = fipe::format::Options {
    docs: Some(fipe::documentation::ParameterStyle::StaircaseNamed),
    ..fipe::format::Options::default()
};
```

Conversion preserves full normalized Markdown and actual owner/arm/slot identity,
including empty bodies and hard-break spaces. Definition/module/return prose
remains in its owner; links and fences occur once. The shared-column style may
soft-wrap ordinary prose and promotes closed parameter fences into the same
owner's definition docs, preserving their ordered metadata and exact code. Other
signature styles retain the original full parameter Markdown. Output is reparsed, so its
`Text` mappings refer to the new physical payload rows. Formatting performs no
resolution, inference, loading or execution.

The explicit transform checks code AST, non-Doc lexemes, ordinary comments and
logical documentation meaning. The ordinary formatter retains its separate
Doc-token/touching/AST guards. Requested placement is applied before ordinary
layouts and documentation columns are restored afterwards, so composition reaches
a fixed point in one invocation. Shared columns use width-fitting padding and
wrap only ordinary prose; other layouts use width as an eligibility bound.
Width must be in1..4096; the bound prevents unbounded padding allocation.
Core remains no_std with no third-party dependencies. Filesystem/YAML configuration
loading is `fipe_host::format::options(path)`; CLI and LSP layer explicit overrides over it.

Unknown/duplicate/unproven attachments retain the complete owner layout. A shared
canonical multi-arm body is not duplicated into several header bodies; an anonymous
arm without a definition attachment site cannot become entries. Named forms need
a proven whole-argument spelling; canonical declaration entries use public labels,
and named headers use actual implementation names. Bare constructor leading docs
remain definition docs, so unsupported staircase placement retains its complete
form. Undocumented nonfinal beside rows use existing explicit line joins where
needed. These joins do not change historical incremental REPL completion policy.

Migration: the public `format::Options` struct gains `docs`. Exhaustive Rust
literals must set `docs: None` or use `..Options::default()`. The existing
`format`/`format_with` entry points remain, with the selected defaults. Exhaustive
`SignatureStyle` matches must handle the additive `Shared` and `Compact` variants.
Use explicit preserve styles for the previous policy. Ordinary formatting now preserves
actual Doc text on joined rows, including trailing Markdown spaces; a backslash
inside a Doc does not join the next source row.

`format_declarations_with(text, options)` is an additive facade for explicit
declaration input. It shares the formatter and ordinary guards, but requires
actual public labels when moving header descriptions to canonical entries. Missing
labels retain the complete owner layout; existing canonical names without public
label evidence remain invalid rather than being silently repaired by a move.
It does not infer the file's role, resolve types, load or validate a Host.
The CLI exposes this role as `fipe fmt --declarations`. Ordinary `format_with`
and LSP formatting remain Script context; selected declaration file formatting stays
unavailable. Input role is separate from the deferred layout-default decision.

`fipe test FILE [--budget N] [--compile-budget N] [--host none|standard] [--host-profile legacy|standard|none]` is the
explicit execution consumer. It enumerates `logical_documentation_blocks` and
`parse_body` exactly once, selects `Example::is_test`, then checks each case using
`check_context` over the retained Host graph. It uses semantic namespace origins
and `Prelude::is_true`, never displayed namespace labels or printed values.
Source maps validate fragment spans through `Text`; an EOF diagnostic maps to the
last code-content boundary before its trailing normalized newline. Unavailable
maps are reported explicitly. A helper fault reports both the owning test and
its actual original file. See the CLI README for exit statuses, budgets and Host
policy limits. Ordinary documentation consumers do not execute examples.

`Graph::with_mapped_imports` resolves the owner in its original text
first. The runner supplies a function mapping each example import span
to its original file span. It adds `example.code_span.start` to both
byte offsets before looking up the range in the block's `Text`.
An import discovered in a further file uses that file's text.
The `FAIL` heading identifies the selected example while each diagnostic
points to its own source. Missing mappings give a setup error.

## Generated Markdown consumer

`fipe doc FILE -o DIR [--host-profile legacy|standard|none]` consumes the
retained `fipe_host_runner::Graph`, validates the original entry home
with `check_at` or `check_prepared_files_at`, and uses each original file's final
`Resolved::exports` to select API cards. Identical name/target/site exports are
one identity even when a nominal predicate occupies both namespaces. Supplied
homes use admitted `Namespace` public metadata and actual AST/source, since the
declared resolver intentionally has no ordinary export vector.
`File::resolution_errors` locates each reason in the original file.
The command finishes checking and rendering before creating the directory.

The generator consumes logical blocks and `parse_body` once per selected owner.
It indexes canonical `Origin`/`Target` identities and original public name sites;
`This` is normalized relative to each source. Re-export spellings get separate
cards while destinations retain original identity. Type and constructor cards
stay distinct even at one written span. Only explicitly public structural fields
and written members are rendered; no whole type source or inferred shape is
copied. Private field/default/body text cannot enter a card through signatures.

Mapped symbol links use actual static targets or successful checked final
member destinations, never a displayed type-name search. Nonrendered and
ambiguous implementations stay unlinked. The command verifies its generated
navigation, alias and symbol destinations against actual output files and unique
explicit anchors. It preserves ordinary authored Markdown links without copying
or validating their targets. See the [CLI contract](../../client/fipe/README.md#generate-markdown-api-documentation)
for deterministic filenames/anchors, output refusal and exit statuses.

Migration: this command is additive. Existing source documentation and raw/logical
Rust APIs need no changes; existing output directories must be replaced by a new
chosen destination, because generation never adopts or overwrites them. Neither
parameter presentation default is selected by generation.
