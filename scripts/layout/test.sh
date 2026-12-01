#!/usr/bin/env bash
# Self-test for scripts/check-layout.sh on throwaway trees.
set -euo pipefail
check=$(cd "$(dirname "$0")/.." && pwd)/check-layout.sh
work=$(mktemp -d "${TMPDIR:-/tmp}/check-layout.XXXXXX")
trap 'rm -rf -- "$work"' EXIT

lines() { for ((i = 0; i < $1; i++)); do echo "// $i"; done; }
# A compliant tree with one listed long file and one listed inline test.
base() {
    rm -rf "$work/t" && mkdir -p "$work/t/src" "$work/t/scripts/layout" "$work/t/tests"
    cd "$work/t"
    lines 1200 > src/big.rs
    printf '#[cfg(test)]\nmod tests {\n}\n' > src/old.rs
    printf '#[cfg(test)]\nmod new_tests;\n' > src/new.rs
    printf '#[cfg(test)]\nmod tests {\n}\n' > tests/ok.rs
    echo '1200 src/big.rs' > scripts/layout/long-files.txt
    echo 'src/old.rs' > scripts/layout/inline-tests.txt
    : > scripts/layout/pagination.txt
}
expect() { # expect pass|fail name
    if CHECK_LAYOUT_ROOT="$work/t" bash "$check" --check > "$work/out" 2>&1; then got=pass; else got=fail; fi
    if [[ $got != "$1" ]]; then echo "FAIL $2: expected $1"; cat "$work/out"; exit 1; fi
}

base; expect pass "compliant tree"
base; lines 1001 > src/new_big.rs; expect fail "new 1,001-line file"
base; lines 1000 > src/at_limit.rs; expect pass "1,000-line file"
base; lines 1201 > src/big.rs; expect fail "listed file grew"
base; lines 1100 > src/big.rs; expect pass "listed file shrank"
base; printf '#[cfg(test)]\nmod tests {\n}\n' > src/fresh.rs; expect fail "new inline test module"
base; echo 'fn main() {}' > src/old.rs; expect fail "stale inline list entry"
base; lines 10 > src/big.rs; expect fail "stale long list entry"
base; echo 'src/gone.rs reason' > scripts/layout/pagination.txt; expect fail "stale pagination entry"
base; touch src/part_01.rs; expect fail "part_01.rs"
base; echo 'include!("other.rs");' > src/glue.rs; expect fail "include! of source"
base; echo 'include!(concat!(env!("OUT_DIR"), "/x.rs"));' > src/gen.rs; expect pass "include! of OUT_DIR"
echo "OK: check-layout self-test"
