#!/usr/bin/env bash
# Run the same reliability checks locally and in CI. Never publish or modify data/.
set -euo pipefail
cd "$(dirname "$0")/.."
profile="${1:-debug}"
cargo_args=(--workspace --locked)
case "$profile" in
  debug) ;;
  release) cargo_args+=(--release) ;;
  *) printf 'Usage: %s [debug|release]\n' "$0" >&2; exit 64 ;;
esac
rustup run 1.100.0 rustc --version
rustup run 1.100.0 cargo --version
node --version
curl --version
# Inventory freshness only, not proof that the listed indicators are validated.
python3 scripts/indicator_evidence_index.py --check
rustup run 1.100.0 cargo test "${cargo_args[@]}"
rustup run 1.100.0 cargo build "${cargo_args[@]}"
node frontend/check.cjs

python3 -m unittest discover -s scripts/tests -v

# Independent arithmetic and future-data mutation checks need no MT5 connection.
python3 ci/check-reference-fixture.py --executable "target/$profile/sqx-cli"
