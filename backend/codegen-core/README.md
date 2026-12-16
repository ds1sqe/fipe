# fipe-codegen-core

The x86-64 and LLVM code generators and the native runtime use the same
operand layout for MIR calls and assignments. This crate depends on `fipe-mir`.

Both generators use `temporary` to keep intermediate files in separate
directories under the existing parent of the requested output. If the
directory path or the file path inside it would be too long, the
build tries the system temporary directory (`TMPDIR` on Unix). On Unix
the new directory has mode `0700` even with a file creation mask of
`0222`. The mask still applies to files.

If neither path works, Linux can give the output parent a shorter
absolute path through `/proc/<pid>/fd/<n>`. The build keeps that
directory open until it removes the temporary file and directory.
This last option needs `/proc` visible to the build and its tools.
Where it is unavailable, the build reports an error if neither
ordinary location works.

The tools record file names. `sum.run` gives `sum.o` and `sum.ll`, and
`..answer` gives `..o` and `..ll`. Only a file name too long on its own
or a name of `.` or `..` with an empty extension takes the short stem
`x`. An extension that cannot form a file name gives an error. The
requested output keeps its original name.

See [fipe-native](../../runtime/native-unit/README.md) for the native unit codec.
