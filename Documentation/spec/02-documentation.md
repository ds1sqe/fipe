# Documentation structure

[Syntax](02-syntax.md#definitions) owns which module or definition receives a
documentation block. This chapter owns structure inside that block. Parsing
documentation does not execute examples, resolve names or change a signature.

## Markdown and structural entries

Documentation text preserves Markdown. Headings, emphasis, lists, tables,
ordinary links and code remain text for the presentation tool. The shared
reader extracts these concise heads outside fenced and indented code:

```text
- x: Description of x.
  Continuation of the same description.
-> Description of the result.
```

A parameter name starts with an ASCII lowercase letter or `_`, followed by
ASCII letters, digits or underscores. A space or the end of the line follows
the colon or `->`; `- x:text` and `->text` are prose. A head admits up to three
leading spaces. A description may continue on lines with two or three leading
spaces, including paragraphs separated by blank lines. Four spaces or a tab
introduces literal code. Quoted list items and other bullet forms are prose,
not parameter declarations. No `ret` or `return` parameter name is reserved.

The reader retains repeated entries in source order. Host declaration checking
continues to reject a parameter entry naming an undeclared labeled spot.
Ordinary program documentation does not impose a new signature requirement.
Return descriptions do not declare a return type.

## Parameter bodies and lambda-header presentations

Canonical definition entries remain supported. Existing heads at zero through
three leading spaces still select another parameter or return entry. Ordinary
legacy continuation lines retain their Markdown escapes and trailing spaces.
For arbitrary rich continuation, write exactly two spaces, `\ ` (a backslash
and required separator space), then the complete body row. Only this explicit
four-byte prefix is removed in the logical body. Repeat it on every rich row,
including empty rows, fenced code, nested lists and literal heads:

````fipe
## Arithmetic.

## Add four inputs.
## - x: First input.
##   \ | Column | Meaning |
##   \ |---|---|
##   \ | x | First |
## - y: Second input.
##   \ ```text
##   \ - literal: Markdown inside this body
##   \ ```
## - z: Third input.
## - w: Fourth input.
## -> Their sum.
pub blend = x y z w => x + y + z + w
````

The prefix `  \ ` is newly reserved inside an active canonical parameter entry. To retain
a previous literal row beginning that prefix, prepend the rich prefix to its
old Markdown payload. A legacy `  \[` still escapes a symbol-looking link;
`  \\server` still retains its backslashes. They are not rich introducers.
An unindented nonempty prose row ends an entry. Blank rows belong to a body
only when followed by a continuation; unrelated prose and return entries retain
their definition owner. Parameter bodies are Markdown, so their literal
`- name:` and `->` rows never introduce additional metadata.

Inside an actual lambda header, both staircase presentations are accepted:

```fipe
named =
    ## - x: First input.
    ## | - y: Second input.
    ## | | - z: Third input.
    ## | | | - w: Fourth input.
    x y z w => x + y + z + w

unnamed =
    ## First input.
    ## | Second input.
    ## | | Third input.
    ## | | | Fourth input.
    x y z w => x + y + z + w
```

On each physical header row, skip ASCII space/tab layout padding and count
leading `|` guides, skipping padding after each. If the next byte is a
backslash, remove exactly that one boundary quote and copy the entire remaining
suffix unchanged. Otherwise copy the remaining suffix. Decode every row before
reading Markdown, including rows within fences. Quote payloads beginning with
whitespace, pipes or backslashes to retain those bytes. For example,
`## | \| literal pipe` gives the second parameter a line starting with `|`;
`## | \\path` retains one leading backslash. Empty rows retain empty Markdown
lines; trailing hard-break spaces are preserved.

The first row elects the block's mode. An unquoted `- name:` head selects named
mode; names select actual parameters and guide depth is decorative. Further
unquoted heads outside decoded fences select the next named body. Quote a
literal head-looking continuation. Every other first row selects unnamed mode,
including an empty or quoted row; mode never changes midway. In unnamed mode,
guide depth selects the zero-based actual parameter slot. Repeated depth
continues that body, skipped slots are allowed, and decreasing or nonexistent
depths retain the body with a documentation warning. Physical columns never
select identity. Full Markdown, including tables, lists, quotes, indented code
and fences of any admitted length, is representable in either mode.

Trailing documentation attaches structurally to its preceding complete header
parameter. Consecutive doc rows continue that body without guide decoding:

````fipe
beside =
    x ## First input.
      ##
      ## ```text
      ## | literal pipe
      ## ```
    y ## Second input.
    z ## Third input.
    w ## Fourth input.
    => x + y + z + w
````

The next code token must continue that header. A physical blank line ends the
block and cannot silently reattach it. Return documentation stays in the
existing definition-level `->` entry. Arbitrary trailing expression docs are
not parameter docs. Module and ordinary definition prose are never staircase
decoded. The actual arm supplies parameter count, including defaulted patterns;
type-arrow counts do not count arguments of a function that returns a function.

All presentations share one logical parameter owner/body. Mixed presentations
on different parameters are accepted. Unknown names, duplicate descriptions and
inconsistent multi-arm names stay visible with separate documentation issues;
they do not change program checking, effects or runtime execution. A whole
unnamed destructured slot has an identity, but nested bindings do not become
names for the whole argument. Compatible multi-arm names may identify a slot;
incompatible arms retain prose without a guessed correspondence.
Header diagnostics use their actual arm: separate arms may each document the
same slot, and an unnamed staircase starts a new depth sequence in each arm.
Unknown named header entries are checked only against that arm's patterns.
A proven canonical shared slot covers that slot in every compatible arm, so
an additional header description of one of those actual targets is a duplicate.
Symbol links use the definition's enclosing scope and own binding (and actual
`Self`/type home), even beside a parameter; attachment adds no code bindings.
In admitted written-value declarations, explicit direct signature labels may
differ from lambda binding names. Canonical entries use declared public labels;
named header entries use actual lambda pattern names. They can identify the
same slot through distinct spellings, and crossed names remain deterministic in
their own contexts. Editor parameter help uses slot identity, so a public label cannot detach header documentation. Existing
Host canonical entries still validate against public declared spots.
Labeled function-type parameters remain declaration-only. Metadata recovery
from a partial script AST does not admit such annotations as executable script
syntax or change its existing `DeclarationForm` diagnostics.

