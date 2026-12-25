#!/usr/bin/env python3
"""Dependency inventory fallback: emit CycloneDX-shaped JSON from
Cargo.lock + web/package-lock.json when no SBOM tool is installed.
No network, stdlib only. Direct vs transitive is derived from
Cargo.toml / web/package.json declarations."""
import json, sys, tomllib
from pathlib import Path

root = Path(__file__).resolve().parent.parent
out = root / "sbom"
out.mkdir(exist_ok=True)

def write_cdx(name, components):
    doc = {
        "bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1,
        "metadata": {"tools": [{"vendor": "basecamp", "name": "scripts/inventory.py"}],
                     "component": {"type": "application", "name": name}},
        "components": components,
    }
    path = out / f"{name}.cdx.json"
    path.write_text(json.dumps(doc, indent=2) + "\n")
    direct = sum(1 for c in components if c["properties"][0]["value"] == "direct")
    print(f"{path.relative_to(root)}: {len(components)} components "
          f"({direct} direct, {len(components)-direct} transitive)")

# --- Rust ---
cargo_toml = tomllib.loads((root / "Cargo.toml").read_text())
direct_rust = set()
for section in ("dependencies", "dev-dependencies", "build-dependencies"):
    direct_rust |= set(cargo_toml.get(section, {}))
lock = tomllib.loads((root / "Cargo.lock").read_text())
rust = []
for pkg in lock.get("package", []):
    if pkg["name"] == cargo_toml["package"]["name"]:
        continue
    rust.append({
        "type": "library", "name": pkg["name"], "version": pkg["version"],
        "purl": f"pkg:cargo/{pkg['name']}@{pkg['version']}",
        "properties": [{"name": "basecamp:scope",
                        "value": "direct" if pkg["name"] in direct_rust else "transitive"}],
    })
write_cdx("rust", sorted(rust, key=lambda c: c["name"]))

# --- Web ---
pkg_json = json.loads((root / "web/package.json").read_text())
direct_web = set(pkg_json.get("dependencies", {})) | set(pkg_json.get("devDependencies", {}))
lock_path = root / "web/package-lock.json"
web = []
if lock_path.exists():
    wlock = json.loads(lock_path.read_text())
    for path, info in wlock.get("packages", {}).items():
        if not path or "node_modules/" not in path:
            continue
        name = path.rsplit("node_modules/", 1)[1]
        version = info.get("version", "unknown")
        web.append({
            "type": "library", "name": name, "version": version,
            "purl": f"pkg:npm/{name}@{version}",
            "properties": [{"name": "basecamp:scope",
                            "value": "direct" if name in direct_web else "transitive"}],
        })
    # Dedupe nested copies of same name@version
    seen, deduped = set(), []
    for c in sorted(web, key=lambda c: (c["name"], c["version"])):
        key = (c["name"], c["version"])
        if key not in seen:
            seen.add(key); deduped.append(c)
    web = deduped
else:
    print("web/package-lock.json missing — run: cd web && npm install", file=sys.stderr)
write_cdx("web", web)
