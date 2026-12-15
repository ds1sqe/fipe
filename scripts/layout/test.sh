#!/usr/bin/env bash
# Self-test for scripts/check-layout.sh on throwaway trees. Each rule and
# sub-rule has a case that fails if that rule is disabled.
cleanup() {
    local status=$?
    if [[ -n $work ]]; then rm -rf -- "$work" || status=$?; fi
    if (( status )); then
        echo "See Documentation/development.md#verify-a-change" >&2
    fi
    exit "$status"
}
work=
trap cleanup EXIT
set -euo pipefail
scripts=$(cd "$(dirname "$0")/.." && pwd)
check=$scripts/check-layout.sh
filter=$scripts/layout/free-nesting.py
work=$(mktemp -d "${TMPDIR:-/tmp}/check-layout.XXXXXX")
cases=0

lines() { for ((i = 0; i < $1; i++)); do echo "// $i"; done; }
inline_mod() { printf '%s\nmod tests {\n}\n' "${2:-#[cfg(test)]}" > "$1"; }
# Keep a compliant tree with one listed long file and one listed inline module.
mkdir -p "$work/base"
cd "$work/base"
mkdir -p src/m src/x/tests src/new scripts/layout tests
printf 'mod %s;\n' m x new > src/lib.rs
echo '#[cfg(test)] mod foo_tests;' >> src/lib.rs
echo '#[cfg(test)] mod tests;' > src/m.rs
echo '#[cfg(test)] mod tests;' > src/x.rs
echo 'mod a;' > src/x/tests/mod.rs
touch src/new/new_tests.rs
lines 1200 > src/big.rs
inline_mod src/old.rs
printf '#[cfg(test)]\nmod new_tests;\n' > src/new.rs
for f in tests/ok.rs src/x/tests/a.rs tests.rs src/m/tests.rs src/foo_tests.rs; do
    inline_mod "$f"
done
echo '1200 src/big.rs' > scripts/layout/long-files.txt
echo 'src/old.rs' > scripts/layout/inline-tests.txt
: > scripts/layout/pagination.txt

base() {
    rm -rf "$work/t"
    cp -R "$work/base" "$work/t"
    cd "$work/t"
}
show_failure() {
    cat "$work/out"
    exit 1
}
# Each diagnostic must point to its own section, even in a batch.
pointers() {
    local link="See Documentation/development.md#$1"
    awk -v link="$link" '
        /^(free-nesting: )?FAIL: / {
            count++
            if (getline <= 0 || $0 != link) exit 1
            next
        }
        /^See Documentation\/development.md#/ { exit 1 }
        END { if (!count) exit 1 }
    ' "$work/out" || { echo "Expected $link after each failure"; show_failure; }
}
expect() { # expect pass|fail name [section]
    local status=0
    CHECK_LAYOUT_ROOT="$work/t" bash "$check" --check > "$work/out" 2>&1 || status=$?
    case "$1:$status" in
        pass:0) ;;
        fail:1) pointers "$3" ;;
        *) echo "FAIL $2: expected $1, got exit $status"; show_failure ;;
    esac
    cases=$((cases + 1))
}

# Usage and input errors can come from the shell, Python or tsort.
expect_error() { # status section diagnostic command...
    local expected=$1 link="See Documentation/development.md#$2" diagnostic=$3 status=0
    shift 3
    CHECK_LAYOUT_ROOT="$work/t" "$@" < /dev/null > "$work/out" 2>&1 || status=$?
    if [[ $status != "$expected" || $(tail -n 1 "$work/out") != "$link" ]] ||
        ! grep -Fq "$diagnostic" "$work/out"; then
        echo "Expected exit $expected, '$diagnostic' and final line '$link'"
        show_failure
    fi
    cases=$((cases + 1))
}

