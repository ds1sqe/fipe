#!/usr/bin/env bash
# The same bounded checks run locally and in Actions; installation is not a mode.
set -euo pipefail
cd "$(dirname "$0")/.."

mode=${1:?usage: scripts/ci.sh quality|linux|vm|features|package [debug|release]}
profile=${2:-debug}
case "$profile" in
    debug) profile_arg= ;;
    release) profile_arg=--release ;;
    *) echo "unknown profile: $profile" >&2; exit 2 ;;
esac
source scripts/lib.sh
pipeline=(fipe-{base,hir,value,mir,embed,ast,lex,parse,format,semantic,lowering,capture}
          fipe-{compile,vm,check,library,session,analysis,host-contract,admit})

# The outside fixture pins Core by version. Each check supplies its own
# sibling core directory (checkout or freshly unpacked archive).
env_consumer() {
    cp -R tests/fixtures/env-host "$1/consumer"
    cp "$1/consumer/Cargo.toml.in" "$1/consumer/Cargo.toml"
    cat >>"$1/consumer/Cargo.toml" <<'TOML'

[patch.crates-io]
fipe = { path = "../core" }
TOML
}
expect_rejection() {
    text=$1
    shift
    log=$(mktemp)
    if cargo_ci "$@" >"$log" 2>&1; then
        cat "$log"
        rm -f "$log"
        echo "expected rejection: $text" >&2
        exit 1
    fi
    cat "$log"
    if ! grep -F -- "$text" "$log" >/dev/null; then
        rm -f "$log"
        echo "missing intended rejection: $text" >&2
        exit 1
    fi
    rm -f "$log"
}

