#!/usr/bin/env bash
# Self-test for scripts/check-layout.sh on throwaway trees. Each rule and
# sub-rule has a case that fails if that rule is disabled.
set -euo pipefail
check=$(cd "$(dirname "$0")/.." && pwd)/check-layout.sh
work=$(mktemp -d "${TMPDIR:-/tmp}/check-layout.XXXXXX")
trap 'rm -rf -- "$work"' EXIT

lines() { for ((i = 0; i < $1; i++)); do echo "// $i"; done; }
inline_mod() { printf '%s\nmod tests {\n}\n' "${2:-#[cfg(test)]}" > "$1"; }
# A compliant tree with one listed long file and one listed inline test; the
# test locations each hold an inline module, which is allowed there.
base() {
    rm -rf "$work/t" && mkdir -p "$work/t/src/m" "$work/t/src/x/tests" "$work/t/scripts/layout" "$work/t/tests"
    cd "$work/t"
    lines 1200 > src/big.rs
    inline_mod src/old.rs
    printf '#[cfg(test)]\nmod new_tests;\n' > src/new.rs
    for f in tests/ok.rs src/x/tests/a.rs tests.rs src/m/tests.rs src/foo_tests.rs; do inline_mod "$f"; done
    echo '1200 src/big.rs' > scripts/layout/long-files.txt
    echo 'src/old.rs' > scripts/layout/inline-tests.txt
    : > scripts/layout/pagination.txt
}
expect() { # expect pass|fail name
    if CHECK_LAYOUT_ROOT="$work/t" bash "$check" --check > "$work/out" 2>&1; then got=pass; else got=fail; fi
    if [[ $got != "$1" ]]; then echo "FAIL $2: expected $1"; cat "$work/out"; exit 1; fi
}

base; expect pass "compliant tree"
# Files: 1,000 lines, counted with or without a final newline, any source dir.
base; lines 1001 > src/new_big.rs; expect fail "new 1,001-line file"
base; lines 1000 > src/at_limit.rs; expect pass "1,000-line file"
base; { lines 1000; printf '// end'; } > src/c.rs; expect fail "1,001 lines, no final newline"
base; lines 1501 > tests/t.rs; expect fail "long file in tests/"
base; mkdir -p core/src; lines 1001 > core/src/lib.rs; expect fail "long file in a new top-level dir"
base; lines 1001 > build.rs; expect fail "long root build.rs"
base; mkdir library; lines 1001 > library/x.fipe; expect fail "long .fipe file"
base; lines 1201 > src/big.rs; expect fail "listed file grew"
base; lines 1100 > src/big.rs; expect pass "listed file shrank"
base; lines 10 > src/big.rs; expect fail "stale long list entry"
base; mkdir -p tools/tree-sitter/src; lines 1500 > tools/tree-sitter/src/parser.c; expect pass "generated parser.c"
base; mkdir -p src/admission/transfer; lines 1500 > src/admission/transfer/schema.rs; expect pass "generated schema.rs"
# Tests: an inline test module outside a test location.
base; inline_mod src/fresh.rs; expect fail "new inline test module"
base; inline_mod src/fresh.rs '#[cfg(all(test, unix))]'; expect fail "cfg(all(test, ..)) module"
base; inline_mod src/fresh.rs '#[cfg(test)] // why'; expect fail "gate with a trailing comment"
base; printf '#[cfg(test)]\n#[allow(dead_code)]\npub(crate) mod tests\n{\n}\n' > src/fresh.rs; expect fail "attributes between, brace on next line"
base; printf '#[cfg(test)]\n// note\n\nmod tests {\n}\n' > src/fresh.rs; expect fail "comment and blank line before the module"
base; inline_mod src/fresh.rs '#[cfg(any(test, doc))]'; expect pass "cfg(any(test, ..)) is not a test gate"
base; inline_mod src/fresh.rs '#[cfg(all(not(test), unix))]'; expect pass "cfg(all(not(test), ..))"
base; inline_mod library.fipe; expect pass "Rust rules skip .fipe"
base; echo 'fn main() {}' > src/old.rs; expect fail "stale inline list entry"
# Pagination: each name pattern alone, directories, include!.
base; touch src/part3.rs; expect fail "numbered part"
base; touch src/foo_parts.rs; expect fail "*_parts name"
base; touch src/foo_2.rs; expect fail "numeric suffix"
base; touch src/01_intro.rs; expect fail "ordinal prefix"
base; mkdir src/foo_2; touch src/foo_2/x.rs; expect fail "paginated directory"
base; echo 'include!("other.rs");' > src/glue.rs; expect fail "include! of source"
base; echo 'include!(concat!(env!("OUT_DIR"), "/x.rs"));' > src/gen.rs; expect pass "include! of OUT_DIR"
base; echo 'src/gone.rs reason' > scripts/layout/pagination.txt; expect fail "stale pagination entry"
# Lists: no duplicate, unsorted lists.
base; echo '1200 src/big.rs' >> scripts/layout/long-files.txt; expect fail "duplicate long entry"
base; echo 'src/old.rs' >> scripts/layout/inline-tests.txt; expect fail "duplicate inline entry"
base; touch src/a_1.rs; printf 'src/a_1.rs x\nsrc/a_1.rs y\n' > scripts/layout/pagination.txt; expect fail "duplicate pagination entry"
base; inline_mod src/a.rs; printf 'src/old.rs\nsrc/a.rs\n' > scripts/layout/inline-tests.txt; expect fail "unsorted list"
# A git checkout scans tracked files only.
base; git init -q . && git add -A && lines 1001 > src/untracked.rs; expect pass "untracked file ignored"
lines 1501 > ../ext.rs; ln -s ../../ext.rs src/link.rs; git add src/link.rs; expect pass "tracked symlink skipped"
git add src/untracked.rs; expect fail "tracked long file"
echo "OK: check-layout self-test"
