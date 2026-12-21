# Fipe

Start with the route that matches your task. These pages describe the release
they ship with. Some APIs, including `fipe::admit`, differ from those in
`0.2.2`. Use matching source and documentation, and consult the
[compatibility and support policy](development.md#compatibility-and-support)
for the selected Rust 1.98.1 floor and platform qualification gaps.

## Guides and examples

| Your task | Start here |
| --- | --- |
| Write scripts with the standard host | [Tour](tour/README.md), then [CLI reference](../client/fipe/README.md) |
| Find a runnable script or Rust example | [Examples index](examples/README.md), including the practical dogfood scripts |
| Embed with an application-owned Host | [Practical embedding walkthrough](embedding.md), then [embedding API](api/09-embed.md) |
| Prove a run against your handlers before any effect | [Runtime admission](runtime-admission.md) |
| Choose between your Host and Standard | [Choose who performs effects](embedding.md#choose-who-performs-effects), [layer ownership](architecture.md) and [standard host](../adaptor/host/host/README.md) |
| Write or change Fipe with an agent | [Agent guidance](agents.md) and the [language specification](spec/README.md) |
| Contribute or verify a checkout | [Contributor rules](contributing.md), [development and CI](development.md), and [publishing checks](publishing.md) |

With `no_std` and `alloc`, `fipe` alone provides Core, Embed and the types
for building offers. Standard adds OS operations. The examples and owning
API chapters describe the boundary; this index does not add permission or resource
guarantees.

## Editors and tools

- [Generated Markdown API docs](../client/fipe/README.md#generate-markdown-api-documentation):
  `fipe doc FILE -o DIR` writes checked public API pages to a fresh directory.
- [Interface files](../client/fipe/README.md#write-and-check-an-interface-file):
  `fipe interface` writes the `.fipei` file of a profile's library and checks
  one against it, and `--show FILE` prints a `.fipei` file as text; it does
  not cover a program's own files, and no tool yet reads a `.fipei` to check
  a program. A Rust host loads one with `fipe_library::prepare_paired`
  ([embedding](embedding.md#prepare-supplied-source-modules)).

- [Language server](../language-support/lsp/README.md): checking, navigation and editor features;
  use the declarations matching your Host.
- [Debug adapter](../language-support/dap/README.md): current launch and Standard/trace behavior.
- [REPL](../client/repl/README.md) and [REPL core](../client/repl-core/README.md): terminal
  use or an application-driven loop without I/O.
- [Tree-sitter](../language-support/tree-sitter/README.md): syntax trees and highlighting.
- [Neovim](../language-support/editor/nvim/README.md) and [Helix](../language-support/editor/helix/README.md):
  repository editor setup.
- [Native backend](../backend/codegen-x64-elf/README.md), [LLVM backend](../backend/codegen-llvm/README.md)
  and [runtime](../runtime/native/README.md): x86-64 Linux executable tooling.
- [Experimental scalar providers](../adaptor/host/ffi/README.md) and
  [native library boundary](api/10-native-libraries.md): current checkout VM scalar
  proof and its limits, not resource or native/LLVM provider support.

Tool and editor links refer to the source repository. They do not imply those
manuals or configurations are bundled inside the Core crate archive. Each owner
records its actual platform and feature limits; selected release targets are not
claims that every platform or integration has passed qualification.

## Reference

The [specification index](spec/README.md) defines language rules;
[open decisions](spec/11-open.md) are unresolved proposals, not implemented features.
The [prelude source](../frontend/semantic/prelude/prelude.fipe) lists built-in declarations.

The API chapters follow the processing boundary:

1. [Lexing](api/01-lexer.md)
2. [Parsing](api/02-parser.md)
3. [Checking](api/07-check.md)
4. [MIR and compilation](api/08-mir.md)
5. [Embedding, sessions and execution](api/09-embed.md)
6. [Native library boundary](api/10-native-libraries.md)

The current prerelease remains experimental. Published `0.1.0` is the earlier
language; examples and APIs from it should not be mixed with this checkout.
