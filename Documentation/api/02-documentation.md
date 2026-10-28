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
and separate `issues`. A destination is the actual provider's `(Origin, Span)`;
field selection uses the inferred nominal owner, arguments and field index.
Unresolved, rigid or derived meanings without a unique written provider retain
`None` and a `DocumentationIssue`, rather than a guessed declaration. Earlier
proven segments remain navigable when a later segment fails; the whole Markdown
link resolves only when every tail is proven without issues.

Queries reuse code's member selection and visibility in a disposable inference
context and independently owned cache. They cannot add executable types,
obligations, defaults, constructor dependencies or initialization. `Core` remains
dependency-free and performs no I/O or evaluation.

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
before a link is emitted; stale selected-interface metadata cannot invent a
destination. Unresolved links and literal Markdown remain readable. The legacy
`Analysis::hover` String API remains available; the wire representation is
Markdown with separately fenced Fipe code.
`Analysis::definitions_at(host, offset)` includes checked documentation tails;
`targets_at` retains resolver identities for references and head/alias rename.
Field rename remains unsupported.
