# DigiSeller Connector implementation plan

## Scope
Create the opt-in `digiseller_connector` module, then move the supplier protocol
from `apps/digiseller`. The project build selects the connector; Core and generic Digital Keys omit it.
An explicit tenant binding is required to mount callbacks.
The connector is stateless. Digital Keys owns inventory, receipts and key
disclosure; seller and tenant bindings must not alter replay identity.

Before enabling the connector, verify the same signed callbacks and paid
orders as the existing service, including a duplicate across cutover and
an unavailable or unbound seller. Use the Digital Keys owner's typed
operation boundary for allocation and audit. Then retire the standalone
app and update deployment instructions together. No Magento change.

## Current state
- Runtime identity: project-only native callback registration with tenant and effective-policy gates.
- Supplier implementation: shared signed stock/order routes, marketplace checks,
  and a typed stock gateway. The standalone app is a compatibility launcher.
- Native host composition: calls the shared Digital Keys owner operations after canonical service authentication.
- Data schema and persistence: not applicable; the connector owns no tables.
- UI surfaces: No UI packages requested.
- UI readiness: not applicable; no UI packages or live UI routes
- Native runtime transport parity is not verified.

## FFA/FBA status

- FFA status: `not_started`
- FBA status: `not_started`
- Evidence: No UI packages requested. Legacy callback coverage was moved with the supplier implementation; native admission and cutover are not verified.
- Last verified at (UTC): not verified; record scoped execution evidence before promotion.
- Owner: digiseller_connector module owner.

### FBA owner ports and deployment

Use the [canonical FBA layout](../../../../docs/backend/module-backend-implementation.md#remote-fba-module-layout)
for each published owner contract. Put real ports and their DTOs in
`ports/` (`rustok-digiseller-connector-ports`). The owner implements the same ports in-process
and through optional gRPC adapters when an actual caller needs one. This
connector is embedded in RusToK and does not add a standalone binary.

Choose providers in the host and keep data ownership and transactions in the
owner. Configuration, schemas and policies stay with their defining owners;
values attached to this owner's records stay in this owner's transactions.
Apply the same layout when converting an existing owner. Run
`cargo xtask module lint digiseller_connector --fba` after publishing the ports package and
verify both execution profiles before promoting readiness.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `data boundary: none`
- Native migrations: none
- Supported migration policy: none
- Predecessor standby strategy: none
- Rollback eligibility: `DeniedMaintenanceOnly`
- Recovery invariants: the connector stores no state; Digital Keys receipts retain
  the same tenant, OAuth client and invoice identity across deployments. Release
  execution, predecessor retention and rollback are unverified.

## Local work phases
- [x] Define native module runtime metadata and contract tests.
- [x] Move supplier routes and behavior into the connector and leave a thin compatibility launcher.
- [x] Compose the native provider through the Digital Keys owner and canonical service
  authorization; do not replace the existing OAuth client identity with a module ID.
- [x] Mount callbacks only with an enabled connector and an exact seller / tenant
  binding. Opt the project build in without changing generic Digital Keys or Core.
- [ ] Align [Digital Case](../../../../modules.digital-case.toml) with the
  [mandatory package dependency](../rustok-module.toml) and runtime metadata.
  Reject a reviewed connector without Digital Keys before a build is queued.
  Verify Digital Keys alone, both together and connector opt-out without
  changing stock or Core defaults. Repeat the [subset check](../../../../docs/modules/module-presets-plan.md#before-accepting-a-pilot-build).
  Digital Case now declares the owner edge. The [focused selector CI](../../../../.github/workflows/digital-case-composition.yml)
  verifies the 32 subsets, early omission refusal and an edited stock
  installer input. [Run 51822026021](https://github.com/RusTokRs/RusTok/actions/runs/51822026021)
  on `64f2277621357602f749fa6663f0829a31a78d29` passed all three exact
  selector tests and scoped formatting: 24 valid subsets and eight early
  missing-dependency refusals, plus refusal of the edited installer input.
  Host preview, queue and installed behavior remain open.
- [ ] On the [installed pilot](../../rustok-digital-key/docs/implementation-plan.md#installed-operator-scenario),
  exercise signed stock and order callbacks, invalid signatures, an unbound
  seller, missing payment, pending issuance and insufficient stock. Disable
  the connector for one tenant and verify unrelated stock operations continue.
- [ ] In staging issue a paid order through the standalone launcher. Replay
  it through the native callback with the same tenant, OAuth Service client,
  store binding and invoice. Include a lost response and concurrent retries.
  Verify the original receipt and goods, one allocation and an audit for
  each authorized disclosure. Keep keys and callback bodies out of evidence.
- [ ] Verify a new paid order on the native route before switching production
  traffic. Retire the launcher and update deployment guidance only after
  the cutover checks pass.

## Reference verification

Use the [integration steps](./README.md#connecting-a-capability) to record
how each implemented owner operation binds to a platform capability.

Use the [file placement rules](../../../../docs/backend/module-backend-implementation.md#file-placement-for-reference-capabilities)
and the [storage and Page Builder reference variants](../../../../docs/backend/module-backend-implementation.md#storage-and-page-builder-reference-variants)
to select paths for each implemented capability.

Use the [applicable reference evidence matrix](../../../../docs/backend/module-backend-verification.md#applicable-reference-evidence)
to record scenario names, exact commands, revision, build/database profile,
prerequisites and results in this plan as owner operations are implemented.
Record an owner-contract reason for each inapplicable family; missing execution
infrastructure leaves applicable evidence pending. Test counts and static guards
alone do not establish behavioral coverage.

If persistence is introduced, verify the same owner invariants on PostgreSQL
and SQLite within their supported profiles through real migrations. PostgreSQL
is the production profile; SQLite is local/demo/test. Database generation is not
provided by this identity scaffold.

Reuse the canonical backend, FFA/UI and i18n libraries for implemented consumers;
do not add unused layers or dependencies to fill the reference checklist.

## Verification
- `cargo xtask module lint digiseller_connector`
- `cargo xtask module validate digiseller_connector`
- `cargo check -p rustok-digiseller-connector`
- `cargo test -p rustok-digiseller-connector --features standalone --lib`

### Local static evidence (2026-12-12)

- Passed: cargo check --offline -p rustok-digiseller.
- Passed: cargo check --offline --locked -p rustok-digiseller-connector --no-default-features.
- Passed: cargo check --offline --locked -p rustok-digiseller-connector --features standalone --tests.
- Cargo dependency graph: absent for server mod-digital_key, present for server
  mod-digiseller_connector. This checks compile-time selection, not mounted routes.
- Stock manifest feature check passed. No test executed; callback execution and
  native availability/disablement belong to the consolidated verification.
- The pilot runner checks callback absence and stock through native authorization
  without contacting DigiSeller. It does not substitute for paid-order and replay
  validation across cutover on staging.

## Change rules
Synchronize implementation, manifest, local contracts and central registry.
Do not promote FBA/FFA readiness without executable evidence.
