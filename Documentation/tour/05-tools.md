# The tools

```sh
fipe run FILE [--budget N] [--allow-write DIR]... [-- ARG...]
fipe check FILE...
fipe repl [--strict] [--budget N] [--compile-budget N] [--allow-write DIR]...
fipe build FILE -o EXE [--runtime LIB]
fipe interface --package NAME --export PATH... -o FILE
fipe interface --check FILE --package NAME --revision N
fipe interface --show FILE
fipe help
fipe help error [ID|CODE]
```

`check` checks files without running them, exit 0 when all check.
`run` is the tour's runner. It proves the whole run against the std
host before the first effect ([runtime admission](../runtime-admission.md)),
so a script it cannot prove exits 2 without touching anything.
`--budget N` bounds the run in the VM's units, so a recursion that
never ends Faults instead of hanging.

If `check` reports `error[TYP004] type.mismatch`, run `fipe help error TYP004`
or `fipe help error type.mismatch` to see why the types must agree and how
to fix the mismatch. Run `fipe help error` to list the diagnostic families.

## An interface file

`fipe interface` writes a `.fipei` file, the public interface of a library
paired with its sources, and checks one. It covers the libraries a profile
holds (`--host-profile standard`, or `none`), not a program's own files, and
no tool yet reads a `.fipei` to check a program.
Unlike `run`, `check` and `doc`, this command defaults to `standard`, because
`legacy` has no library to describe. A write and a check:

```sh
fipe interface --package std --export std.path.join --export std.path.parse -o std.fipei
fipe interface --check std.fipei --package std --revision 1
fipe interface --check std.fipei --package std --revision 2
```

The first two print nothing and exit 0. The third prints this line to
standard error and exits 1:

```text
std.fipei: error[ART019] artifact.pair-revision: interface revision differs from the one asked for
```

`fipe interface --show std.fipei` prints the file as plain text: the package,
its revision, each source with its digest, and each export with its kind,
documentation and declaration text, reading nothing but the file
([CLI reference](../../client/fipe/README.md#show-an-interface-file)).

## The REPL

`fipe repl` takes lines; an entry ends at a blank line, and its value
is shown in the language's spelling. `:help` lists the commands,
`:help NAME` a name's doc and type, `:t` the last line's type, `:r` what
a name resolves to. Host calls run for real, on the std host, with the
same write roots as `run`.

```text
fipe> ls ./ | map (e => e.name)

["notes.txt", "wc.fipe"]
fipe> :t ls
```

## Executables

`fipe build wc.fipe -o wc --runtime libfipe_native_runtime.a` compiles the
script with the native backend into an x86-64 Linux executable. Run
without a host pipe, it answers through the std host in the process:
the same bytes and exit code as `fipe run` gives once it admits the
script, its own arguments as
`cli.args`, `FIPE_ALLOW_WRITE` as the further write roots. The runtime
archive is built from `runtime/native`.

## The editor

`language-support/editor/nvim` is a Neovim module; `language-support/editor/helix` the Helix
settings. Both run the language server (`language-support/lsp`): diagnostics on
each change, go to definition, references, hover with docs and
inferred types, completion of names, members and flags, signature help
after a command, document and workspace symbols, inlay hints with each
binding's scheme, code actions (a missing `use`, an annotation, the
checker's own quick fixes), rename and formatting.

The debug adapter (`language-support/dap`) runs a script live on the std host
under nvim-dap: a breakpoint on a line, `next` across the stages of a
pipe, the scopes of the stop (locals, the pipe's `in` and `out`, the
host calls so far) and the output as it is written.

## Where to go next

The [specification](../spec/README.md) states each rule; its
[open questions](../spec/11-open.md) list what is proposed and not yet
ruled, among them the prelude's breadth and the host's entry fields,
both raised by the scripts this tour is built on.
