#!/usr/bin/env bash
# Self-test for scripts/check-layout.sh on throwaway trees. Each rule and
# sub-rule has a case that fails if that rule is disabled.
set -euo pipefail
check=$(cd "$(dirname "$0")/.." && pwd)/check-layout.sh
filter=$(cd "$(dirname "$0")" && pwd)/free-nesting.py
work=$(mktemp -d "${TMPDIR:-/tmp}/check-layout.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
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
expect() { # expect pass|fail name
    local status=0
    CHECK_LAYOUT_ROOT="$work/t" bash "$check" --check > "$work/out" 2>&1 || status=$?
    case "$1:$status" in
        pass:0) ;;
        fail:1) grep -q '^FAIL: ' "$work/out" || { cat "$work/out"; exit 1; } ;;
        *) echo "FAIL $2: expected $1, got exit $status"; cat "$work/out"; exit 1 ;;
    esac
    cases=$((cases + 1))
}

base; expect pass "compliant tree"
# Files: 1,000 lines, counted with or without a final newline, any source dir.
base; lines 1001 > src/new_big.rs; expect fail "new 1,001-line file"
base; lines 1000 > src/at_limit.rs; expect pass "1,000-line file"
base; { lines 1000; printf '// end'; } > src/c.rs; expect fail "1,001 lines, no final newline"
base; lines 1501 > tests/t.rs; expect fail "long file in tests/"
base; mkdir -p core/src; lines 1001 > core/src/lib.rs
expect fail "long file in a new top-level dir"
base; lines 1001 > build.rs; expect fail "long root build.rs"
base; mkdir library; lines 1001 > library/x.fipe; expect fail "long .fipe file"
base; lines 1001 > library.fipi; expect fail "long .fipi file"
base; lines 1201 > src/big.rs; expect fail "listed file grew"
base; lines 1100 > src/big.rs; expect pass "listed file shrank"
base; lines 10 > src/big.rs; expect fail "stale long list entry"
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
[[ $status == 1 ]] || { cat "$work/out"; exit 1; }
awk -F '[: ]+' '/^FAIL:/ { print $2 }' "$work/out" | LC_ALL=C sort > "$work/actual"
diff -u <(LC_ALL=C sort "$work/expected") "$work/actual" || { cat "$work/out"; exit 1; }
base
printf '#[cfg(test)]\n#[allow(dead_code)]\npub(crate) mod tests\n{\n}\n' > src/fresh.rs
expect fail "brace on next line"
printf '#[cfg(test)]\npub(crate) mod tests {}\n' > src/fresh.rs
expect fail "restricted visibility"
printf '#[cfg(test)] pub(in crate::a) mod tests {}\n' > src/fresh.rs
expect fail "same-line gate and module"
base; mkdir src/unittests; inline_mod src/unittests/a.rs; expect fail "unittests is production"
base; inline_mod library.fipe; expect pass "Rust rules skip .fipe"
base; echo 'fn main() {}' > src/old.rs; expect fail "stale inline list entry"

# Test sources omitted from the build id must be reachable only with test on.
base
expect pass "direct and inherited test gates, including x/tests/a.rs"
sed -i 's/#\[cfg(test)\] mod foo_tests;/mod foo_tests;/' src/lib.rs
expect fail "ungated mod foo_tests"
grep -Fq 'FAIL: src/foo_tests.rs is reachable without a test gate' "$work/out"
base
echo 'mod tests;' > src/x.rs
expect fail "ungated ancestor"
grep -Fq 'FAIL: src/x/tests/a.rs is reachable without a test gate' "$work/out"
base
echo '#[path = "foo_tests.rs"] mod other;' >> src/lib.rs
expect fail "ungated path alias"
base
sed -i 's/cfg(test)/cfg(not(test))/' src/lib.rs
expect fail "negated test gate"
base
echo '#[cfg(any(test, unix))] #[path = "foo_tests.rs"] mod other;' >> src/lib.rs
expect fail "gate also enabled in production"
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
expect fail "undeclared test file"
grep -Fq 'FAIL: src/orphan_tests.rs has no mod declaration' "$work/out"
for macro in include include_str include_bytes; do
    base
    printf '%s!("foo_tests.rs");\n' "$macro" > src/glue.rs
    if [[ $macro == include ]]; then
        echo 'src/glue.rs source assembly' > scripts/layout/pagination.txt
    fi
    expect fail "$macro of a test-named file"
    grep -Fq 'FAIL: src/glue.rs includes test-named file src/foo_tests.rs' "$work/out"
done

