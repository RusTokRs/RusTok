---
id: doc://docs/verification/platform-quality-operations-verification-plan.md
doc_type: current_contract
status: current
owner: platform-verification
canonical_for:
  - operations-quality-verification
language: markdown
---
# Platform Verification Plan: Quality and Operational Readiness

- **Status:** current detailed checklist
- **Scope:** quality-gates, observability, release-readiness, security/dependency hygiene, documentation-code synchronization
- **Companion plan:** [Main Platform Verification Plan](./PLATFORM_VERIFICATION_PLAN.md)

---

## Current Quality and Operations Contract

This plan is not for the historical log of CI incidents, but to confirm
that the local and CI quality verification path reflects the current platform code.

The check covers:

- local quality checks that must be reproducible without GitHub as the source of truth
- observability and operational surfaces that must match the runtime contract
- release-readiness and security/dependency hygiene
- synchronization of central docs, local docs and verification entrypoints

## Phase 1. Local Quality Baseline

### 1.1 Rust workspace baseline

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo check --workspace --all-targets --all-features`
- [ ] targeted `cargo test`, if runtime contract, DTO, migration path or shared service layer changed

### 1.2 Module baseline

- [ ] `cargo xtask validate-manifest`
- [ ] targeted `cargo xtask module validate <slug>` for affected modules
- [ ] targeted `cargo xtask module test <slug>` for affected modules
- [ ] Support/capability crates do not replace scoped module checks.

### 1.3 Frontend/i18n baseline

- [ ] `npm run verify:i18n:ui`
- [ ] `npm run verify:i18n:contract`
- [ ] `npm run verify:storefront:routes`, if storefront routes, locale-prefixed paths or host/UI wiring changed

## Phase 2. Observability and Operational Readiness

### 2.1 Runtime observability contract

- [ ] `/metrics`, `/health`, `/health/live`, `/health/ready`, `/health/runtime`, `/health/modules` match the current host/runtime contract.
- [ ] Tracing, OTEL and logging do not diverge from server bootstrap and operational docs.
- [ ] Build progress, background tasks, workflow/outbox/cache operational flows do not lose the observability contract during runtime changes.

### 2.2 Local operational tooling

- [ ] `scripts/verify/*` and `scripts/architecture_dependency_guard.py` reflect the current code and active boundary rules.
- [ ] For Windows, the mandatory local path remains executable without Bash as a hard prerequisite.
- [ ] Legacy shell checks, if needed, are documented as a perimeter path, not as the only way to confirm a contract.

### 2.3 Compose and local stack readiness

- [ ] `docker-compose*.yml`, `ops/grafana/`, `ops/prometheus/` and related runbooks do not diverge from the current dev/runtime picture.
- [ ] The observability stack describes the actual local circuit, not a historical rollout.

## Phase 3. Security and Dependency Hygiene

### 3.1 Security baseline

- [ ] Auth/session/RBAC verification notes match the current server/runtime contract.
- [ ] Tenant isolation, input validation and secret handling do not diverge from central docs and local docs.
- [ ] Capability crates and automation paths do not bypass the common authorization model.

### 3.2.1 CI non-regression gates

- [x] `platform-contract` workflow contains `cargo xtask validate-manifest` and `cargo xtask module validate`.
- [x] Coverage threshold is taken from `scripts/ci/coverage-threshold.env` (`RUSTOK_MIN_COVERAGE_PERCENT`) and applied via `scripts/ci/check-coverage.sh`.
- [x] CI publishes LCOV artifact, SBOM/provenance job remains in required aggregate, and `cargo-deny-action` is not removed from security gates.
- [x] `scripts/ci/check-dependabot-directories.py` confirms that all directories from `.github/dependabot.yml` exist and stale paths are not returned.

### 3.2 Dependency and manifest hygiene

- [ ] `cargo deny`, `cargo audit` and similar quality tools are treated as quality signals consistent with the current workflow.
- [ ] Manifest hygiene does not duplicate the scoped module contract and does not conflict with `cargo xtask validate-manifest`.
- [ ] Support tooling is not documented as a mandatory gate if it is not reproducible in the current local baseline.

### 3.3 Independent tool configuration and acceptance

Scope: the independent Rust, dependency, SAST and workflow checks in the
[verification runbook](README.md#independent-rust-dependency-and-workflow-checks).
Doctor is not their replacement. Do not mark a tool verified merely
because it is installed or a workflow is green.

Configuration/evidence checkpoint, 2026-12-24:

- [x] Parse every tracked Cargo manifest and resolve the locked Doctor
  dependency tree. Three identical duplicate `tokio` entries in Forum,
  Forum storefront and Navigation were blocking workspace metadata.
  The concurrent main repair at `809b49422c3200ac9bfe9e604888cc5fd4a0041c`
  removed the duplicates; retain that owner change without changing
  dependency versions in this tooling update.
- [x] Wire immutable workflow pin verification separately from cargo-audit
  and validate all workflows with pinned actionlint 1.7.12 structural
  checks. Cover pinned action subpaths and explicit Rust toolchain input
  by focused tests. Shell/Python lint coverage is a separate follow-up.
- [x] Align central build/check/Clippy/rustdoc/test/coverage commands with
  Cargo.lock, pin the nightly used by cargo-udeps, ensure coverage-specific
  RUSTFLAGS are not shadowed by an inherited encoded flag, and keep
  cargo-audit/cargo-deny versions and the Rust toolchain explicit.
  Full compile/test/coverage and udeps runtime results remain to be
  confirmed on the integrated CI jobs; configuration is not a pass.
  The locked cargo-deny 0.22.2 local replay passes bans, licenses and
  sources but fails advisories on directly used unmaintained chrono
  (RUSTSEC-2026-0543) and chrono-tz (RUSTSEC-2026-0555); both report
  no safe upgrade. The existing smartstring waiver is still registered
  and the lock retains smartstring. Do not waive the time-library
  advisories solely to make the gate green; assess a supported
  replacement with affected owners.
- [x] Add independent npm lockfile audit for all discovered tracked roots
  on changes, manual runs and weekly schedule. Local lockfile-only
  replay: root, admin, storefront and richtext reported zero advisories;
  Next Admin reported 3 high (es-toolkit, object-path, recharts dependent
  report) and Next Frontend 1 high (parse5). These are reported
  dependency findings, not proof of runtime exploitability. No automatic
  repair or suppression; compare upstream fixed versions and
  reachability with the owning frontend before remediation.
  The Next Admin [audit on 53296627087](https://github.com/RusTokRs/RusTok/actions/runs/53296627087)
  reported 7 advisories (1 high, 6 moderate): the high js-yaml issue
  (GHSA-2xrw-5p2q-h55j) is in the development-only ESLint configuration
  dependency chain. Refresh only the installed compatible resolutions:
  js-yaml 4.3.2 to 4.4.1, minimatch 11.0.22 to 11.0.33,
  @isaacs/nonrecursive-glob-match 1.1.10 to 1.1.15 and glob 14.0.7 to
  14.0.9. The manifest and the advisory gate are unchanged. The remaining
  glob advisories in the Sentry bundler chain require a compatible upstream
  release: even Sentry 11.30.0 declares glob ^14.0.6, while the remaining
  advisory range includes 14.0.9 and is fixed in 15.0.14. Do not force an
  unsupported major transitive override or downgrade the Sentry major to
  make the report empty. Recheck upstream compatibility separately.
  The local unchanged high-severity audit command now exits 0 with four
  remaining moderate package-chain findings (zero high/critical); a locked
  install and benign YAML/glob/minimatch entry-point smoke pass. Host CSP/build
  [CI 53301403927](https://github.com/RusTokRs/RusTok/actions/runs/53301403927)
  passed all six npm roots (Next Admin 4 moderate, zero high/critical);
  [Admin CSP CI 53301403828](https://github.com/RusTokRs/RusTok/actions/runs/53301403828)
  passed all 56 cases before #4983 merged. This is not a blanket runtime exploitability claim.
- [x] Run the pinned cargo-audit 0.22.2 against the lockfile: zero
  vulnerabilities, warnings in unmaintained/unsound/yanked categories
  (7/10/3). The existing exception register validator passes. Do not
  silence warnings or change policy by counting them as clean.
- [x] Extend the existing weekly/manual Dependencies workflow's RustSec
  lane to dynamically discover all tracked Cargo lockfiles, without
  executing or compiling dormant/standalone targets. Validate colocated
  tracked manifests, preserve the root exception policy and independently
  report tool exit, lockfile checksum and advisory DB revision per root.
  With cargo-audit 0.22.2 and DB
  `bc59f0e1a3b483937cc168f612e1fee83e0216ec`, the actual wrapper at
  input `fd205bd7` audited all three tracked Rust roots successfully as
  operations: root 0 vulnerabilities / 20 warnings (exit 0); dormant
  Dioxus 0 / 4 (exit 0); Athanor 7 / 40 (exit 1, findings). No missing
  yanked-crate index entries on these fresh-index runs. The separate
  Athanor dependency findings remain for owner remediation; root
  cargo-deny policy and scheduled full CI are unchanged. The next GitHub
  scheduled/manual matrix execution remains to be observed.
- [x] Switch to [CodeQL Advanced](../../.github/workflows/codeql.yml):
  Actions, Rust, JavaScript/TypeScript and Python, build mode none,
  scheduled twice daily and manually dispatchable. The maintainer reported
  disabling managed Default Setup, and the advanced workflow is present in
  main. The previous successful managed run analyzed Actions only.
- [ ] Verify actual CodeQL evidence for all four languages: successful
  individual analysis jobs, SARIF uploads, and scanned-file coverage in
  Tool status. Configuration alone does not establish success.
- [x] Separate full CI (scheduled twice daily, manual only) from quick
  Rust format/manifest and workflow checks (appropriate main push and PR
  paths, reusable full CI and manual). Retain every existing aggregate job
  and scheduled main corpus evidence. Move four previously unfiltered
  hardening/browser suites plus Tenant Isolation Smoke to daily schedules,
  preserving manual and applicable reusable entry points. Keep focused
  Doctor PR hygiene, required approval evaluators and owner-specific paths
  separate. A push/PR is not full aggregate evidence.
- [x] Expand strict Clippy to independently compile default/all-feature
  workspace targets. Add a scheduled/manual extended review profile with
  selected risk-focused opt-in lints and moderate complexity/size thresholds.
  Use force-warn only for selected review diagnostics; unrelated strict
  lint failures stay errors. In a pinned Rust 1.100.1 micro-fixture,
  truncation, undocumented unsafe and a 13-argument function generate
  review warnings while `clippy::eq_op` still fails. Full workspace lint
  results are not yet established.
- [x] Pin Nextest 0.9.154 and LLVM-cov 0.9.4, maintain 75% line coverage
  and separate doc tests; consolidate Typos 1.53.0 to one existing superset
  configuration. Confirm pinned tool versions with locally downloaded
  checksummed binaries, and run the actual Nextest/LLVM-cov command and
  coverage gate on a one-test fixture (100% line coverage, not platform evidence).
- [x] Batch owner-workflow scheduling: move 34 costly focused suites to
  weekly staggered/manual triggers and 11 mixed suites to automatic
  source-only checks plus scheduled/manual runtime. Preserve all job
  commands and exact SHA/evidence constraints, isolate manual-run
  concurrency from automatic triggers, and require the full runtime
  gate to fail when required evidence does not succeed. No new execution
  evidence is claimed by YAML changes. Do not convert push-only receipt,
  PR comparison or required admission workflows without reviewing their
  owner contracts. Structural regression replay: 40 of 44 related source
  verifiers passed; four failed identically on the untouched base
  `a503a23b3a71e3d4e64aaa12cebec059d8121a1b` (Forum read-model Category
  copy, Forum Taxonomy Category binding, Taxonomy Flex donor and Taxonomy
  Translation PostgreSQL source contract). Preserve the failures for
  owner reconciliation; do not mark stale receipt or source evidence green.
- [ ] Verify actual scheduled/manual owner-runtime jobs and automated
  source-only runs, including no runtime gate on automatic source checks.
  Review remaining owner workflows and exact-main/PR-diff contracts
  separately.
- [ ] Verify real quick workflow, scheduled and manual full CI and
  extended Clippy runs; triage review findings before promoting selected
  diagnostics to strict policy. Verify minimal/optional feature profiles
  and target-specific builds with owning crates.
- [ ] Remediate the reported Cargo Deny advisories with owner evidence;
  review feature-specific Clippy scope,
  cargo-udeps evidence, actual Nextest/coverage and npm high findings on
  current main. Reconcile real defects rather than weaken gates or add
  broad ignores. Verify secret-scanning settings and evaluate focused
  Miri/Kani checks where unsafe/ownership proof gaps justify them.
  Only adopt additional tools with a demonstrated non-overlapping gap.

## Phase 4. Documentation Sync and Release-Readiness

### 4.1 Central docs

- [ ] `docs/index.md`, `docs/verification/README.md`, `docs/modules/*`, `docs/architecture/*`, `docs/UI/*` reflect the current code and navigation.
- [ ] Verification plans remain a checklist layer, not an archive of past CI failures.
- [ ] Old rollout/install/investigation notes are either updated or explicitly superseded by current live docs.

### 4.2 Local docs

- [ ] Changed `apps/*` and `crates/modules/*` synchronize root `README.md`, `docs/README.md` and `docs/implementation-plan.md`.
- [ ] Public contracts in `README.md` remain in English, central docs in `docs/` are now also in English.
- [ ] Documentation describes the actual source of truth, not temporary workarounds.

### 4.3 Release-readiness

- [ ] The local quality baseline is reproducible before publishing changes.
- [ ] Environment blockers are recorded separately and do not mask code/docs drift.
- [ ] Release/readiness notes do not live only in CI; critical limitations are reflected in local docs and runbooks.

## Targeted Local Checks

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo check --workspace --all-targets --all-features`
- [ ] `cargo xtask validate-manifest`
- [ ] targeted `cargo xtask module validate <slug>`
- [ ] targeted `cargo xtask module test <slug>`
- [ ] `npm run verify:docs`
- [ ] `npm run verify:i18n:ui`
- [ ] `npm run verify:i18n:contract`
- [ ] `npm run verify:storefront:routes`, if storefront/runtime routing contract is affected
- [ ] `powershell -ExecutionPolicy Bypass -File scripts/verify/verify-architecture.ps1`, if architecture/runtime boundary changed

## Open Blockers

- [ ] Do not turn this document into a list of one-time CI errors or GitHub-specific workarounds.
- [ ] Record local prerequisites and environment blockers briefly and separately from the contract layer.
- [ ] Any new quality gate should first be described as a locally reproducible workflow, and only then as a CI integration.

## Related Documents

- [Main Verification README](./README.md)
- [Foundation verification](./platform-foundation-verification-plan.md)
- [Performance baseline](../architecture/performance-baseline.md)
- [Runtime guardrails](../guides/runtime-guardrails.md)
- [`rustok-module.toml` Contract](../modules/manifest.md)


## Docs quality gates (DOC-07 baseline)

The purpose of this block is to establish canonical docs quality gates that
must be executed for PRs with documentation changes.

### Canonical platform gate

Run the unified documentation verifier:

```bash
npm run verify:docs
```

This gate executes:
1. `npm run verify:adrs` (ADR governance, ordering, required sections, relations);
2. `npm run generate:docs-topology -- --check` (synchronization between `modules.toml` and documentation tables/diagrams);
3. Malformed literal escape detection (`\n`, `\t` text escapes);
4. Internal relative markdown links and anchor validity;
5. Forbidden stale terminology guard;
6. Canonical YAML front matter metadata schema (`doc_type`, `status`).

### Supplementary tooling (changed files)

1. Markdown syntax on changed files:

```bash
npx --yes markdownlint-cli <changed-files>
```

2. External link-check on changed files (optional):

```bash
lychee --no-progress <changed-files>
```

### Status rules

- `pass` — command completed with `exit code 0`;
- `fail` — command completed with non-zero `exit code`;
- `blocked` — command cannot be executed due to environment limitations
  (e.g., `lychee` binary not available).

For `fail`/`blocked`, a `Verification Evidence` block with the reason and
follow-up task is mandatory in the PR.

### Boundaries of this document

This plan captures the verification contract and does not replace CI workflow files.
Integration into CI is done as a separate change when explicitly requested.
