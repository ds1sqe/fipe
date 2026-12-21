# fipe-native

The `fipe-native build` command compiles Fipe source to an x86-64 Linux
object or executable. See the [build instructions](../../backend/codegen-x64-elf/README.md#build)
for the runtime archive and command options. The library exposes the
native unit and host IPC formats through `fipe_native::codec`.

For an executable, the build puts the temporary object in a new
directory under the output's parent. If the directory or file path
would be too long, the build tries `TMPDIR`, then a shorter path to
the parent through `/proc` on Linux.
Only an object name too long on its own becomes `x.o`. The executable
keeps its chosen name. With `--object` the command writes directly
to the path given by `-o`, replacing an existing file.

Build the tools and runtime and read the host pipe with the exact same
Fipe revision. Frames and replies carry no version. In particular, a
`Done` frame from a different revision may decode as a different fault
without any error.

## Diagnostics

Use `fipe help error NAT003` or `fipe help error native.tag` to read
the entry for a tag that does not fit the field. In Rust, call
`codec::Error::entry` or `kind` to inspect the cause and `diagnostic`
to print the label and detail together. The build and reconstruction
functions returning strings already include the labels.

In `fipe-native` diagnostics, a backslash in an argument appears as
`\\`. A line feed appears as `\n`, a carriage return as `\r` and a tab
as `\t`. For example, `a\n/math.fipe` has a line feed in the directory
name, while `a\\n/math.fipe` has a backslash followed by `n`.
Other controls and line separators use Unicode escapes such as
`\u{85}` for U+0085.
A byte outside UTF-8 appears as `\x` and two hex digits. In
`'café "book"\xff'` the last byte is FF.
The command puts single quotes around an empty argument or one with
a space or apostrophe, and writes an apostrophe as `\'`. Both
`fipe-native build` and `fipe build` use this spelling for the output
path in `NAT034` and `NAT036`. Pass the original names to the commands.

Callers matching `codec::Error` exhaustively need four more variants.
`RepeatedHost`, `RepeatedFile`, `RepeatedPrepared` and `RepeatedEntry`
carry the original repeated name. A prepared source keeps the library
label `LIB002`. The name in a diagnostic quotes control characters.

`Unit::decode` reads the source rows. Compiling the unit checks for
the entry, its first row whatever its name, then repeated host and file
names. A host file named `main` is an ordinary name.
`Envelope::decode` checks the end of the input before looking for
repeated host, file and prepared sources in that order. A host list
includes `commands`. A cache entry name is checked for a repeat after
reading its value.

`rebuild` checks the stored fingerprint. A legacy unit records the
program fingerprint. An envelope also covers its contents, including
comments. A different stored number alone can give `NAT014`. After
admission the runtime compares the admitted and rebuilt program
fingerprints. See `fipe help error NAT014`.

## Checked input

The native commands check the program before emission. With resource
declarations, the checker determines whether execution can use ordinary
values, data supplied by supported host members or resources at closed
positions. A checked executable can use those resources on the admitted
in-process host. The pipe refuses that route at startup. A host result
with an open resource position can prevent native output. Raw MIR,
`Unit::new` and `Unit::compile` refuse any resource declarations, even
unused ones.

Genuine `Value::Resource` values are also refused by `codec::Frame::encode` and
`codec::encode_reply` with `Error::Opaque`. This includes resources inside
containers, function captures or filled arguments, and shown values that would
otherwise become function placeholders. The preflight borrows values, walks
iteratively and expands each shared allocation once; it does not add resource
transport or promise a global work budget, arbitrary-depth encoding or stack-safe
destruction of every input value.


## Bounded replies

`codec::MAX_REPLY_BYTES` is 64 MiB of encoded Host reply payload, excluding its
eight-byte framing prefix. `encode_reply` accepts exactly that size and returns
`Error::TooLong(actual_bytes)` for larger replies before the caller can send a
header. This new public enum variant requires exhaustive callers to update their
matches; previously unbounded large replies must be reduced or chunked through
application operations. The check follows serialization, so it is not a general
encoder allocation quota. Slice-only decoding, runtime-to-Host frames and
in-process Standard behavior are unchanged.

An excessive incoming length is refused before runtime allocation/body reads.
For an incomplete exchange or a codec refusal, the runtime prints the first
cause, makes no further pipe writes and exits 2 without a `Done` frame.
Close both ends and reap the child under a deadline if a write stops
early. A complete error reply or a complete value of the wrong type
still gives a `RUN008` fault, a `Done` frame and status 1.

## Finite float payloads

Serialized `F32` and `F64` values must be finite, as required by the language.
The shared codec refuses NaN and either infinity as `Error::Malformed` when
encoding or decoding an actual float leaf, including nested data and frame
arguments, environment, lines, and results. Previously accepted nonfinite
wire bits now refuse; finite bit patterns, signed zero and subnormals retain
the same bytes. The runtime reports a nonfinite reply as `NAT004` and exits
2 without `Done`.

Rust producers can use `fipe::value::float::Float::F32(number).finite()` or
`fipe::value::float::Float::F64(number).finite()` to construct a checked `Value`;
failure is `Reason::NotFinite`. This does not
change the contract of raw Rust `Value` producers or add a scan of opaque
function captures, a valid-value fee, a new tag, or resource transport. FFI's
separate scalar conversion already rejects nonfinite `F64` values.
