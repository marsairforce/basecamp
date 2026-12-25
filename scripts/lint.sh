#!/usr/bin/env bash
# Lint only (fmt + clippy + svelte-check). Same checks ci.sh runs.
set -u
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
FAILED=0
if cargo fmt --version >/dev/null 2>&1; then cargo fmt --check || FAILED=1
else echo "skip rustfmt (rustup component add rustfmt)"; fi
if cargo clippy --version >/dev/null 2>&1; then cargo clippy --all-targets -- -D warnings || FAILED=1
else echo "skip clippy (rustup component add clippy)"; fi
if command -v npm >/dev/null; then (cd web && npm run check) || FAILED=1
else echo "skip svelte-check (npm not found)"; FAILED=1; fi
[ "$FAILED" = 0 ] && echo "lint: PASS" || echo "lint: FAIL"
exit "$FAILED"
