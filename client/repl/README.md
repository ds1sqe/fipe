# fipe-repl

The Fipe REPL: one pump over `fipe-repl-core`, built with the `std`
platform (default) or for x86_64 Linux with no `std`
(`--no-default-features --features linux`). The package is a library,
`fipe_repl::run` with its `Options` and an optional `Host` whose
handlers answer the session's calls. The `fipe-repl` binary uses this
library. `fipe repl` ([`client/fipe`](../fipe/README.md)) runs the same
pump over the std host.

```sh
fipe-repl [--cwd <dir>] [--host <dir>] [--strict] [--budget <n>] \
  [--compile-budget <n>]
```

A blank line submits your entry unless a bracket or quote is open or a
doc comment still needs its item. The prompt `....> ` asks for another
line. A line starting with `:` is a command. Use `:help` to list commands
and `:help name` to print a name's doc and type as `:t` does.

`:undo` takes back the last accepted line and `:undo N` the last N, then
prints each one. One line is one entry, however many lines you typed, or
one `:load`. The names, types and loaded files are as they were before
those lines. A refused or failed line is already gone and does not count.
The last 20 lines are kept; asking for more takes back nothing and says
how many can be. After `:host` there are none to take back, and there is no
redo. The host is not put back: when a line made a host call, the REPL says
that what it did outside stays done. The REPL keeps the values of these
lines too: a line that prints a very large list holds it until 20 more
lines are accepted.

```text
fipe> x = 1
....>
fipe> :undo
took back: x = 1
```

A command runs as soon as it is complete. When the REPL waits for a
closing bracket or quote, the command ends on the line that closes the
last one. A newline inside a continued `:load` path is part of the file
name. The next line after a complete command is separate input, even
if a longer name exists.

Both commands print interactive errors with a catalogue label. For
example, `:q later` leaves the session open and prints this line.

```text
error[REP006] repl.extra-argument: :q takes no argument, got `later`
```

Run `fipe help error REP006` or
`fipe help error repl.extra-argument` for the explanation and fix.
Command help, a name query with no match and the notice for an already
loaded module remain ordinary replies.

An unreadable file first produces a read diagnostic. The core then
reports what the missing text means for the import or host load.
For example, an absent host file gives `REP016` followed by `REP015`.
Control characters in diagnostic fields are shown on one line.

The standalone command prints option errors on standard output and
exits with status 2. An input error also exits with status 2. The
alternative Linux program reports a memory refusal on standard error
with `REP022` and exits with status 3.

At a terminal the line is edited in place: Left, Right, Home and End
(Ctrl-A, Ctrl-E) move; Backspace, Delete, Ctrl-K, Ctrl-U and Ctrl-W
delete; Up and Down recall earlier lines; Tab completes the names in
scope, the commands, a module's members (`fs.li` to `fs.list`) and a
value's fields and members, and a second Tab lists several candidates.
The line is coloured by token class unless `NO_COLOR` is set. Ctrl-C
drops the entry; Ctrl-D on an empty line ends input. Piped input is read
as it comes, with no editing, colour or banner.

A lone Esc typed just before `O` or `[` takes the next key with it as an
escape sequence: the editor reads with no timeout.

`python3 client/repl/tests/pty.py BIN...`, from the repository root,
drives a binary through a terminal.

The driver drains trailing input at EOF, explicitly closes the REPL through its
Exit Reset, and restores terminal settings. Input errors discard partial input and
perform the closing protocol before exit code2. Ctrl-C abandons an unfinished
Start/Call, preserving an already computed terminal or Reset. A call the host
parks, such as `fipe repl`'s `sleep`, is waited out before input is read again,
so Ctrl-C during a sleep applies once the sleep is due.

The optional `Host` adapter answers synchronous scalar/data calls and immediately
acknowledges lifecycle boundaries; its only owner cleanup hook is the parking
host's `drain`, run before each Reset is acknowledged. A Host requiring
run/session resource cleanup must use a lifecycle-aware
[`fipe-repl-core`](../repl-core/README.md) driver and perform its owner actions before
acknowledging Start/End/Reset. No automatic payload cleanup or rollback is promised.

See the [support policy](../../Documentation/development.md#compatibility-and-support)
for the Rust 1.98.1 floor and platform qualification status.
The std platform is selected for Linux, Windows and both macOS architectures;
real Windows/macOS terminal qualification is pending. The exclusive linux feature
remains x86-64 Linux only and requires panic abort.

A `Host` carries the host value, its `offers` function
(`fipe_repl_core::OffersOf`) and `around`, which runs before and after each
call. A handler's `Reply::Value(Err(_))` is an ordinary recoverable language
fault; `around` returning `Err` is a fatal driver/transport failure, and one
before a call keeps the host from answering it. The CLI adapter writes its Host
output there, before and after effects. A rendering error or
fatal `around` stops later input/effects, preserves already computed End/Reset
outcomes, closes before acknowledging another Start, restores cooked mode and
exits with code 2. This is explicit disposal, not payload cleanup or rollback.

The driver issues no more writes after the first output error. This
applies both to the standalone REPL and to `fipe repl`. On the `std`
platform Rust may still try to flush its global stdout buffer during
process exit, so a buffered prompt can appear then even on exit 2.
Raw mode requires both stdin and stdout to be terminals. Cleanup applies
to observed errors; external process termination, including an inherited fatal
SIGPIPE disposition, has no restoration guarantee.

Private output tests use a direct `rustc --test` harness with std dependency
artifacts built with the dev profile's default unwind strategy; Cargo's
library test=false stays unchanged. The linux private worker remains panic abort
and links the actual main against a cfg(test) rlib with `-nostartfiles`. Test-only
workers inject failure through `run_driver`, not a separate cleanup implementation.
`pty.py --worker-std TEST_BINARY --worker-linux WORKER --cli FIPE BIN...` adds
live-terminal restoration and piped failure controls to the healthy sessions.
