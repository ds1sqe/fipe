#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib.sh

usage() {
    echo 'usage: scripts/test.sh [--unit] [--integration] [--cross] [--doc] [-p PACKAGE]... [--release] [-- HARNESS_ARGS...]' >&2
    exit 2
}

kinds=() scope=() release=() harness=()
while [ "$#" -gt 0 ]; do
    case "$1" in
        --unit) kinds[0]=unit ;;
        --integration) kinds[1]=integration ;;
        --cross) kinds[2]=cross ;;
        --doc) kinds[3]=doc ;;
        -p)
            [[ -n ${2:-} && $2 != -* ]] || usage
            scope+=(-p "$2")
            shift
            ;;
        --release) release=(--release) ;;
        --) shift; harness=(-- "$@"); break ;;
        *) usage ;;
    esac
    shift
done

if [ "${#scope[@]}" -eq 0 ]; then scope=(--workspace); fi
if [ "${#kinds[@]}" -eq 0 ]; then kinds=(all); fi

for kind in "${kinds[@]}"; do
    args=("${scope[@]}")
    case "$kind" in
        unit) args+=(--lib --bins) ;;
        integration) args+=(--test '*') ;;
        cross) args=(-p fipe --test four_paths -p fipe-codegen-x64-elf --test equivalence) ;;
        doc) args+=(--doc) ;;
    esac
    cargo_ci test "${args[@]}" --locked --offline --no-fail-fast "${release[@]}" "${harness[@]}"
done