base; expect pass "compliant tree"
expect_error 2 ratchet-lists 'usage:' bash "$check" --bad
expect_error 1 clippy 'missing.txt' python3 "$filter" missing.txt .
base; echo invalid > scripts/layout/long-files.txt
expect_error 1 ratchet-lists "long-files.txt: missing path in 'invalid'" bash "$check" --check
base; lines 1001 > src/big.rs
for ceiling in '1001+scan_status' '1+' '08' '1/0'; do
    echo "$ceiling src/big.rs" > scripts/layout/long-files.txt
    expect_error 1 ratchet-lists "invalid ceiling '$ceiling'" bash "$check" --check
done
base; printf '\377' > src/bad.rs
expect_error 1 test-files 'src/bad.rs:' bash "$check" --check

# An invalid graph must not hide failures reported before tsort runs.
base
touch src/orphan_tests.rs
echo invalid > scripts/layout/module-edges.txt
expect_error 1 module-edges 'tsort:' bash "$check" --check
grep -A1 '^FAIL: src/orphan_tests.rs has no mod declaration' "$work/out" |
    grep -Fxq 'See Documentation/development.md#test-files' ||
    { echo "Lost the earlier test file failure or its link"; show_failure; }

# Files: 1,000 lines, counted with or without a final newline, any source dir.
base; lines 1001 > src/new_big.rs; expect fail "new 1,001-line file" file-size
base; lines 1000 > src/at_limit.rs; expect pass "1,000-line file"
base; { lines 1000; printf '// end'; } > src/c.rs; expect fail "1,001 lines, no final newline" file-size
base; lines 1501 > tests/t.rs; expect fail "long file in tests/" file-size
base; mkdir -p core/src; lines 1001 > core/src/lib.rs
expect fail "long file in a new top-level dir" file-size
base; lines 1001 > build.rs; expect fail "long root build.rs" file-size
base; mkdir library; lines 1001 > library/x.fipe; expect fail "long .fipe file" file-size
base; lines 1001 > library.fipi; expect fail "long .fipi file" file-size
base; lines 1201 > src/big.rs; expect fail "listed file grew" file-size
base; lines 1100 > src/big.rs; expect pass "listed file shrank"
base; lines 10 > src/big.rs; expect fail "stale long list entry" file-size
base; mkdir -p language-support/tree-sitter/src; lines 1500 > language-support/tree-sitter/src/parser.c
expect pass "generated parser.c"
base; mkdir -p driver/admit/src/admit/transfer/source; lines 1500 > driver/admit/src/admit/transfer/source/schema.rs
expect pass "generated schema.rs"
base; mkdir -p tools/target; lines 1001 > tools/target/output.rs; expect pass "find prunes target"

