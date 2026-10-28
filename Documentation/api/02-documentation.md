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
member tail can be navigated; the editor currently leaves that tail unresolved.
