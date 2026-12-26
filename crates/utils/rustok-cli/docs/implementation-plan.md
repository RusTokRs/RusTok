# Implementation Plan for `rustok-cli`

## Current state

`rustok-cli` is the terminal-facing runner outside the production HTTP server.
It aggregates selected providers from `rustok-cli-registry`, normalizes command
arguments into `CommandRequest`, rejects duplicate namespace/name registrations,
and dispatches commands asynchronously. `run_with_environment` creates
`RuntimeComposition` from the environment for commands that use the ambient
runtime. Explicit-target command descriptors keep installer bootstrap
independent of ambient database and instance settings.

The generated registry now contains real owner-local providers, including the
complete standalone `rustok-modules-cli` authoring command set: `module init`,
`validate`, `test`, `build`, `package`, `publish`, and `inspect`.

## Operator diagnostics

First operator task for the [platform roadmap](../../../../docs/roadmaps/platform-delivery.md).
`rustok-cli list --json` inventories commands. `module inspect` and
`module test` serve artifact authors. Native workspace checks stay in
[`xtask`](../../../../xtask/docs/implementation-plan.md#isolated-module-checks)
and repository analysis stays in Doctor.

Installer apply and status now distinguish typed recovery-required outcomes
from exact session absence and unavailable observations. The status adapter
projects only redacted owner evidence, with no fallback from an explicit ID
to latest. The stock CLI runner redacts ambient runtime initialization
failures while preserving its nonzero exit. The
[installer CLI focused workflow](../../../../.github/workflows/installer-cli-preflight.yml)
tests the exact lookup on disposable PostgreSQL and the stock Core command.
[Run 51841820729](https://github.com/RusTokRs/RusTok/actions/runs/51841820729)
passed 15 exact tests, the Core CLI binary build, exact/latest/missing status
checks, redacted runtime-refusal output and formatting on
`beeb97e960a49bd7aed3bf24de13155d2415306e`. This is not automatic recovery
or a mounted installed-release rehearsal.

- [ ] Explain a Digital Keys posting refusal through the
  [Modules policy projection](../../../modules/rustok-modules/docs/implementation-plan.md#operation-diagnostics)
  and authorized owner observations. Require an explicit target and
  appropriate authority. Distinguish a missing binding, tenant withdrawal,
  refused actor and unreachable instance. A local CLI build cannot attest
  to another process's registered routes or health.
- [ ] Register through the selected provider. Test identical redacted
  reasons and safe next actions in human and structured JSON output,
  deterministic exit codes and unattended execution. Provide a dry run
  for supported mutations. Explanation itself remains read-only.
- [ ] Extend discovery to mounted routes, providers, event listeners,
  failed deliveries, schedules, workers, migrations and cache health as
  their owners expose observations. Share authorized reads with Admin.

## First developer scenario

- [ ] Publish one repeatable path from a fresh checkout to a seeded content
  instance and a validated new module. Connect the existing dev bootstrap,
  starter blueprint, native module scaffold and owner-provided CLI commands
  in the quickstart. Verify the documented commands and their structured
  failure modes on a clean environment. Add a convenience command only if
  the verified path exposes repeated orchestration the current tooling cannot
  express cleanly. Production apply and rollout remain in the
  [Installer plan](../../rustok-installer/docs/implementation-plan.md).

## FFA/FBA boundary

- FFA status: `not_started`
- FBA status: `not_started`
- Structural shape: `no_ui_boundary`
- The runner owns parsing, listing, output, exit codes, and runtime bootstrap.
  Domain modules own command implementations in their own `cli/` adapters;
  `apps/server` remains a runtime composition root, not a command dump.

## Open results

1. **Completed: register real module-local CLI providers.** Generated registry
   metadata wires owner `cli/` adapters through `[provides.cli]`; the current
   module authoring provider exposes the complete authoring command set without
   a server, worker transport, OCI/signing client, AI, or Alloy dependency.
   **Verification:** `node scripts/generate/generate-cli-registry.mjs --check`
   and `node scripts/verify/verify-module-authoring-cli.mjs`.
2. **Move the first server task, seed, or migration into that typed command.**
   Done when the former workflow is invoked through the provider contract with
   structured output and correct exit behavior rather than a server-local task
   entrypoint.
   **Depends on:** priority 1 and the selected workflow owner.
   **Verification:** `cargo test -p rustok-cli --quiet` and a focused command
   execution test.
3. **Completed: module authoring flow parity.** Test, build, package, inspect,
   and publish now use `rustok-modules-cli`. Build and publication policy remain
   in owner controls rather than the terminal runner; author publish creates a
   review request and cannot perform admission or final approval.

## Verification

- `cargo test -p rustok-cli --quiet`
- `cargo run -p rustok-cli --quiet -- list --json`
- `node scripts/generate/generate-cli-registry.mjs --check`
- `node scripts/verify/verify-api-surface-contract.mjs`

## Change rules

1. Keep terminal UX and runtime construction in `rustok-cli`.
2. Keep provider contracts in `rustok-cli-core` and selected wiring in
   `rustok-cli-registry`.
3. Keep module commands in owner-local adapters and update their documentation
   with a changed command contract.
