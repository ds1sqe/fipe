# Contributing to Fipe

- **Toolchain.** Use `cargo +1.98.1` with `--locked --offline` for builds and
  tests. This checks the supported Rust floor and the dependencies in the
  committed lockfile.
- **Test scope.** Run the tests for what each change touches, then run the
  whole suite once before merging a series of related commits to check how
  the changes work together. Use the last `test result:` line for each test
  binary when counting results. See [Verify a change](development.md#verify-a-change).
- **Test storage.** Give the whole suite a disk-backed `TMPDIR` so temporary
  files do not fill a RAM-backed `/tmp`. The [worktree runner](development.md#worktrees-with-a-warm-cache)
  sets `TMPDIR` under `target/tmp`.
- **Source drift.** The native runtime checks the bytes of whole source files
  listed in [COPIED.md](../adaptor/codegen/native/runtime/COPIED.md), so even a
  comment edit can fail the drift test. Follow the [drift check](../adaptor/codegen/native/README.md#equivalence-and-drift)
  to review the copy and update its hash.
- **Rustdoc examples.** When you add an exported item or change its signature,
  include a rustdoc example beside it in the same commit. The example must
  compile and run so it checks how callers use the API. A pure move needs no
  new example.
- **Refactors.** Preserve run charges, cache store and load counts, golden
  bytes and all other test results. Adjust a size expectation only if it
  derives from `size_of` of a type the change resizes. For each adjustment,
  name the test and give the old and new values in the commit body, showing
  how the type's size change in bytes accounts for the difference.
- **Host terminology.** Use IPC for inter-process communication across the
  host boundary. A bare "Pipe" there can be mistaken for a Fipe pipeline.
- **Pre-release changes.** In an unpublished `-dev` checkout, breaking changes
  need no deprecated alias, second public path or changelog entry. The
  [compatibility policy](development.md#compatibility-and-support) defines
  what final `0.2.x` patches must preserve for existing users.
- **Commit messages.** Write in ASCII, keep every line at most 72 columns
  wide, and omit attribution trailers. This keeps the history readable in
  plain text and leaves authorship in Git's metadata.
