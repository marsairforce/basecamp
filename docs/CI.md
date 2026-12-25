# Portable CI

Principle: **the pipeline lives in this repo, in `scripts/`.** A laptop,
Jenkins, a Gogs hook, or GitHub Actions are interchangeable thin callers.
Nothing here depends on a hosted CI vendor; moving git hosts moves the
whole pipeline with a `git push`.

## Run it locally

```sh
make ci        # fmt --check, clippy -D warnings, cargo test,
               # web npm ci + svelte-check + build
make lint      # fmt + clippy + svelte-check only
make sbom      # CycloneDX SBOMs into sbom/ (gitignored)
make cve       # CVE scan; CVE_FAIL_ON=critical make cve to soften
make docker    # docker compose build
make deps-check  # outdated + vulnerable? report only
make deps-update # update lockfiles, re-scan, run tests
scripts/ci.sh --docker   # CI plus docker build
```

## SBOM

`scripts/sbom.sh` prefers, in order: **syft** (one combined CycloneDX),
**cargo-cyclonedx + cyclonedx-npm**, or the bundled
`scripts/inventory.py` lockfile parser (stdlib Python, no network,
direct-vs-transitive counts from `Cargo.lock` + `web/package-lock.json`).
Generated SBOMs are build artifacts, not committed — they go stale and
churn diffs. `scripts/sbom.sh --install-tools` installs the cargo/npm
generators (network, opt-in).

## CVE scanning

`scripts/cve-scan.sh` uses whichever scanner is installed:
**osv-scanner** > **trivy** > **grype** > **cargo audit + npm audit**.
All are open source and host-agnostic. Exit code is non-zero on findings
at/above `CVE_FAIL_ON` (default `high`) where the tool supports gating.
With no scanner installed it prints exact install commands and exits 3 —
it never silently passes.

Installs:
- osv-scanner: `go install github.com/google/osv-scanner/v2/cmd/osv-scanner@latest`
- trivy / grype / syft: see their GitHub release pages
- cargo-audit: `cargo install cargo-audit`

## Updates

`renovate.json` is self-hosted-friendly (Renovate runs against Gitea/
Forgejo/Gogs-API and GitHub alike, or in dry-run report mode from cron/
Jenkins). npm and cargo minor+patch updates are grouped into one weekly
PR each; majors are individual and never automerged. Dependabot is
deliberately not used: it is the one piece locked to GitHub.

## Jenkins / Gogs / GitHub

`Jenkinsfile` is a thin wrapper: `scripts/ci.sh`, `scripts/sbom.sh`,
`scripts/cve-scan.sh`, archive `sbom/*.json`. Zero logic in Jenkins.
The same three commands drop into a Gogs webhook job or a GitHub Actions
workflow unchanged if either is ever wanted.

## Periodic dependency hygiene

`scripts/update-deps.sh --check` answers "am I now vulnerable?" plus
what is outdated, changing nothing. Without `--check` it updates
lockfiles (`cargo update`; `npm update --package-lock-only`, ranges in
`package.json` untouched unless `--ranges`), re-runs the CVE scan and
tests, and shows the lockfile diff stat for review before committing.
It refuses to run over uncommitted lockfile changes.
