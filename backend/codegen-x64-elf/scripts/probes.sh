#!/bin/sh
# The depgraph and unsafe probes of the backend's invariants, and the
# runtime's native libraries against `link::NATIVE_LIBS`. Prints one
# line per probe; exits 1 if any fails.
# Usage: backend/codegen-x64-elf/scripts/probes.sh  (from anywhere)
root=$(cd "$(dirname "$0")/../../.." && pwd)
fail=0
probe() { # probe LABEL: reads the probe's verdict from its exit status
    if [ "$2" -eq 0 ]; then echo "ok   $1"
    else echo "FAIL $1"; fail=$((fail + 1)); fi
}
cd "$root" || exit 1

paths_only() { # paths_only DIR [ARGS]: the normal and build tree of
    # DIR's package lists only path packages
    out=$(cd "$1" && shift && cargo tree --offline \
        -e normal,build --prefix none "$@") || return 1
    [ -n "$out" ] && ! printf '%s\n' "$out" | grep -v ' (/' | grep -q .
}

# Normal and build edges reach only path packages: none under adaptor/, runner/,
# runtime/, client/, language-support/ or backend/codegen-* for the crate;
# only path packages for the backend; only path
# packages besides what fipe-host brings for the driver and runtime.
ws=$(cargo locate-project --workspace --offline --message-format plain)
ws=${ws%/Cargo.toml}
[ -n "$ws" ] && paths_only . -p fipe --no-default-features && printf '%s\n' "$out" |
    while IFS= read -r line; do
        dir=${line##*" (/"}
        [ "$dir" != "$line" ] || exit 1
        dir=/${dir%" (*)"}
        dir=${dir%")"}
        case ${dir#"$ws"/} in
            adaptor/*|runner/*|runtime/*|client/*|language-support/*|backend/codegen-*) exit 1 ;;
        esac
    done
probe "crate: with default features off, normal and build edges reach only path packages, none under adaptor/, runner/, runtime/, client/, language-support/ or backend/codegen-*" $?
paths_only backend/codegen-x64-elf
probe "backend/codegen-x64-elf: normal and build edges reach only path packages" $?
for package in runtime/native-unit runtime/native; do
    paths_only "$package" --prune fipe-host
    probe "$package: normal and build edges reach only path packages besides what fipe-host brings" $?
done

# The crate names no backend and stays no_std.
! rg -n -t rust -i -w 'native backend|x86|elf' src/
probe "crate: src/ names no backend" $?
cargo check --locked --offline --quiet --lib --no-default-features \
    --target x86_64-unknown-none
probe "crate: no_std check" $?

# Unsafe only in the runtime's abi.rs and its test module abi_tests.rs,
# besides the crate root lint lines
# (Rust sources only: this script names the words too).
grep -q '^unsafe_code = "forbid"' Cargo.toml
probe "crate: forbids unsafe" $?
! rg -n -t rust 'unsafe|no_mangle|extern "C"' backend/codegen-x64-elf runtime/native-unit runtime/native \
    | grep -v '^runtime/native/src/abi.rs:' \
    | grep -v '^runtime/native/src/abi_tests.rs:' \
    | grep -v -x 'backend/codegen-x64-elf/src/lib.rs:[0-9]*:#!\[forbid(unsafe_code)\]' \
    | grep -v -x 'runtime/native-unit/src/lib.rs:[0-9]*:#!\[forbid(unsafe_code)\]' \
    | grep -v -x \
        'runtime/native/src/lib.rs:[0-9]*:#!\[deny(unsafe_code)\]' \
    | grep .
probe "backend/codegen-x64-elf: unsafe only in runtime/native/src/abi.rs and its tests abi_tests.rs" $?

# rustc's native-static-libs for the runtime equal link::NATIVE_LIBS.
target=backend/codegen-x64-elf/target/probe-libs
(cd runtime/native && cargo clean --quiet --offline \
    --target-dir "$root/$target" -p fipe-native-runtime)
printed=$(cd runtime/native && cargo rustc --locked --offline \
    --quiet --target-dir "$root/$target" --lib --crate-type staticlib \
    -- --print native-static-libs 2>&1 \
    | sed -n 's/.*native-static-libs: //p')
listed=$(sed -n '/NATIVE_LIBS/,/;/p' backend/codegen-x64-elf/src/link.rs \
    | grep -o '"-l[^"]*"' | tr -d '"' | tr '\n' ' ' | sed 's/ $//')
echo "     rustc: $printed"
[ -n "$printed" ] && [ "$printed" = "$listed" ]
probe "runtime: native-static-libs equal link::NATIVE_LIBS" $?

if [ "$fail" -eq 0 ]; then echo "probes: all passed"
else echo "probes: $fail failed"; exit 1; fi