identity
case "$mode" in
    quality)
        bash scripts/check.sh
        ;;
    linux)
        if [ "$(rustc +1.98.1 -Vv | sed -n 's/^host: //p')" != x86_64-unknown-linux-gnu ]; then
            echo 'linux mode requires x86_64-unknown-linux-gnu' >&2
            exit 2
        fi
        "${FIPE_CLANG:-clang-23}" --version
        cc --version
        fetch
        cargo_ci fetch --manifest-path adaptor/host/ffi/tests/providers/Cargo.toml --locked
        # --no-fail-fast: one failing binary must not hide the later ones.
        cargo_ci test --workspace --locked --offline --no-fail-fast \
            ${profile_arg:+"$profile_arg"}
        FIPE_BACKEND=llvm cargo_ci test -p fipe-codegen-x64-elf --test equivalence \
            --locked --offline ${profile_arg:+"$profile_arg"}
        cargo_ci test --manifest-path adaptor/host/ffi/tests/providers/Cargo.toml \
            --test c_rust --locked --offline ${profile_arg:+"$profile_arg"}
        # This rehearses source-built processes, not final installed archives.
        (
            test -z "${CARGO_BUILD_TARGET:-}"
            unset PYTHONOPTIMIZE
            timeout --kill-after=5s 600s cargo +1.98.1 build \
                -p fipe -p fipe-repl -p fipe-dap \
                --locked --offline ${profile_arg:+"$profile_arg"}
            process_bin=$(python3 -c \
                'import os,sys; print(os.path.abspath(sys.argv[1]) + "/" + sys.argv[2])' \
                "${CARGO_TARGET_DIR:-$PWD/target}" "$profile")
            work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fipe-process-${profile}.XXXXXX")
            trap 'rm -rf -- "$work"' EXIT
            mkdir -p "$work/drivers" "$work/Documentation/examples" \
                "$work/tests/fixtures/host" "$work/tests/fixtures/traces"
            cp client/repl/tests/pty.py language-support/dap/tests/installed.py "$work/drivers/"
            cp Documentation/examples/02-outcomes.fipe "$work/Documentation/examples/"
            cp tests/fixtures/traces/02-outcomes.txt "$work/tests/fixtures/traces/"
            for module in commands cli config fs sys text; do
                cp "tests/fixtures/host/$module.fipe" "$work/tests/fixtures/host/"
            done
            printf 'Source-built process rehearsal: profile=%s source=%s cwd=%s\n' \
                "$profile" "$(git rev-parse HEAD)" "$work"
            for command in fipe fipe-repl fipe-dap; do
                test -f "$process_bin/$command" && test -x "$process_bin/$command"
            done
            sha256sum "$process_bin/fipe" "$process_bin/fipe-repl" \
                "$process_bin/fipe-dap" > "$work/binary-sha256.txt"
            cat "$work/binary-sha256.txt"
            timeout --kill-after=5s 10s "$process_bin/fipe" --version
            timeout --kill-after=5s 10s "$process_bin/fipe-dap" --version
            cd "$work"
            sha256sum drivers/*.py Documentation/examples/02-outcomes.fipe \
                tests/fixtures/host/*.fipe tests/fixtures/traces/02-outcomes.txt \
                > fixture-sha256.txt
            stat -c '%a %n' drivers/*.py Documentation/examples/02-outcomes.fipe \
                tests/fixtures/host/*.fipe tests/fixtures/traces/02-outcomes.txt \
                > fixture-modes.txt
            timeout --kill-after=5s 120s python3 drivers/pty.py "$process_bin/fipe-repl"
            timeout --kill-after=5s 120s python3 drivers/pty.py \
                --cli-interactive "$process_bin/fipe"
            timeout --kill-after=5s 60s python3 drivers/pty.py --cli "$process_bin/fipe"
            timeout --kill-after=5s 210s python3 drivers/installed.py \
                --binary "$process_bin/fipe-dap" --root "$work"
            sha256sum --check fixture-sha256.txt
            sha256sum --check binary-sha256.txt
            stat -c '%a %n' drivers/*.py Documentation/examples/02-outcomes.fipe \
                tests/fixtures/host/*.fipe tests/fixtures/traces/02-outcomes.txt \
                > fixture-modes-after.txt
            cmp fixture-modes.txt fixture-modes-after.txt
            printf 'PASS source-built process rehearsal: %s\n' "$profile"
        )
        ;;
    vm)
        fetch
        cargo_ci build -p fipe -p fipe-lsp -p fipe-dap \
            --locked --offline ${profile_arg:+"$profile_arg"}
        # A run is long: every later step runs, and the mode fails at the end.
        failed=
        cargo_ci test -p fipe --no-default-features --locked --offline \
            --no-fail-fast ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  fipe without default features'
        cargo_ci test -p fipe-repl-core -p fipe-lsp -p fipe-dap \
            "${pipeline[@]/#/-p}" -p fipe-program \
            --locked --offline --no-fail-fast ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  editor tools and pipeline'
        # Host run.rs has Unix-only source; the CLI tests include native runs.
        cargo_ci test -p fipe-host --test declarations --test admission_callers \
            --test admission_transfer --locked --offline --no-fail-fast \
            ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  fipe-host'
        cargo_ci test -p fipe-host-runner --lib --locked --offline \
            --no-fail-fast ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  fipe-host-runner'
        cargo_ci test -p fipe --test tour --test dogfood \
            --locked --offline --no-fail-fast ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  tour and dogfood'
        for test in repl::the_repl_shows_values_and_performs_effects_through_the_std_host \
            commands::check_exits_by_the_worst_file \
            native::native_build_rejects_unsupported_hosts_before_effects \
            repl::repl_eof_drains_trailing_input_and_effects_without_quit; do
            # Cargo exits 0 when the name matches no test.
            log=$(mktemp "${TMPDIR:-/tmp}/fipe-cli-exact.XXXXXX")
            cargo_ci test -p fipe --test cli --locked --offline \
                ${profile_arg:+"$profile_arg"} "$test" -- --exact | tee "$log" &&
                grep -q '^test result: ok\. 1 passed;' "$log" || {
                echo "$test: expected one test to run and pass" >&2
                failed+=$'\n  '"$test"
            }
            rm -f -- "$log"
        done
        cargo_ci run -p fipe --no-default-features --example embed_checked --locked --offline ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  example embed_checked'
        cargo_ci run -p fipe --no-default-features --example custom_host_checked --locked --offline ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  example custom_host_checked'
        cargo_ci run -p fipe --no-default-features --example custom_host_at_call --locked --offline ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  example custom_host_at_call'
        cargo_ci run -p fipe --no-default-features --example embed --locked --offline ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  example embed'
        cargo_ci run -p fipe --no-default-features --example custom_host --locked --offline ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  example custom_host'
        cargo_ci run -p fipe --no-default-features --example minimal_host --locked --offline ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  example minimal_host'
        cargo_ci run -p fipe --no-default-features --example checkpoint --locked --offline ${profile_arg:+"$profile_arg"} ||
            failed+=$'\n  example checkpoint'
        if [ -n "$failed" ]; then
            echo "failed steps:$failed" >&2
            exit 1
        fi
        ;;
    features)
        fetch
        cargo_ci check -p fipe-host-runtime --no-default-features --locked --offline
        # Runner-less lib and tests: an unfulfilled dead-code expectation fails.
        RUSTFLAGS="-D warnings" cargo_ci check -p fipe-host-runtime --no-default-features --lib --locked --offline
        RUSTFLAGS="-D warnings" cargo_ci check -p fipe-host-runtime --no-default-features --all-targets --locked --offline
        RUSTFLAGS="-D warnings" cargo_ci check -p fipe-host-runtime --lib --locked --offline
        RUSTFLAGS="-D warnings" cargo_ci check -p fipe-host-runtime --all-targets --locked --offline
        RUSTFLAGS="-D warnings" cargo_ci check -p fipe-host-runtime --features test-support --lib --locked --offline
        RUSTFLAGS="-D warnings" cargo_ci check -p fipe-host-runtime --features test-support --all-targets --locked --offline
        cargo_ci check -p fipe-host-runtime --no-default-features --features runner --locked --offline
        # Every step then runs on a copy of the machine. A machine that waits
        # for a reply takes no step: `tests/checkpoint.rs` covers it.
        RUSTFLAGS="-D warnings --cfg fipe_copy_each_step" cargo_ci test \
            -p fipe-vm -p fipe-check -p fipe-admit --lib --locked --offline --no-fail-fast
        RUSTFLAGS="-D warnings --cfg fipe_copy_each_step" cargo_ci test \
            -p fipe --no-default-features --test vm --test checkpoint --locked --offline --no-fail-fast
        for feature in native-io data; do
            expect_rejection 'the `native-io` and `data` features, on by default, are Unix only' \
                check -p fipe-host-runtime --lib --no-default-features --features "$feature" \
                --target x86_64-pc-windows-msvc --locked --offline
        done
        cargo_ci build -p fipe-repl --no-default-features --features linux --locked --offline \
            --config 'profile.dev.panic="abort"'
        expect_rejection 'enable one platform feature: `std` or `linux`' \
            check -p fipe-repl --lib --no-default-features --locked --offline
        expect_rejection 'enable exactly one platform feature: `std` or `linux`' \
            check -p fipe-repl --lib --all-features --locked --offline
        expect_rejection 'the `linux` platform is x86_64 Linux only' \
            check -p fipe-repl --lib --no-default-features --features linux \
            --target x86_64-pc-windows-msvc --locked --offline
        consumer=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fipe-no-std.XXXXXX")
        mkdir -p "$consumer/src"
        cat >"$consumer/Cargo.toml" <<TOML
[package]
name = "fipe-no-std-consumer"
version = "0.0.0"
edition = "2021"
publish = false
[workspace]
[dependencies]
fipe = { path = "$PWD", default-features = false }
fipe-repl-core = { path = "$PWD/client/repl-core" }
TOML
        cat >"$consumer/src/lib.rs" <<'RS'
#![no_std]
extern crate alloc;
pub fn boundary() -> (fipe::decl::Declarations, fipe_repl_core::Repl) {
    (fipe::decl::Declarations::new(), fipe_repl_core::Repl::new())
}
RS
        cargo_ci generate-lockfile --manifest-path "$consumer/Cargo.toml" --offline \
            --config 'resolver.incompatible-rust-versions="fallback"'
        cargo_ci check --manifest-path "$consumer/Cargo.toml" --lib \
            --target thumbv7em-none-eabihf --locked --offline
        cargo_ci tree --manifest-path "$consumer/Cargo.toml" --edges normal --locked --offline
        cargo_ci metadata --manifest-path "$consumer/Cargo.toml" --offline \
            --format-version 1 >"$consumer/metadata.json"
        python3 - "$consumer/metadata.json" "${pipeline[@]}" <<'PY'
import json, sys
packages = json.load(open(sys.argv[1]))['packages']
assert {p['name'] for p in packages} == {'fipe-no-std-consumer', 'fipe', 'fipe-repl-core', *sys.argv[2:]}
PY
        work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fipe-env-thumb.XXXXXX")
        ln -s "$PWD" "$work/core"
        env_consumer "$work"
        cargo_ci check --manifest-path "$work/consumer/Cargo.toml" --lib \
            --target thumbv7em-none-eabihf --locked --offline
        metadata=$(mktemp)
        cargo_ci metadata --no-deps --locked --offline --format-version 1 >"$metadata"
        python3 - "$metadata" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
packages = [p for p in m['packages'] if p['id'] in m['workspace_members']]
assert len(packages) == 37
assert all(p['rust_version'] == '1.98.1' for p in packages)
PY
        rm -f "$metadata"
        ;;
    package)
        target_dir=${CARGO_TARGET_DIR:-$PWD/target}
        cargo_home=${CARGO_HOME:-$HOME/.cargo}
        registry=$cargo_home/registry/src
        mkdir -p -- "$target_dir" "$cargo_home"
        # Overlapping package stages would see each other's new registry sources.
        exec 9<"$cargo_home"
        flock -x 9
        shopt -s nullglob
        before=("$registry"/-*)
        metadata=$(cargo_ci metadata --no-deps --locked --offline --format-version 1)
        work=$(mktemp -d -- "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fipe-env-package.XXXXXX")
        CARGO_BUILD_BUILD_DIR=
        cleanup_package() {
            rm -rf -- "$work" "$CARGO_BUILD_BUILD_DIR"
            python3 -c '
import json, shutil, sys
from pathlib import Path

_, _, root, *before = sys.argv
existing = set(map(Path, before))
m = json.load(sys.stdin)
members = {p["name"] + "-" + p["version"] for p in m["packages"]
           if p["id"] in m["workspace_members"]}
for path in Path(root).glob("-*"):
    if path in existing or path.is_symlink() or not path.is_dir():
        continue
    if all(p.name in members and not p.is_symlink() and p.is_dir() for p in path.iterdir()):
        shutil.rmtree(path)
    else:
        print(f"Leaving {path}: contains a foreign entry", file=sys.stderr)
' -- "$registry" "${before[@]}" <<<"$metadata"
        }
        trap cleanup_package EXIT
        CARGO_BUILD_BUILD_DIR=$(mktemp -d -- "$target_dir/ci-package.XXXXXX")
        export CARGO_BUILD_BUILD_DIR
        fetch
        cargo_ci package --workspace --locked
        archives=$work/archives
        mkdir "$archives"
        python3 -c '
import json, shutil, sys
from pathlib import Path

m = json.load(sys.stdin)
archives = Path(sys.argv[1])
packages = Path(m["target_directory"]) / "package"
members = {p["name"]: p["version"] for p in m["packages"] if p["id"] in m["workspace_members"]}
for name, version in members.items():
    stem = f"{name}-{version}"
    shutil.unpack_archive(packages / (stem + ".crate"), archives, "gztar")
    (archives / stem).rename(archives / name)
with (archives / "Cargo.toml").open("w") as manifest:
    print("[workspace]", "resolver = \"2\"", "members = " + json.dumps(sorted(members)),
          "[patch.crates-io]", sep="\n", file=manifest)
    for name in sorted(members):
        print(f"{name} = {{ path = \"{name}\" }}", file=manifest)
print(f"Compiling shipped tests for {len(members)} unpacked workspace packages")
' "$archives" <<<"$metadata"
        cp Cargo.lock "$archives/"
        # Both packed code generators drop their path-only fipe-native dev-dependency.
        cargo_ci metadata --manifest-path "$archives/Cargo.toml" --offline --format-version 1 >/dev/null
        cargo_ci test --no-run --locked --offline --workspace --manifest-path "$archives/Cargo.toml" \
            --target-dir "$CARGO_BUILD_BUILD_DIR/archive-tests"
        archive=$(python3 -c '
import json, pathlib, sys
m = json.load(sys.stdin)
core = next(p for p in m["packages"] if p["name"] == "fipe")
print(pathlib.Path(m["target_directory"]) / "package" / ("fipe-" + core["version"] + ".crate"))
' <<<"$metadata")
        mkdir "$work/core"
        tar -xzf "$archive" --strip-components=1 -C "$work/core"
        env_consumer "$work"
        for crate in "${pipeline[@]}"; do
            mkdir "$work/$crate"
            tar -xzf "${archive%/*}/$crate-${archive##*/fipe-}" --strip-components=1 -C "$work/$crate"
            printf '%s = { path = "../%s" }\n' "$crate" "$crate" >>"$work/consumer/Cargo.toml"
        done
        cmp driver/library/library/std/env.fipe "$work/fipe-library/library/std/env.fipe"
        cargo_ci test --manifest-path "$work/consumer/Cargo.toml" --locked --offline \
            --no-fail-fast
        cargo_ci run --manifest-path "$work/consumer/Cargo.toml" --locked --offline \
            --example args -- PROCESS_ONLY --not-script
        ;;
    *) echo "unknown mode: $mode" >&2; exit 2 ;;
esac
