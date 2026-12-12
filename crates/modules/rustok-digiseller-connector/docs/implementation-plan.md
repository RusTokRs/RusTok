# DigiSeller Connector implementation plan

## Scope
Create the opt-in `digiseller_connector` module, then move the supplier protocol
from `apps/digiseller`. The project build will select the connector after
cutover validation; Core and generic Digital Keys will not select it.
The connector is stateless. Digital Keys owns inventory, receipts and key
disclosure; seller and tenant bindings must not alter replay identity.

Before enabling the connector, verify the same signed callbacks and paid
orders as the existing service, including a duplicate across cutover and
an unavailable or unbound seller. Use the Digital Keys owner's typed
operation boundary for allocation and audit. Then retire the standalone
app and update deployment instructions together. No Magento change.

## Current state
- Runtime identity: scaffolded, not independently verified
- Domain operations: not_started
- Data schema and persistence: not_started
- UI surfaces: No UI packages requested.
- UI readiness: not applicable; no UI packages or live UI routes
- No business functionality or runtime transport parity is claimed.

## FFA/FBA status

- FFA status: `not_started`
- FBA status: `not_started`
- Evidence: No UI packages requested. No owner operations, native/GraphQL parity or live client parity are verified.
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
- Recovery invariants: no persistent state or mutation path exists; release execution,
  predecessor retention and rollback are unverified. Specify epoch/idempotency
  invariants when owner operations are implemented.

## Local work phases
- [x] Define native module runtime metadata and contract tests.
- [ ] Specify domain rules, owner service/DTO commands and typed context/errors.
- [ ] Design real persistence and migrations if required.
- [ ] Preserve the headless contract; add UI only if a real owner API and new product scope justify it.
- [ ] Verify runtime, FBA/FFA evidence, registration and release readiness.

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
- `cargo test -p rustok-digiseller-connector --lib`

## Change rules
Synchronize implementation, manifest, local contracts and central registry.
Do not promote FBA/FFA readiness without executable evidence.