Unknown or nonexistent header attachments in admitted declarations retain the
existing Host documentation validation boundary. Undocumented/skipped slots
remain allowed; this does not require complete parameter descriptions.

Core parsing and formatting execute no examples. Editor help consumes the same
logical bodies and source maps. Existing formatters preserve these accepted
inputs; explicit conversion options and the release default remain undecided.

## Examples and tests

A fence uses at least three backticks or tildes, with up to three leading
spaces. A closing fence uses the same character, at least the opening count,
and only whitespace afterward. Backtick-fence metadata cannot contain a
backtick. A shorter fence or a different marker inside the block is code.

The trimmed metadata `fipe` identifies an illustrative example. Exactly the
two words `fipe test` identify a doctest; whitespace between the words is
allowed, extra words do not select a test. Neither form runs while parsing,
checking ordinary code or formatting. An unclosed fence retains its code and
is marked unclosed for presentation and runner diagnostics. The explicit
`fipe test FILE` command executes selected fences in fresh original-owner
contexts. Only actual builtin Bool True passes; false, non-Bool, empty, unclosed,
checking and runtime errors fail. Normal operations never execute examples.
The command defaults to refusing Host requests; explicit Standard mode uses the
existing policy with a fresh case cwd. Its budgets are VM and per-evaluation
compile counters, not a wall-time limit or transactional effect sandbox.

Parameter heads, return heads and symbol-looking text inside a fence remain
literal code. Quoted and indented code blocks do not select doctests.

## Symbol links

Write `` [`Type`] ``, `` [`function`] `` or `` [`module.Type.field`] `` for a
symbol link. The target is an ASCII identifier or dot-separated identifier
path; its eventual resolved kind supplies the destination. Generic target
syntax is not selected. The reader retains the target and its byte range;
scope resolution is recorded separately from program resolution errors.

Module documentation resolves in the completed module scope. Definition blocks
use their owner's enclosing lexical scope, with the definition's own name in
scope. Imports, aliases, public re-exports and shadowing retain their code
meaning. An uppercase target prefers a type; a constructor is the value fallback.
`Self` identifies the current type in type/impl documentation. A type-qualified
field such as `` [`Point.x`] `` links to its declaration without reading a value;
foreign private fields and members remain inaccessible.

