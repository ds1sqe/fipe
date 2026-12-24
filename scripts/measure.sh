#!/usr/bin/env bash
# Print the timing table of the hot path: the measuring tests in release, the
# command-line timings of the release tools, and the output of the older
# measuring tests. See Documentation/development.md#measure-the-hot-path.
#
# Standard output is one table of tab-separated lines, nothing else:
#   info     NAME  VALUE                      the machine, the commit, the load
#   measure  ROW   SAMPLES MEDIAN LEAST MOST UNIT FIRST   (FIRST: first timed sample)
#   existing TEST  LINE                       output of an older measuring test
# Progress and the output of Cargo go to standard error.
# Needs: TMPDIR (outside /tmp, and RAM-disk-free), and the build variables of
# Documentation/development.md. It writes only below CARGO_TARGET_DIR and TMPDIR,
# uses no network, and removes its own scratch directory when it ends.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib.sh

: "${TMPDIR:?set TMPDIR to a directory that is not under /tmp}"
case $TMPDIR/ in
    /tmp/*) echo "measure.sh: TMPDIR must not be under /tmp" >&2; exit 2 ;;
esac
mkdir -p "$TMPDIR"
target=${CARGO_TARGET_DIR:-$PWD/target}
runs=10
work=$(mktemp -d "$TMPDIR/measure.XXXXXX")
trap 'rm -rf "$work"' EXIT
rows=$work/rows existing=$work/existing
: > "$rows"; : > "$existing"
say() { echo "measure.sh: $*" >&2; }
export -f cargo_ci

lines=()
info() { lines+=("$(printf 'info\t%s\t%s' "$1" "$2")"); }
load() { cut -d' ' -f1-3 /proc/loadavg; }
info commit "$(git rev-parse HEAD 2>/dev/null || echo unknown)$(
    [[ -z $(git status --porcelain 2>/dev/null) ]] || echo ' (changes not committed)')"
info rustc "$(rustc +1.98.1 --version)"
info cpu "$(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2- | xargs)"
info threads "$(nproc)"
info load-before "$(load)"

# In-process tests: keep the rows they print, ignore the rest. Libtest writes
# the name of a test before its output, so a row may follow it on one line.
inprocess() { # cargo test arguments up to the harness arguments
    say "tests: $*"
    cargo_ci test --release --locked --offline "$@" -- \
        --ignored --nocapture --test-threads=1 | grep -oP 'measure\t.*$' >> "$rows"
}
cargo_ci build --release --locked --offline -p fipe >&2
inprocess -p fipe-admit --lib admit::cache::tests::measure_warm
inprocess -p fipe-host-runner --test measure_start
inprocess -p fipe-host-runner --test measure_call
inprocess -p fipe-host-runner --test measure_fresh

# Command line: wall time around one process of the release tool, from the
# shell's own clock, with the process start and exit included. The cache
# directory of every timed command is below the scratch directory.
fipe=$target/release/fipe
cli_row() { # name mode(cold|warm|off|none) command...
    local name=$1 mode=$2 cache=$work/cache-${1//\//-} start end samples=() i
    shift 2
    [[ $mode == off ]] && cache=
    # One untimed run first for every row (it also fills the cache of `warm`).
    FIPE_CACHE_DIR=$cache "$@" > /dev/null 2>&1 < /dev/null
    for ((i = 0; i < runs; i++)); do
        [[ $mode == cold ]] && rm -rf "$cache"
        start=${EPOCHREALTIME/./}
        FIPE_CACHE_DIR=$cache "$@" > /dev/null 2>&1 < /dev/null
        end=${EPOCHREALTIME/./}
        samples+=($((end - start)))
    done
    printf '%s\n' "${samples[@]}" | sort -n | awk -v name="$name" -v first="${samples[0]}" '
        { us[NR] = $1 }
        END { printf "measure\t%s\t%d\t%.3f\t%.3f\t%.3f\tms\t%.3f\n",
              name, NR, us[int(NR / 2) + 1] / 1000, us[1] / 1000, us[NR] / 1000,
              first / 1000 }' >> "$rows"
}
say "command line"
cli_row cli.version none "$fipe" --version
examples=Documentation/examples
for program in hello 03-types; do
    file=$examples/$program.fipe
    for mode in cold warm off; do
        cli_row "cli.run-$mode/legacy/$program" "$mode" "$fipe" run "$file"
    done
    cli_row "cli.check/legacy/$program" none "$fipe" check "$file"
    for profile in standard none; do
        cli_row "cli.run/$profile/$program" none "$fipe" run "$file" --host-profile "$profile"
        cli_row "cli.run-first/$profile/$program" cold "$fipe" run "$file" --host-profile "$profile"
        cli_row "cli.run-second/$profile/$program" warm "$fipe" run "$file" --host-profile "$profile"
        cli_row "cli.check/$profile/$program" none "$fipe" check --host-profile "$profile" "$file"
    done
done

# The older measuring tests, as they are, each with its wall time in seconds
# (the parity test prints no figure of its own). Each stops after ten minutes.
older() { # name, then cargo test arguments up to the harness arguments
    local name=$1 start=$SECONDS
    shift
    say "older test: $name"
    timeout 600 bash -c 'cargo_ci "$@"' _ test --release --locked --offline "$@" -- \
        --ignored --nocapture --test-threads=1 |
        awk -v name="$name" '{ printf "existing\t%s\t%s\n", name, $0 }' >> "$existing"
    printf 'existing\t%s\twall seconds: %d\n' "$name" $((SECONDS - start)) >> "$existing"
}
older cache-entries -p fipe-admit --lib admit::cache::tests::measurement
older env-timings -p fipe-host-runner --test env_qualification timings
older parity -p fipe-host-runner --test parity
older codegen-speed -p fipe-codegen-x64-elf --test speed

# Every row must be there: the script stops at the first one that is missing.
required=()
for label in short types-module; do
    for row in warm.key warm.decode-producer warm.decode-context \
        warm.decode-script warm.load-entries prepare.guarded-cold \
        prepare.guarded-prepared prepare.unguarded-check \
        prepare.unguarded-compile warm.hit-whole warm.begin-fresh warm.run \
        gate.begin-again gate.start-admitted; do
        required+=("$row/$label")
    done
done
required+=(prepare.library-bound/{standard,none} warm.checked-declarations
    warm.offers warm.machine-new session.{checked,unguarded}-new/{legacy,standard}
    call.root-{identity,plus,onehost}
    fresh.{host-declarations,cache-open,graph-read,script-from-disk}
    fresh.{checked-declarations-disk,host-offers,machine-new,begin,run,total}
    cli.version)
required+=(boot.shared-{first,second}/{1,10,50})
for n in 1 10 100; do required+=(boot.whole/$n boot.per-script/$n prepare.alone/$n prepare.shared/$n); done
for n in 10 100 1000; do
    required+=(call.in-run/{first,middle,last}/$n call.work-quota/{first,middle,last}/$n
        call.work-quota-nocall/$n gate.begin-offers/{nocall,first,last}/$n)
done
for program in hello 03-types; do
    required+=(cli.run-{cold,warm,off}/legacy/$program cli.check/legacy/$program
        cli.{run,run-first,run-second,check}/{standard,none}/$program)
done
for need in "${required[@]}"; do
    grep -qF "measure"$'\t'"$need"$'\t' "$rows" || { say "no row $need"; exit 1; }
done
info load-after "$(load)"
printf '%s\n' "${lines[@]}"
cat "$rows" "$existing"
