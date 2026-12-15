#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib.sh
if (( $# )); then echo 'usage: scripts/set-version.sh' >&2; exit 2; fi

python3 scripts/version.py --write "${version_fixtures[@]}"
refresh() { cargo_ci update --workspace --offline --manifest-path "$1/Cargo.toml"; }
refresh .
refresh adaptor/host/ffi/tests/providers

# Keep nested Cargo packages out of the archives. Resolve the copied
# templates against this checkout and bring back only their locks.
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
for dir in "${version_fixtures[@]}"; do
    copy=$work/${dir##*/}
    cp -R -P "$dir" "$copy"
    # Copied links can point outside scratch, even at manifest paths.
    find "$copy" -type l -delete
    cp "$copy/Cargo.toml.in" "$copy/Cargo.toml"
    if [[ -d $copy/rust-provider ]]; then
        cp "$copy/rust-provider/Cargo.toml.in" "$copy/rust-provider/Cargo.toml"
    fi
    {
        printf '\n[patch.crates-io]\nfipe = { path = "%s" }\n' "$PWD"
        if grep -q '^fipe-host-runtime ' "$copy/Cargo.toml"; then
            printf 'fipe-host-runtime = { path = "%s/adaptor/host/host-runtime" }\n' "$PWD"
        fi
        if [[ -d $copy/rust-provider ]]; then
            printf 'fipe-ffi = { path = "%s/adaptor/host/ffi" }\n' "$PWD"
        fi
    } >> "$copy/Cargo.toml"
    refresh "$copy"
    cp --remove-destination "$copy/Cargo.lock" "$dir/"
done
python3 scripts/version.py --check "${version_fixtures[@]}"
