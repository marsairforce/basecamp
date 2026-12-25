#!/usr/bin/env bash
# Periodic dependency hygiene: "am I now vulnerable?" then update.
#
#   scripts/update-deps.sh --check   report only, change nothing
#   scripts/update-deps.sh           report, update lockfiles, re-scan, test
#   scripts/update-deps.sh --ranges  also allow npm to move package.json
#                                    ranges (default: lockfile-only)
#
# Safe defaults: refuses to run with uncommitted lockfile changes,
# never edits Cargo.toml, npm updates stay within package.json ranges
# unless --ranges. Review the lockfile diff and commit it yourself.
set -u
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

CHECK=0; RANGES=0
for arg in "$@"; do
  case "$arg" in
    --check) CHECK=1 ;;
    --ranges) RANGES=1 ;;
    *) echo "unknown flag: $arg (use --check / --ranges)" >&2; exit 2 ;;
  esac
done

echo "=== Outdated (report) ==="
if cargo outdated --version >/dev/null 2>&1; then
  cargo outdated || true
else
  echo "cargo-outdated not installed (cargo install cargo-outdated) —"
  echo "  'cargo update --dry-run' shows what would move:"
  cargo update --dry-run 2>&1 | tail -20 || true
fi
if command -v npm >/dev/null; then
  (cd web && npm outdated) || true   # npm outdated exits 1 when outdated exist
fi

echo; echo "=== Vulnerable? (CVE scan) ==="
scripts/cve-scan.sh; CVE_BEFORE=$?
[ "$CVE_BEFORE" = 3 ] && echo "(no scanner installed — see install commands above)"

if [ "$CHECK" = 1 ]; then
  echo; echo "--check: no changes made."
  [ "$CVE_BEFORE" = 0 ] && echo "Verdict: no known vulnerabilities at/above ${CVE_FAIL_ON:-high}."
  [ "$CVE_BEFORE" = 1 ] && echo "Verdict: VULNERABLE at/above ${CVE_FAIL_ON:-high} — run without --check to update."
  [ "$CVE_BEFORE" = 3 ] && echo "Verdict: UNKNOWN — scanner unavailable/errored (see above)."
  exit "$CVE_BEFORE"
fi

if ! git diff --quiet -- Cargo.lock web/package-lock.json web/package.json 2>/dev/null; then
  echo "Lockfiles/package.json have uncommitted changes — commit or stash first." >&2
  exit 2
fi

echo; echo "=== Updating lockfiles ==="
cargo update
if command -v npm >/dev/null; then
  if [ "$RANGES" = 1 ]; then
    (cd web && npm update --save)
  else
    # Within existing ranges; package.json untouched.
    (cd web && npm update --package-lock-only)
  fi
fi

echo; echo "=== Lockfile changes ==="
git diff --stat -- Cargo.lock web/package-lock.json web/package.json
git diff --quiet -- Cargo.lock web/package-lock.json web/package.json \
  && echo "(nothing moved — already current within ranges)"

echo; echo "=== Re-scan after update ==="
scripts/cve-scan.sh; CVE_AFTER=$?

echo; echo "=== Tests after update ==="
scripts/ci.sh --skip-web; TESTS=$?
if command -v npm >/dev/null; then
  (cd web && npm run check && npm run build) || TESTS=1
fi

echo; echo "=== Summary ==="
echo "CVE before: exit $CVE_BEFORE   CVE after: exit $CVE_AFTER   tests: exit $TESTS"
echo "Review: git diff Cargo.lock web/package-lock.json   then commit."
[ "$CVE_AFTER" = 0 ] && [ "$TESTS" = 0 ] && exit 0 || exit 1
