# Portable entry points. All logic lives in scripts/ — make, Jenkins,
# Gogs hooks and GitHub Actions are interchangeable thin callers.
.PHONY: ci lint sbom cve docker test deps-check deps-update
ci:     ## full local CI (fmt, clippy, tests, web check+build)
	scripts/ci.sh
lint:   ## fmt + clippy + svelte-check
	scripts/lint.sh
sbom:   ## CycloneDX SBOMs into sbom/
	scripts/sbom.sh
cve:    ## CVE scan (CVE_FAIL_ON=high|critical|moderate)
	scripts/cve-scan.sh
docker: ## docker compose build
	docker compose build
test:   ## cargo test only
	cargo test
deps-check: ## am I vulnerable / outdated? (no changes)
	scripts/update-deps.sh --check
deps-update: ## update lockfiles, re-scan, test
	scripts/update-deps.sh
