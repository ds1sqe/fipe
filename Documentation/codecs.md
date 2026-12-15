# Portable codecs

| Profile | Modules |
| --- | ---: |
| `library::csv::SOURCES` | 7 |
| `library::json::SOURCES` | 8 |
| `library::yaml::SOURCES` | 10 |
| `library::codec::SOURCES` (all three) | 21 |
| `library::SOURCES` (path and JSON) | 9 |

Import `std.codec.csv`, `std.codec.json` or `std.codec.yaml`. Each profile
uses the same defining sources for its types, so aliases keep their identity.
Prepare one profile at a time. Each supplies its own `std` facade.

Each codec also supplies directly importable sources.

| Codec | Shared sources |
| --- | --- |
| CSV | `std_codec_csv_types` |
| JSON | `std_codec_json_types`, `std_codec_json_scan` |
| YAML | `std_codec_yaml_types`, `std_codec_yaml_scalars`, `std_codec_yaml_scan` |

The single-codec profiles prepare their own row. `library::codec::SOURCES`
prepares all three rows. `library::ds::JSON_SOURCES` includes the JSON row.
The default `library::SOURCES` and the Standard and None host profiles
prepare both JSON sources for every program, even if it never imports JSON.
Legacy prepares no library sources.

A program file module with the same name as a prepared source is refused.
Avoid those names in Host declarations too. Diagnostics may show a type
under the name of its defining `_types` source.

All operations consume supplied memory and return typed results. They require
no filesystem, network, FFI or Host operation. A caller-provided conversion
callback may choose its own effects; its work and schema policy belong to the
caller. Parsing and inspecting a document requires no schema or callback.

## CSV

`Row { fields: Vec<String> }` and `Table { header: Maybe<Row>, rows: Vec<Row> }`
preserve every decoded cell, ordering and empty text. `Options` requires an
ASCII tab or printable ASCII delimiter other than quote, `NoHeader` or
`FirstRow`, and `LF` or `CRLF` output. There is no dialect inference, trimming,
number inference, comment syntax or null cell. This is an explicit UTF8 dialect
inspired by RFC4180, not strict RFC4180 conformance.

Parsing accepts LF and CRLF separators, including mixed separators. A bare CR
outside a quoted cell is syntax; inside quotes it remains data. Quoted cells
preserve delimiters and physical newlines, and doubled quotes decode to one
quote. Quotes must begin at the start of a cell and close immediately before
separator/newline/EOF. Header names are nonempty distinct decoded strings. All
rows have the header's width or the first data row's width.

Empty input without a header is an empty table. `""` is one row with one empty
cell. A terminal separator does not add a row, while two terminal separators
add one empty row. A stream-leading BOM refuses; a BOM inside a quoted cell is
data. Every valid UTF8 cell scalar, including NUL and tabs that are not the
delimiter, is preserved. Encoding quotes empty cells, delimiters, quotes, CR/LF
and non-ASCII cells (including BOM), doubles quotes and emits no final newline.
A manual row with zero cells refuses `RaggedRow`; an empty manual header refuses
`EmptyHeader`. Header presence must agree with `Options`.

`parse options limits input` returns `Result<Table, ParseError>`;
`stringify options limits table` returns `Result<String, EncodeError>`.
`decode convert options limits input` and `encode convert options limits value`
apply explicit checked source callbacks. `integer limits cell` accepts strict
JSON number spelling and converts an integral value exactly to arbitrary
precision `Integer`; no float or whitespace/empty-cell coercion is involved.

Parse limits are inclusive `input_bytes`, `rows`, `fields`, `field_bytes`,
`work`; encoding replaces input with `output_bytes`. Rows and fields include
headers. Field bytes count decoded UTF8, including doubled-quote decoding.
Integer limits are inclusive `digits` and `work` checked before decimal zero
expansion. Empty zero-row tables work with zero resource limits.

## YAML Data Grammar v1

This profile parses authentic indented YAML data and deliberately does not
claim full YAML conformance. Its independent `Document` is `Null`,
`Boolean(Bool)`, `Number(String)`, `Text(String)`, `Sequence(Vec<Document>)` or
`Mapping(Vec<String * Document>)`. Mappings preserve order; keys must resolve to
text and duplicates compare decoded strings without Unicode normalization.
Numeric spelling is retained, rather than converted through floating point.

