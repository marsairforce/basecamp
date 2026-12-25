#!/usr/bin/env bash
# Generate CycloneDX SBOMs into sbom/ (gitignored).
# Preference order: syft > cargo-cyclonedx + cyclonedx-npm > bundled
# lockfile inventory (scripts/inventory.py, always available).
# No network installs unless --install-tools is passed.
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
mkdir -p sbom

if [ "${1:-}" = "--install-tools" ]; then
  echo "Installing SBOM tools (network)..."
  command -v cargo-cyclonedx >/dev/null || cargo install cargo-cyclonedx
  command -v cyclonedx-npm >/dev/null || npm install -g @cyclonedx/cyclonedx-npm
  echo "syft: see https://github.com/anchore/syft#installation"
fi

if command -v syft >/dev/null; then
  echo "Using syft"
  syft dir:. --exclude './target/**' --exclude './web/node_modules/**' \
    -o cyclonedx-json=sbom/combined.cdx.json
  echo "sbom/combined.cdx.json written"
elif command -v cargo-cyclonedx >/dev/null && command -v cyclonedx-npm >/dev/null; then
  echo "Using cargo-cyclonedx + cyclonedx-npm"
  cargo cyclonedx --format json --output-pattern sbom/rust.cdx
  (cd web && cyclonedx-npm --output-file ../sbom/web.cdx.json)
  ls -l sbom/
else
  echo "No syft/cargo-cyclonedx/cyclonedx-npm found — using bundled lockfile inventory."
  echo "For full SBOMs: scripts/sbom.sh --install-tools  (or install syft)"
  python3 scripts/inventory.py
fi
