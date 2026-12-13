# Optional AI Order status binding

- Date: 2026-12-12
- Decision status: Accepted
- Implementation status: In progress
- Owners: AI, Order, Distribution and Modules
- Extends: [Settings](./2026-09-22-platform-module-settings-architecture.md), [Owner ports](./2026-11-11-canonical-fba-owner-ports.md)
- Supersedes: [Automatic native connector membership](./2026-12-08-module-presets.md#automatic-native-connectors) for AI Order status only
- Superseded by: None

## Context

The former AI Order connector had no schema, worker, protocol or independent
operation. Its only contribution was one reader factory. The installation
identity duplicated the selection of two owners. The ability to refuse
enrichment is a real tenant choice.

## Decision

Select the embedded reader with the existing AI and Order features and
registered owners. Distribution binds the AI contract to Order once. Keep
the two advisory tasks available without live data. Blog, Product and
Media keep their published lifecycle until independently converted.
A new installable integration requires an independent responsibility.

## Sources of truth and ownership

Order owns status. AI owns the advisory tasks and the static tenant setting
`order_status` with values `inherit`, `enabled` and `disabled`. Modules
owns settings persistence. The serving manifest supplies the reviewed
boolean `settings.integration_defaults."ai.order_status"`. Shipped profiles
with the pair set it to true. Absence supplies no inherited grant.
Defaults survive owner removal and never select a module.

## Invariants

### Allowed states

Either owner can be absent. A compiled reader is usable only with both
owners registered and currently enabled, an affirmative choice, and
current tenant-wide read authority.

### Forbidden states

No pair slug, feature or dependency in new builds. No reverse owner
dependency, direct table lookup, checkout handle, cross-tenant data or
automatic mutation. Never expose partial batches on denial.

## Non-goals

Paid inference configuration, remote Order transport and automatic
upgrade of installed compositions remain separate.

## Data, transaction, and concurrency boundary

Use the existing static settings writer, revision and operation receipts.
Read through owner contracts with one bounded deadline per batch. Keep
live snapshots out of run metadata. Both traces are sensitive and
contain only request counts and diagnostics. Never mutate orders or module intent
during discovery, startup or a read.

## Context dimensions

Use the authenticated tenant, user, effective permissions, persisted grants
and role. Preserve the task locale and trace. A customer's own-row scope
cannot authorize staff-wide enrichment.

## Events and projections

An advisory read emits no Order events. The ordinary AI run remains under
AI lifecycle. Settings updates use the existing Modules lifecycle.

## Failure semantics

Missing or conflicting authority, unavailable owners, invalid snapshots
and timeouts omit the entire enrichment. Missing text-task permission
denies execution before inference.

## Migration and cutover

For a fresh composition use the new contract directly. For an installed
composition require a separately admitted maintenance transition. Preserve
the old profile default independently of tenant overrides. Map absent or
null to inherit and explicit true or false to enabled or disabled. Reject
unknown settings, conflicting destinations, stale reviews and ordinary
dependents. Never treat an old row as permission. Keep unconverted data
intact and block enrichment pending reconciliation. Do not switch a live
bundle without draining work, matching settings revisions and rollback
evidence in the [cutover checklist](../docs/modules/module-presets-plan.md#87-cutover-checklist-for-each-pair).

## Alternatives considered

An additional hidden feature would preserve pair selection. Moving the
reader to AI would import the Order runtime into advisory-only builds.

## Verification

Check both feature dimensions, actual registration, database-backed
grants, denial after revocation, tenant isolation, owner disablement,
inherited and explicit choices, the provider input and degraded results.
Verify manifest selection and operator settings in both clients.

## Consequences

The reviewed source has one fewer module. Live installations retain their
previous composition until a reviewed, reversible rollout is supported.
