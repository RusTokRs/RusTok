# AI Product Connector implementation plan

## Scope
Replace direct Product contracts and special-purpose server-to-AI wiring with
one optional native connector. Keep product attributes advisory, localized
copy behavior, and owner revision and idempotency rules.

## Current state
- Reviewed membership derives from the selection of both AI and Product.
- Host-selected embedded and external Product profiles remain supported;
  a mixed profile cannot authorize a copy write.
- Tenant policy and caller permissions gate reads and copy. A response for
  another tenant or product is not used as an AI projection.
- FFA: not applicable (no UI). FBA: existing host-owned Product provider, not
  a newly published remote protocol.
- Source composition does not deploy the connector to a running host.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `data boundary: none`
- Native migrations: none
- Supported migration policy: none
- Predecessor standby strategy: none
- Rollback eligibility: `DeniedMaintenanceOnly`
- No connector state or independent events. Live release adoption and rollback
  are not established by local fixtures.

## Local work phases
- [x] Define the narrow AI read/copy binding and native module wiring.
- [ ] Verify rollout and removal on an admitted deployment.

## Verification
- `cargo xtask module lint ai_product_connector`
- `cargo xtask module validate ai_product_connector`
- `cargo test --locked -p rustok-ai-product-connector --lib`
- `cargo test --locked -p rustok-ai --features server --lib direct_product`
- `cargo test --locked -p rustok-manifest`
- Run the Product runtime composition and gRPC deployment source guards.
  Loopback AI fixtures exercise Product owner ports; they are not a live
  deployment or a paid inference run.

## Change rules
Keep AI's contract narrow. Do not synthesize Product facts or bypass the
owner's revision and idempotency checks.
