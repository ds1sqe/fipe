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

## Examples and tests

A fence uses at least three backticks or tildes, with up to three leading
spaces. A closing fence uses the same character, at least the opening count,
and only whitespace afterward. Backtick-fence metadata cannot contain a
backtick. A shorter fence or a different marker inside the block is code.

The trimmed metadata `fipe` identifies an illustrative example. Exactly the
two words `fipe test` identify a doctest; whitespace between the words is
allowed, extra words do not select a test. Neither form runs while parsing,
checking ordinary code or formatting. An unclosed fence retains its code and
is marked unclosed for presentation and runner diagnostics. The explicit test
runner is still under implementation.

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
interface source checks also apply to these destinations.
Value-instance tails such as `` [`value.child.field`] `` follow the resolved
head's inferred nominal identity, type arguments and lexical binding. Each
segment uses the same field/member visibility and chain completion as code.
Rigid or ambiguous meanings and derived operations without a unique written
provider remain unresolved. Failed links never change code errors, executable
dependencies, defaults or initialization. Member navigation does not add field
rename support. Generated documentation remains under implementation.

Plain inline code stays code. An escaped opening bracket, an image, an
ordinary Markdown link with an explicit destination or reference label, and
symbol-looking text in inline code or fenced, quoted or indented code do not
become symbol references. Inline code may span consecutive prose lines.

The shared Rust representation and offset convention are described by the
[documentation API](../api/02-documentation.md).
