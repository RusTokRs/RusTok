# AI Order Connector implementation plan

## Scope
Replace the direct AI-to-Order status dependency and special-purpose server
wiring with an optional native connector. No changes to order writes,
checkout, billing, provider routing or the advisory tasks' response shape.

## Current state
- Automatic native membership requires both AI and Order.
- The adapter only reads a same-tenant status projection after effective module
  policy and read permission checks.
- Without status enrichment, AI preserves degraded advisory behavior.
- FFA: not applicable (no UI). FBA: embedded owner binding, no remote claim.
- Source composition does not change admitted deployments or tenant activation.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `data boundary: none`
- Native migrations: none
- Supported migration policy: none
- Predecessor standby strategy: none
- Rollback eligibility: `DeniedMaintenanceOnly`
- The connector creates no durable data. Release adoption and operational
  retirement are not established by local fixtures.

## Local work phases
- [x] Define the embedded read boundary, module wiring and owner projection.
- [ ] Verify native rollout and removal on an admitted deployment.
- [ ] Publish a separate-process transport only if a real consumer needs it.

## Verification
- `cargo xtask module lint ai_order_connector`
- `cargo xtask module validate ai_order_connector`
- `cargo test --locked -p rustok-ai-order-connector --lib`
- `cargo test --locked -p rustok-ai --features server --lib direct_order_`
- `cargo test --locked -p rustok-manifest`
- SQLite proves the narrow owner lookup, permission and tenant isolation.
  It is not PostgreSQL or release-adoption evidence.

## Change rules
Keep AI's consumer contract narrow and Order authoritative for saved facts.
Do not add checkout commands or synthesize missing Order data in the connector.
