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
# At threshold 5 a free function gets the 4 levels a method gets at 6. The filter
# keeps hits in free functions and compares them with free-nesting.txt. The
# pass has its own build dir so the two passes do not rebuild each other.
free_nesting=${CARGO_TARGET_DIR:-$PWD/target}/free-nesting
CARGO_TARGET_DIR=$free_nesting CARGO_BUILD_BUILD_DIR=$free_nesting \
    CLIPPY_CONF_DIR=$PWD/scripts/layout/free-nesting \
    cargo_ci clippy --workspace --locked --all-targets --offline --message-format=json -- \
    -A clippy::all -A clippy::pedantic -A clippy::nursery -W clippy::excessive_nesting |
    python3 scripts/layout/free-nesting.py
RUSTDOCFLAGS='-D warnings' cargo_ci doc --workspace --locked --offline --no-deps