An unresolved link retains its spelling and a separate tooling diagnostic; it
does not make an otherwise valid program fail. Editor go-to-definition and
references recognize resolved links, and alias renames edit their exact source
segments. Code examples and ordinary inline code remain literal. Type-member
navigation follows the target's original module, including through re-exports.
Hover presents attached Markdown outside its Fipe signature/type code fence.
Resolved symbol links point to their original source when both owner and target
locations are trustworthy; unresolved links retain their spelling. Parameter
cards show the matching entry rather than unrelated definition prose. Selected
declaration file source checks also apply to these destinations.
Value-instance tails such as `` [`value.child.field`] `` follow the resolved
head's inferred nominal identity, type arguments and lexical binding. Each
segment uses the same field/member visibility and chain completion as code.
Rigid or ambiguous meanings and derived operations without a unique written
implementation remain unresolved. Failed links never change code errors, executable
dependencies, defaults or initialization. Member navigation does not add field
rename support. The explicit `fipe doc FILE -o DIR` command renders checked public API Markdown
using these identities; unknown or nonrendered destinations stay unlinked.

Plain inline code stays code. An escaped opening bracket, an image, an
ordinary Markdown link with an explicit destination or reference label, and
symbol-looking text in inline code or fenced, quoted or indented code do not
become symbol references. Inline code may span consecutive prose lines.

The shared Rust representation and offset convention are described by the
[documentation API](../api/02-documentation.md).

## Explicit formatting presentations

The `docs` formatting option accepts `entries`, `staircase`,
`staircase-named` or `beside` for the same proven parameter bodies. `preserve`
retains the existing spelling. CLI and LSP share this option and its checks;
The default is the named staircase with shared type/argument/guide columns,
value-end fields, expanded bodies and indented pipes at width100.

Explicit preserve/aligned styles retain Markdown bytes after defined transport
prefixes are removed. The shared-column style additionally soft-wraps ordinary
prose and promotes closed parameter fences above the signature in their original
order, within the same enclosing definition and file checking context. Fence
metadata/code and literal Markdown remain exact. Literal head-looking rows, tables, lists, quotes, fences, indentation,
empty rows and hard-break spaces survive. Moving a body does not add argument
bindings to its documentation scope or execute any fence.

Beside formatting puts each complete parameter on its own row and the guard/arrow
afterwards. An undocumented nonfinal row has an existing explicit line-join
backslash when required by the grammar. Both staircase forms use actual slots and
align their guides with eligible emitted parameter/type columns; columns do not
select ownership. Other selected layouts compose without changing code meaning.

Only complete, uniquely representable owner groups move. Unknown/duplicate
attachments, unavailable named spellings and incompatible shared or anonymous
identities retain their complete layout. A shared multi-arm example is not copied
into several arms. Module/definition/return prose stays in its owner and order.
When entries would become the file's initial docs, formatting inserts an empty
module block and physical blank boundary, retaining BOM/shebang/license ordering.
Physical blank rows remain boundaries; empty `##` rows remain Markdown paragraphs.

Declaration input is explicitly selected with `--declarations`, rather than
inferred from a path. Canonical declaration descriptions require public labels;
unavailable labels retain the current complete layout. A conversion does not
repair an already invalid canonical declaration name. Ordinary Script formatting
continues to use the selected actual argument identity. This input role does not
change Host admission rules.


## Generated API artifacts

The explicit `fipe doc FILE -o DIR` tool operation checks the original source
graph and renders its final public exports, rather than every syntactic `pub`.
Aliases keep introduced names and original destinations; type and constructor
identities stay separate. Private structure and implementation bodies do not
become API cards. All parameter presentations contribute the same logical prose
once, including return entries and literal illustrative/test fences. Generation
executes no entry program, Host effect or documentation example.

Generated navigation and symbol destinations must reach actual generated pages
and explicit unique anchors. Unknown, private, ambiguous and unavailable targets
remain readable without fabricated URIs. Ordinary authored Markdown links stay
literal; arbitrary linked assets are neither copied nor validated. Deterministic
ASCII page names, anchors, fresh-directory output and errors belong to the
[CLI contract](../../client/fipe/README.md#generate-markdown-api-documentation).
This operation does not choose a source formatting default.