The grammar includes nested block mappings and sequences, `- key: value`
mapping entries, mixed block/flow children, nested flow `[]`/`{}`, trailing flow
commas, plain/single/double quoted scalars, separated comments, blank lines,
and one optional initial `---` and terminal `...` marker. Sibling indentation
must agree and child indentation must increase using spaces. Tabs in
indentation refuse. Source line endings are LF or CRLF; bare CR refuses.

Single quotes double a quote. Double quotes support YAML escapes including
`x`, `u`, `U` scalar escapes, rejecting invalid code points and surrogates.
Quoted multiline folding and indented plain continuations refuse
`UnsupportedMultilineScalar`. Plain colons separate mapping values only in
proper lexical context; `http://x` remains text. Quoted flow keys allow
JSON-style adjacency (`{"a":1}`), while `{a:1}` refuses implicit flow entries
and `{a:[1,2]}` refuses missing separation. Implicit mapping entries in flow
sequences and set-like flow entries refuse.

Literal `|` and folded `>` text support default clip, strip `-` and keep `+`
with auto-detected indentation. Folding preserves blank and more-indented
line breaks. Chomping retains only source breaks, never inventing a break at
EOF. CRLF content breaks decode to LF; a semantic CR uses a quoted escape.
Numeric block indentation indicators refuse `UnsupportedBlockIndent`.

Finite core scalars include the three case spellings of true/false/null,
`~`, signed decimal integers, unsigned `0o`/`0x` integers, fractional `.5` and
`1.` forms and decimal exponents. Unmatched words, dates, underscore-separated
numbers, `yes`, `no`, `on` and `off` remain text. Nonfinite core spellings refuse
`NonFinite`. `integer` accepts Number only, converts exactly and bounds digits
and work before exponent expansion, including enormous-exponent zero.

Tags, anchors, aliases, unquoted merge keys, explicit complex keys, directives,
indentless child sequences and multiple documents return distinct located
unsupported errors. No alias expansion occurs. Quoted `"<<"` and manual
mapping key `<<` are literal strings and encode quoted. Indicator characters
inside quoted or block text remain data.

Emission validates manual number grammar, duplicate keys, bounds and depth,
then writes deterministic two-space block collections; empty collections use
`[]` and `{}`. Keys and Text are quoted, booleans/null use lowercase, numbers
retain spelling, separators are LF and there is no final newline. This is
semantic data roundtrip, not preservation of comments or presentation style.

`parse limits input`, `stringify limits document`, `get key document`,
`integer limits document`, `decode convert limits input` and
`encode convert limits value` use YAML-owned nominal error types. Parse limits
are inclusive input bytes, root-one depth, nodes (including mapping keys),
maximum decoded scalar bytes and work. Encode limits replace input bytes with
output bytes. Integer limits bound decimal digits and work.

## Errors and resource scope

Parse offsets are zero-based original UTF8 bytes; physical line and
Unicode-scalar column are one-based. CRLF counts one physical break. CSV adds
one-based logical row/field ordinals including the header; quoted newlines
change physical coordinates without changing those ordinals.

Conversion paths are separate from parse locations: YAML `Field`/`Index`, CSV
`DataRow`/`Column`/`Field`, with zero-based indices and outer-to-inner order.
`DecodeError` distinguishes `ParseFailed` from `DecodeFailed`. An encoding
callback failure retains its original conversion error in `conversion=Just`;
a malformed manually constructed document/table has its own encoding reason
and `conversion=Nothing`. Generic exploration preserves unknown fields/cells;
the caller's exact-record converter must explicitly reject or preserve extras.

Logical work limits charge byte ingestion (four units per input scalar before
byte-vector creation), scanning, immutable scalar/vector copies, duplicate
comparisons, numeric conversion, validation and rendering reserves. These
bounds cover codec-owned structures, not arbitrary callback or VM work,
allocator/process memory, RSS, hard CPU preemption or physical memcpy. VM fuel
is a separate execution bound. Immutable concatenation and duplicate checks
may be quadratic. Parsing operates on bounded whole documents; independent
small-document and one-table bulk execution are not resumable streaming.
