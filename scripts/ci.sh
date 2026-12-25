#!/usr/bin/env bash
# Portable local CI for Marsairforce's Basecamp.
# The pipeline lives here, in the repo — Jenkins, Gogs, GitHub Actions
# or a laptop are all just consumers that call this script.
#
# Usage: scripts/ci.sh [--docker] [--skip-web] [--skip-rust]
set -u
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

DOCKER=0; SKIP_WEB=0; SKIP_RUST=0
for arg in "$@"; do
  case "$arg" in
    --docker) DOCKER=1 ;;
    --skip-web) SKIP_WEB=1 ;;
    --skip-rust) SKIP_RUST=1 ;;
    *) echo "unknown flag: $arg" >&2; exit 2 ;;
  esac
done

declare -a RESULTS=()
FAILED=0
step() { # step <name> <command...>
  local name="$1"; shift
  echo; echo "=== $name ==="
  if "$@"; then RESULTS+=("PASS  $name"); else RESULTS+=("FAIL  $name"); FAILED=1; fi
}
skip() { RESULTS+=("SKIP  $1 ($2)"); echo "--- skip: $1 ($2)"; }

if [ "$SKIP_RUST" = 0 ]; then
  if command -v cargo >/dev/null; then
    if cargo fmt --version >/dev/null 2>&1; then
      step "cargo fmt --check" cargo fmt --check
    else skip "cargo fmt --check" "rustfmt not installed: rustup component add rustfmt"; fi
    if cargo clippy --version >/dev/null 2>&1; then
      step "cargo clippy -D warnings" cargo clippy --all-targets -- -D warnings
    else skip "cargo clippy" "clippy not installed: rustup component add clippy"; fi
    step "cargo test" cargo test
  else
    skip "rust steps" "cargo not found (https://rustup.rs)"; FAILED=1
  fi
fi

if [ "$SKIP_WEB" = 0 ]; then
  if command -v npm >/dev/null; then
    step "web npm ci" bash -c 'cd web && npm ci'
    step "web npm run check" bash -c 'cd web && npm run check'
    step "web npm run build" bash -c 'cd web && npm run build'
  else
    skip "web steps" "npm not found"; FAILED=1
  fi
fi

if [ "$DOCKER" = 1 ]; then
  if command -v docker >/dev/null; then
    step "docker compose build" docker compose build
  else skip "docker build" "docker not found"; FAILED=1; fi
fi

echo; echo "=== CI summary ==="
printf '%s\n' "${RESULTS[@]}"
[ "$FAILED" = 0 ] && echo "CI: PASS" || echo "CI: FAIL"
exit "$FAILED"