# Pagination: source names and directories, include!.
base; touch src/part3.rs; expect fail "numbered part"
base; touch src/foo_parts.rs; expect fail "*_parts name"
base; touch src/foo_2.rs; expect fail "numeric suffix"
base; touch src/01_intro.rs; expect fail "ordinal prefix"
base; mkdir src/foo_2; touch src/foo_2/x.rs; expect fail "paginated directory"
base; mkdir part2; touch part2/01-intro.fipe part2/02-interface.fipi
expect pass "numbered docs and docs-only directory"
base; echo 'include!("other.rs");' > src/glue.rs; expect fail "include! of source"
base; echo 'include!(concat!(env!("OUT_DIR"), "/x.rs"));' > src/gen.rs
expect pass "include! of OUT_DIR"
base; printf 'include!(\n    concat!(env!("OUT_DIR"), "/x.rs"));\n' > src/gen.rs
expect pass "wrapped include! of OUT_DIR"
base; echo 'my_include!("other.rs");' > src/gen.rs
expect pass "include! word boundary"
base; echo 'src/gone.rs reason' > scripts/layout/pagination.txt
expect fail "stale pagination entry"

# Module edges. Each spelling supplies the only evidence for its listed edge.
base
mkdir -p src/a/tests src/a/x
printf 'mod %s;\n' a b c y limits >> src/lib.rs
touch src/{a,b,c,y}.rs
edges=scripts/layout/module-edges.txt
echo 'use crate::b;' > src/a.rs
expect fail "new module edge"
echo 'a b' > "$edges"
expect pass "listed module edge"
: > src/a.rs
expect fail "stale module edge"
printf 'a b\nb c\nc a\n' > "$edges"
expect fail "cycle in listed module edges"
grep -Eq '^FAIL: module edges form a cycle: (a b c|b c a|c a b)$' "$work/out" ||
    { echo "FAIL cycle names: expected a, b and c" >&2; cat "$work/out"; exit 1; }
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
expect fail "duplicate module edge"
printf 'a c\na b\n' > "$edges"
expect fail "unsorted module edges"

base
mkdir -p program/hir/src
printf 'mod %s;\n' left right > program/hir/src/lib.rs
echo 'use crate::right;' > program/hir/src/left.rs
touch program/hir/src/right.rs
echo 'left right' > "$edges"
expect pass "listed edge in a second crate"
echo 'mod x_tests;' >> program/hir/src/lib.rs
touch program/hir/src/x_tests.rs
expect fail "ungated test file in a second crate"
grep -Fq 'FAIL: program/hir/src/x_tests.rs is reachable without a test gate' "$work/out"
sed -i 's/^mod x_tests;/#[cfg(test)] mod x_tests;/' program/hir/src/lib.rs
echo 'mod m;' >> program/hir/src/lib.rs
expect fail "duplicate module name across crates"
grep -Fq 'module m declared in both program/hir/src/lib.rs and src/lib.rs' "$work/out" ||
    { echo "FAIL duplicate module: expected m and both crates" >&2; cat "$work/out"; exit 1; }

base
mkdir -p runtime/native-unit/src
echo 'pub mod m;' > runtime/native-unit/src/lib.rs
expect pass "native driver may share a module name with the facade"

base
mkdir -p program/hir/src frontend/lex/src
echo 'pub mod shared;' > program/hir/src/lib.rs
echo 'pub mod shared;' > frontend/lex/src/lib.rs
expect fail "duplicate module name across pipeline crates"
grep -Fq 'module shared declared in both frontend/lex/src/lib.rs and program/hir/src/lib.rs' "$work/out"

# Lists: no duplicate, unsorted lists.
base; echo '1200 src/big.rs' >> scripts/layout/long-files.txt; expect fail "duplicate long entry"
base; echo 'src/old.rs' >> scripts/layout/inline-tests.txt; expect fail "duplicate inline entry"
base; touch src/a_1.rs; printf 'src/a_1.rs x\nsrc/a_1.rs y\n' > scripts/layout/pagination.txt
expect fail "duplicate pagination entry"
base; inline_mod src/a.rs; printf 'src/old.rs\nsrc/a.rs\n' > scripts/layout/inline-tests.txt
expect fail "unsorted list"
# A git checkout scans tracked files only.
base; git init -q .; git add scripts/layout src tests tests.rs
lines 1001 > src/untracked.rs; expect pass "untracked file ignored"
lines 1501 > ../ext.rs; ln -s ../../ext.rs src/link.rs; git add src/link.rs
expect pass "tracked symlink skipped"
git add src/untracked.rs; expect fail "tracked long file"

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
        ok:*) echo "FAIL $name: expected pass, got exit $status"; cat "$work/out"; exit 1 ;;
        *:1) grep -q "^free-nesting: FAIL: $result" "$work/out" ||
            { echo "FAIL $name: expected $result"; cat "$work/out"; exit 1; } ;;
        *) echo "FAIL $name: expected $result, got exit $status"; cat "$work/out"; exit 1 ;;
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
    { echo "FAIL compiler error: expected its rendered text"; cat "$work/out"; exit 1; }
cases=$((cases + 1))
echo "OK: check-layout self-test ($cases cases)"
