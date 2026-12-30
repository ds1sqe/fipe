# fipe-host-runner

This crate loads Fipe scripts and runs them on the [std host](../../adaptor/host/host/README.md).
Import `fipe_host_runner::HostRun` to call `run`, `run_trusted`, `dispatch`
or `with_cache` on a `fipe_host::Host`. Use `load_checked` and `run` to
prove a script before its first effect. The trusted path uses `load`
and `run_trusted`.

Import `fipe_host_runner::PrepareProfile` to prepare a library, parse its
modules or check its declarations on a `fipe_host::SourceProfile`. The
`Graph` and `File` types retain source text for tools. The `cache` module
stores checked entries under a private directory. It works on Unix;
elsewhere `Cache::at` refuses every directory with `CacheError::Unsafe`,
because the owner cannot be checked there. `load_checked_cached`
reads a script's check from there in every profile. It checks the script
again when the script, a file, the library, the host declarations or the
build is another one, and when an entry is missing or damaged.

`LoadError::entry` returns the first reason in load order. A check
list retains each `Diagnostic::entry` alongside its labelled `message`.
Use the original `Diagnostic::path` or `File::path()` to find a source.
For a diagnostic line, `fipe_host::display_path` shows controls, line
separators and bytes outside UTF-8 as escapes. It doubles backslashes,
except on Windows, where they separate names.
Load, admission and cache errors use this spelling for their paths.

For host input, `read_for_run` returns a typed `Refusal`. The `input` and
`read_input` functions still give the reason as plain text.

`Refusal::InputSpot` leaves the stream unread. `Refusal::InputRead`
retains the stream's message, even after a partial read.
`Refusal::InputUtf8` follows a complete read for a text spot.
An admission refusal keeps its own catalogue entry. The command
`fipe help error HST007` explains a read error.
