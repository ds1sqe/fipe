#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib.sh

python3 scripts/generate-source-schemas.py --check
fetch
bash scripts/check-layout.sh --check
bash scripts/layout/test.sh
cargo_ci fmt --all --check
cargo_ci clippy --workspace --locked --all-targets --offline -- \
    -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery
RUSTDOCFLAGS='-D warnings' cargo_ci doc --workspace --locked --offline --no-deps