# Run the gate fixtures together and compare every diagnostic with its expected path.
base
gate() {
    local file=src/$2.rs
    inline_mod "$file" "$3"
    if [[ $1 == fail ]]; then echo "$file" >> "$work/expected"; fi
    cases=$((cases + 1))
}
gate fail simple '#[cfg(test)]'
gate fail first '#[cfg(all(test, unix))]'
gate fail last '#[cfg(all(unix, test))]'
gate fail either '#[cfg(any(test, x))]'
gate fail negated '#[cfg(not(test))]'
gate fail nested '#[cfg(all(not(test), unix))]'
gate fail trailing '#[cfg(test)] // why'
gate fail wrapped '#[cfg(all(
    test,
    feature = "native-io",
    target_os = "linux",
    target_arch = "x86_64"
))]'
gate pass conditional '#[cfg_attr(test, allow(dead_code))]'
gate pass feature '#[cfg(all(feature = "test-x", unix))]'
gate pass testing '#[cfg(testing)]'
gate pass comment '#[cfg(unix /* test */)]'
gate pass same_line_fn '#[cfg(test)] fn f() {}'
gate pass next_line_fn $'#[cfg(test)]\nfn f() {}'
gate pass declaration $'#[cfg(test)]\nmod declared\n;'
gate fail spaced $'#[cfg(test)]\n// note\n'
gate fail decorated $'#[cfg(test)]\n#[allow(\n    dead_code\n)]\n/// docs'
gate fail quoted_bracket $'#[cfg(test)]\n#[doc = "bracket ]"]\n/* outer\n/* nested */ comment */'
gate fail brackets $'#[cfg(test)]\n#[custom([a, b])]'
gate pass raw_string $'const S: &str = r#"\n#[cfg(test)] mod fake {}\n"#;'
status=0
CHECK_LAYOUT_ROOT="$work/t" bash "$check" --check > "$work/out" 2>&1 || status=$?
[[ $status == 1 ]] || show_failure
pointers test-files
awk -F '[: ]+' '/^FAIL:/ { print $2 }' "$work/out" | LC_ALL=C sort > "$work/actual"
diff -u <(LC_ALL=C sort "$work/expected") "$work/actual" || show_failure
base
printf '#[cfg(test)]\n#[allow(dead_code)]\npub(crate) mod tests\n{\n}\n' > src/fresh.rs
expect fail "brace on next line" test-files
printf '#[cfg(test)]\npub(crate) mod tests {}\n' > src/fresh.rs
expect fail "restricted visibility" test-files
printf '#[cfg(test)] pub(in crate::a) mod tests {}\n' > src/fresh.rs
expect fail "same-line gate and module" test-files
base; mkdir src/unittests; inline_mod src/unittests/a.rs; expect fail "unittests is production" test-files
base; inline_mod library.fipe; expect pass "Rust rules skip .fipe"
base; echo 'fn main() {}' > src/old.rs; expect fail "stale inline list entry" test-files

# Test sources omitted from the build id must be reachable only with test on.
base
expect pass "direct and inherited test gates, including x/tests/a.rs"
sed -i 's/#\[cfg(test)\] mod foo_tests;/mod foo_tests;/' src/lib.rs
expect fail "ungated mod foo_tests" test-files
grep -Fq 'FAIL: src/foo_tests.rs is reachable without a test gate' "$work/out"
base
echo 'mod tests;' > src/x.rs
expect fail "ungated ancestor" test-files
grep -Fq 'FAIL: src/x/tests/a.rs is reachable without a test gate' "$work/out"
base
echo '#[path = "foo_tests.rs"] mod other;' >> src/lib.rs
expect fail "ungated path alias" test-files
base
sed -i 's/cfg(test)/cfg(not(test))/' src/lib.rs
expect fail "negated test gate" test-files
base
echo '#[cfg(any(test, unix))] #[path = "foo_tests.rs"] mod other;' >> src/lib.rs
expect fail "gate also enabled in production" test-files
base
echo '#[cfg(all(unix, not(not(test))))] #[path = "foo_tests.rs"] mod other;' >> src/lib.rs
expect pass "compound test gate"
base
mkdir -p src/outer/inner
echo 'mod outer;' >> src/lib.rs
echo 'mod inner { #[cfg(test)] mod leaf_tests; }' > src/outer.rs
touch src/outer/inner/leaf_tests.rs
expect pass "nested inline module in a non-mod.rs file"
base
touch src/orphan_tests.rs
echo 'macro_rules! unused { () => { #[cfg(test)] mod orphan_tests; } }' >> src/lib.rs
expect fail "undeclared test file" test-files
grep -Fq 'FAIL: src/orphan_tests.rs has no mod declaration' "$work/out"
for macro in include include_str include_bytes; do
    base
    printf '%s!("foo_tests.rs");\n' "$macro" > src/glue.rs
    if [[ $macro == include ]]; then
        echo 'src/glue.rs source assembly' > scripts/layout/pagination.txt
    fi
    expect fail "$macro of a test-named file" test-files
    grep -Fq 'FAIL: src/glue.rs includes test-named file src/foo_tests.rs' "$work/out"
done

