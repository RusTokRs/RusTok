# Implementation plan for `rustok-workflow`

## Platform processes and Automation

The [accepted split](../../../../DECISIONS/2026-12-22-workflow-and-automation.md) governs new work.
Preserve journal identities and transactional signal delivery. Introduce typed
plans, durable suspension, retry, cancellation and recovery on the existing
execution path. Move the builder and connectors to Automation. Test the engine
with Automation both absent and enabled. Exercise restart, concurrent wake,
wrong tenant, late signal, version change, failure and compensation. Treat
prior cron and signal evidence below as evidence for those paths only.

## Contract package

- [ ] The [ports package](../ports/Cargo.toml) enables the API server feature
  and imports SeaORM. The [native factory](../ports/src/lib.rs) accepts a
  database connection. Separate composition from the portable scenario
  contract. Verify a consumer without server or storage dependencies, then
  check the embedded binding, denied submission and replay with Automation.
  Rerun the [layout check](../../../../docs/research/fluid-backend-architecture-unified-plan.md#contract-package-layout-checks).

## Workflow signal delivery verification

On 2026-12-08, the `emit_event` path passed on PostgreSQL 16.13 through
Outbox and both bundled and external Apache Iggy 0.10.0. The local fixture
used the Workflow service and registered listener with the regular delivery
components. Each profile committed the emitting step, ran the exact signal
trigger once, and stopped the signal chain before returning to the originating
Workflow. Re-delivery to a restarted listener reused the completed execution.

Both Iggy runs used the candidate schema without `sys_events`. The initial
signal committed with the WAL publisher stopped. After the publisher restarted,
the Iggy consumer acknowledged both signals. A fresh consumer group replayed
the same broker messages, and the execution journal retained the original
execution IDs. Production installer admission is tracked in the
[Events implementation plan](../../../libs/rustok-events/docs/implementation-plan.md#before-the-first-stable-release).

## Current state

The Workflow owner supplies typed process and scenario admission, a pinned
non-cron execution cursor, transactional signal delivery and fenced cron
execution. Automation supplies the builder, templates and integration
steps. Both packages use existing Workflow permissions. The cutover avoids
a second journal or a destructive rename.

## Durable waits and resumable executions

The new migration adds the plan, current position, active flag, generation,
attempt count, compensation progress and due time. Timer and signal waits
release the worker. A restart uses the stored plan. The owning activity
must remain registered at the pinned revision. The worker and execution
controls use the same claim mechanism. Old unresolved runs without cursors
remain visible for manual inspection.

## FFA/FBA boundary

- FBA status: `boundary_ready`
- The `WorkflowReadPort` projection is declared in `crates/modules/rustok-workflow/contracts/workflow-fba-registry.json`.
- [Static contract matrix](../contracts/evidence/workflow-contract-test-static-matrix.json) and [read projection smoke](../contracts/evidence/workflow-read-projection-runtime-smoke.json) cover the read boundary only.


The embedded process and scenario contracts live in the nested ports package.
The read projection remains available. The admin surfaces expose execution
inspection and controls. Tenant scenario editing and templates moved to
Automation. No independent network deployment is claimed.

## Verification

The scoped SQLite tests exercise identity replay, typed plan drift, wrong
tenant and step, competing wakes, interrupted external dispatch, safe retry,
cancellation, compensation, author withdrawal, signal delivery and cron
fencing. Run the following checks after changes.

```sh
cargo test -p rustok-workflow --lib
cargo test -p rustok-workflow-ports
cargo test -p rustok-automation --lib
cargo test -p rustok-automation --test scenario_graphql
cargo test -p rustok-workflow-admin -p rustok-automation-admin --lib
cargo check -p rustok-workflow-admin -p rustok-automation-admin --features ssr
cargo xtask module validate workflow
cargo xtask module validate automation
npm run verify:manifest
npm run verify:docs
npm run verify:adrs
```

## Local evidence on 2026-12-23

The engine tests reproduced a lost external response and restart, rejected a
second dispatch, fenced the old owner and required a human decision with
evidence to close the run. The original step receipt survived closure. The
[scenario integration test](../../rustok-automation/tests/scenario_graphql.rs)
composed the two module registrations and GraphQL objects over SQLite. It
verified a manual draft, a false condition, withdrawal for one tenant and
cross-tenant journal isolation. The process contract example passed as a
Rust documentation test. Both individual module validations passed.
The final scoped run passed 47 Workflow, 12 Automation and 3 ports unit
tests, 19 Leptos admin tests and 12 Next.js admin tests. Both Leptos
packages also compiled with SSR enabled. The GraphQL test denied an
attempt by a journal reader to submit a reconciliation decision.

The repository manifest check stops on an existing mismatch between the
Marketplace Listing admin dependency and the selected module inventory.
It also fails on the pre-split checkout. No Marketplace module was activated
as part of this change. The standalone admin delivery verifier reports
the same pre-split issues with the host enabled-module resource and the
page-builder backlog count. Neither module uses a client-only resource
for its main screen.

## PostgreSQL and browser verification on 2026-12-23

PostgreSQL 16.13 passed three consecutive runs of the process test. Set
`WORKFLOW_TEST_POSTGRES_URL` to a disposable PostgreSQL database with
schema creation privileges and run the following command.

```sh
cargo test -p rustok-workflow --lib postgres_upgrade_and_process_recovery -- --ignored --nocapture
```

Each run creates an isolated schema, applies the prior migrations and seeds
a definition and a completed execution. The continuation upgrade preserves
both. The test rolls the migration back before admission and applies it
again. A child process exits after a simulated HTTP dispatch, before a
response. The test advances due times and releases three independent
processes together through a database barrier. They call the worker's
`recover_due` entry point. The 24 timers complete with one receipt each.
The interrupted call retains one ambiguous receipt. Recovery does not
redeliver it. Rollback is refused while there is active work, an unresolved
effect or a recorded operator decision. The test removes the schema on
success.

Chrome with Playwright exercised the Next.js Workflow detail component
and Leptos WorkflowAdmin compiled for CSR. Isolated browser hosts supplied
a test session and routed requests to the composed GraphQL schema backed
by PostgreSQL. The Next.js host supplied translation keys. Both clients
inspected a wait, submitted an approval and confirmed cancellation of a
different run. A direct database read confirmed two completed executions
with the expected JSON signal and two cancelled executions. The first
Leptos run exposed a nonreactive confirmation label. The successful repeat
required the visible confirmation before submitting the mutation.

## Local host verification on 2026-12-23

The full Rust server ran with Automation, the Workflow scheduler and a
separate PostgreSQL 16 database. Both modules were enabled for the demo
tenant. The development host used that tenant as the fallback for direct
browser navigation. Chrome opened a protected journal without a session in
each client and reached the respective sign-in form. The checks used a local
superadmin account through those forms.

The first embedded Leptos list click dropped the admin mount and returned
404. With the links resolved in the host context, both the process name
and the details action opened the same journal. The overview link cleared
the selection without leaving the mount.

In Next.js and Leptos CSR, inspect a pending wait, submit `approve` with
`{"approved":true}`, then confirm cancellation of a separate waiting run.
Both clients showed the same four final states after a fresh login and a
page reload. PostgreSQL contained two completed runs with that signal,
two cancelled runs without a signal and one step record per run.

A manual run persisted a 45-second delay. The server stopped and restarted
before the deadline. PostgreSQL recorded completion 402 ms after the stored
deadline. The Next.js journal showed the completed run.

## Open results

Production data, remote side effects, deployed authentication policies
and SSR hydration remain outside this local verification.
Before release, repeat the cutover against a representative backup and
verify the deployed worker and admin profiles.

## Change rules

Keep immutable native plan revisions, tenant policy and journal authority
inside their declared boundaries. Preserve prior activity implementations
until pending runs finish. Add release evidence here and in the
[Automation plan](../../rustok-automation/docs/implementation-plan.md).