# Pagination: source names and directories, include!.
base; touch src/part3.rs; expect fail "numbered part" splitting-by-meaning
base; touch src/foo_parts.rs; expect fail "*_parts name" splitting-by-meaning
base; touch src/foo_2.rs; expect fail "numeric suffix" splitting-by-meaning
base; touch src/01_intro.rs; expect fail "ordinal prefix" splitting-by-meaning
base; mkdir src/foo_2; touch src/foo_2/x.rs; expect fail "paginated directory" splitting-by-meaning
base; mkdir part2; touch part2/01-intro.fipe part2/02-interface.fipi
expect pass "numbered docs and docs-only directory"
base; echo 'include!("other.rs");' > src/glue.rs; expect fail "include! of source" splitting-by-meaning
base; echo 'include!(concat!(env!("OUT_DIR"), "/x.rs"));' > src/gen.rs
expect pass "include! of OUT_DIR"
base; printf 'include!(\n    concat!(env!("OUT_DIR"), "/x.rs"));\n' > src/gen.rs
expect pass "wrapped include! of OUT_DIR"
base; echo 'my_include!("other.rs");' > src/gen.rs
expect pass "include! word boundary"
base; echo 'src/gone.rs reason' > scripts/layout/pagination.txt
expect fail "stale pagination entry" splitting-by-meaning

# Module edges. Each spelling supplies the only evidence for its listed edge.
base
mkdir -p src/a/tests src/a/x
printf 'mod %s;\n' a b c y limits >> src/lib.rs
touch src/{a,b,c,y}.rs
edges=scripts/layout/module-edges.txt
echo 'use crate::b;' > src/a.rs
expect fail "new module edge" module-edges
echo 'a b' > "$edges"
expect pass "listed module edge"
: > src/a.rs
expect fail "stale module edge" module-edges
printf 'a b\nb c\nc a\n' > "$edges"
expect fail "cycle in listed module edges" module-edges
grep -Eq '^FAIL: module edges form a cycle: (a b c|b c a|c a b)$' "$work/out" ||
    { echo "FAIL cycle names: expected a, b and c" >&2; show_failure; }
: > "$edges"
cat > src/a.rs <<'RS'
// crate::b
/* crate::b */
/// crate::b
const S: &str = "crate::b";
const RAW: &str = r#"quoted "crate::b" text"#;
RS
for f in src/a/x_tests.rs src/a/tests.rs src/a/tests/x.rs; do
    echo 'use crate::b;' > "$f"
done
cat >> src/lib.rs <<'RS'
#[cfg(test)] #[path = "a/x_tests.rs"] mod x_tests;
#[cfg(test)] #[path = "a/tests.rs"] mod a_tests;
#[cfg(test)] #[path = "a/tests/x.rs"] mod nested_tests;
RS
echo 'use super::y;' > src/a/x.rs
echo 'use crate::alloc;' >> src/a.rs
expect pass "comments, literals, test files, local super and extern crate"

printf 'a b\na c\n' > "$edges"
echo 'use crate::{b, c::d};' > src/a.rs
expect pass "grouped use"
printf 'use crate::{\n    b::{y, d},\n    {c::d},\n};\n' > src/a.rs
expect pass "multiline nested group"
echo 'a b' > "$edges"
for code in 'pub use crate::b::X;' 'fn f() { crate::b::f() }' \
    'macro_rules! f { () => { $crate::b::f() } }' 'use super::b;'; do
    echo "$code" > src/a.rs
    expect pass "$code"
done
mv src/a.rs src/a/mod.rs
expect pass "super from mod.rs"
: > src/a/mod.rs
echo 'use super::super::b;' > src/a/x.rs
expect pass "super chain from nested file"
mv src/a/x.rs src/a/x/mod.rs
echo 'use super::super::{b::X, c};' > src/a/x/mod.rs
printf 'a b\na c\n' > "$edges"
expect pass "super chain to group from nested mod.rs"
echo 'a c' >> "$edges"
expect fail "duplicate module edge" ratchet-lists
printf 'a c\na b\n' > "$edges"
expect fail "unsorted module edges" ratchet-lists

base
mkdir -p program/hir/src
printf 'mod %s;\n' left right > program/hir/src/lib.rs
echo 'use crate::right;' > program/hir/src/left.rs
touch program/hir/src/right.rs
echo 'left right' > "$edges"
expect pass "listed edge in a second crate"
echo 'mod x_tests;' >> program/hir/src/lib.rs
touch program/hir/src/x_tests.rs
expect fail "ungated test file in a second crate" test-files
grep -Fq 'FAIL: program/hir/src/x_tests.rs is reachable without a test gate' "$work/out"
sed -i 's/^mod x_tests;/#[cfg(test)] mod x_tests;/' program/hir/src/lib.rs
echo 'mod m;' >> program/hir/src/lib.rs
expect fail "duplicate module name across crates" module-edges
grep -Fq 'module m declared in both program/hir/src/lib.rs and src/lib.rs' "$work/out" ||
    { echo "FAIL duplicate module: expected m and both crates" >&2; show_failure; }

base
mkdir -p runtime/native-unit/src
echo 'pub mod m;' > runtime/native-unit/src/lib.rs
expect pass "native driver may share a module name with the facade"

base
mkdir -p program/hir/src frontend/lex/src
echo 'pub mod shared;' > program/hir/src/lib.rs
echo 'pub mod shared;' > frontend/lex/src/lib.rs
expect fail "duplicate module name across pipeline crates" module-edges
grep -Fq 'module shared declared in both frontend/lex/src/lib.rs and program/hir/src/lib.rs' "$work/out"

# Lists: no duplicate, unsorted lists.
base; echo '1200 src/big.rs' >> scripts/layout/long-files.txt; expect fail "duplicate long entry" ratchet-lists
base; echo 'src/old.rs' >> scripts/layout/inline-tests.txt; expect fail "duplicate inline entry" ratchet-lists
base; touch src/a_1.rs; printf 'src/a_1.rs x\nsrc/a_1.rs y\n' > scripts/layout/pagination.txt
expect fail "duplicate pagination entry" ratchet-lists
base; inline_mod src/a.rs; printf 'src/old.rs\nsrc/a.rs\n' > scripts/layout/inline-tests.txt
expect fail "unsorted list" ratchet-lists
# A git checkout scans tracked files only.
base; git init -q .; git add scripts/layout src tests tests.rs
lines 1001 > src/untracked.rs; expect pass "untracked file ignored"
lines 1501 > ../ext.rs; ln -s ../../ext.rs src/link.rs; git add src/link.rs
expect pass "tracked symlink skipped"
git add src/untracked.rs; expect fail "tracked long file" file-size

# free-nesting.py on hand-written Clippy JSON; no Clippy run.
mkdir -p "$work/nest/src"
cd "$work/nest"
cat > src/lib.rs <<'RS'
fn deep() {
    x
}
pub(crate) fn outer() {
    fn inner() {
        x
    }
}
impl T {
    fn method() {
        x
    }
}
fn script() {
    let s = r#"
}
fn fake() {
"#;
    x
}
fn array() -> [u8; 2] {
    x
}
RS
nest() { # nest ok|FAILURE-WORD name list-lines hit-lines...
    local result=$1 name=$2 status=0
    printf '%s' "$3" > list
    shift 3
    for line in "$@"; do
        printf '{"reason":"compiler-message","message":{"level":"warning","rendered":"",'
        printf '"code":{"code":"clippy::excessive_nesting"},'
        printf '"spans":[{"file_name":"src/lib.rs","line_start":%s,"is_primary":true}]}}\n' "$line"
    done | python3 "$filter" list . > "$work/out" 2>&1 || status=$?
    case "$result:$status" in
        ok:0) ;;
        ok:*) echo "FAIL $name: expected pass, got exit $status"; show_failure ;;
        *:1)
            pointers clippy
            grep -q "^free-nesting: FAIL: $result" "$work/out" ||
                { echo "FAIL $name: expected $result"; show_failure; } ;;
        *) echo "FAIL $name: expected $result, got exit $status"; show_failure ;;
    esac
    cases=$((cases + 1))
}
nest ok "listed deep function" $'src/lib.rs deep\n' 2
nest unlisted "unlisted deep function" '' 2
nest stale "listed function without a hit" $'src/lib.rs deep\n'
nest ok "nested function counts toward the outer one" $'src/lib.rs outer\n' 6
nest ok "method ignored" '' 11
nest ok "braces in a raw string" $'src/lib.rs script\n' 19
nest ok "array in the signature" $'src/lib.rs array\n' 22
nest order "unsorted list" $'src/lib.rs deep\nsrc/lib.rs array\n' 2 22
nest duplicate "duplicate entry" $'src/lib.rs deep\nsrc/lib.rs deep\n' 2
status=0
echo '{"reason":"compiler-message","message":{"level":"error","rendered":"error: probe\n","code":null,"spans":[]}}' |
    python3 "$filter" list . > "$work/out" 2>&1 || status=$?
[[ $status == 1 ]] && grep -q '^error: probe$' "$work/out" ||
    { echo "FAIL compiler error: expected its rendered text"; show_failure; }
pointers clippy
cases=$((cases + 1))

# Exercise the version check without building or resolving any packages.
mkdir "$work/versions"
cd "$scripts/.."
source scripts/lib.sh
find . \( -name target -o -name tmp -o -name .git -o -name node_modules -o -samefile "$work" \) -prune -o \
    -type f \( -name VERSION -o -name 'Cargo.toml*' -o -name Cargo.lock -o -name '*.md' \
    -o -name package.json -o -name tree-sitter.json \) -print0 |
    xargs -0 cp --parents -t "$work/versions"
cd "$work/versions"
versions() { python3 "$scripts/version.py" "$1" "${version_fixtures[@]}"; }
versions --check
cases=$((cases + 1))
stale() {
    cp "$1" "$work/original"
    sed -i "$2" "$1"
    if versions --check > "$work/out" 2>&1 || ! grep -Fq "$1:" "$work/out"; then
        echo "FAIL: expected a version mismatch in $1"
        show_failure
    fi
    mv "$work/original" "$1"
    cases=$((cases + 1))
}
stale Cargo.toml '/^version = /s/"/"9/'
stale Cargo.toml '/^fipe-base = /s/"=/"=9/'
stale tests/fixtures/time-host/Cargo.toml.in '/^fipe-host-runtime = /s/"=/"=9/'
stale language-support/tree-sitter/tree-sitter.json 's/"version": "/"version": "9/'
stale tests/fixtures/env-host/Cargo.lock '/^name = "fipe"$/ { n; s/"/"9/; }'
stale Documentation/embedding.md 's/"=/"=9/'
stale README.md '/^fipe = /s/"=/"=9/'
stale README.md '/^cargo install fipe /s/--version /--version 9/'
stale README.md '/^cargo install fipe-lsp /s/--version /--version 9/'

old=$(<VERSION)
printf 'Earlier prose %s, "=%s" and "=%s".\n' "$old" "${old}0" "$old-dev" > "$work/prose"
cat "$work/prose" >> Documentation/embedding.md
echo 8.7.6-dev > VERSION
versions --write
tail -1 Documentation/embedding.md | cmp "$work/prose" -
grep -Fq 'version = "=8.7.6-dev"' Documentation/embedding.md
grep -Fxq 'fipe = "=8.7.6-dev"' README.md
grep -Fxq 'cargo install fipe --version 8.7.6-dev --locked' README.md
grep -Fxq 'cargo install fipe-lsp fipe-dap --version 8.7.6-dev --locked' README.md
cases=$((cases + 1))
echo "OK: check-layout self-test ($cases cases)"
