# Implementation plan for `rustok-tax`

## Current state

`rustok-tax` owns tax calculation policy; the neutral `TaxCalculationPort`,
request/response DTOs and request/result invariants live in the portable `rustok-tax-ports`
package without database or owner-runtime dependencies. Cart and order retain
typed `provider_id` tax snapshots; Cart receives a host-selected port and checks
the same result invariants before persisting its retained snapshot. The default
`region_default` provider preserves current region-based behavior.

This module has no module-owned UI. `calculate_tax` is a read-like port with a
required deadline and typed `PortError` mapping; it must not require write
idempotency.

Tax is the embedded scaffold reference for a native provider without owner
storage or Page Builder participation. The [file map](./README.md#file-map)
shows the domain, DTO, service and port boundaries. The real in-process port
checks both intermediate tax-line overflow and aggregate overflow. Invalid
arithmetic maps to the existing `tax.validation` envelope.

The canonical root wrapper and the owner `TaxService` port implementation retain
correlation plus safe context, request, and detail shape. Local attribution uses stable
error codes only. Policy admission records a closed error-kind label, retryability, and
message presence/length while returning the original `PortError` unchanged; it does
not record the complete envelope, message text, or debug-kind output. Raw tenant,
actor, channel, causation, provider, identifier, financial, and validation-detail
values are not written by the hardened tax calculation diagnostics. Public error
envelopes, provider behavior, and validation order remain unchanged.

## FFA/FBA boundary

- FFA status: `not_started`
- FBA status: `boundary_ready`
- Structural shape: `no_ui_boundary`
- FBA provider contract: `TaxCalculationPort` / `tax.calculation` in
  `crates/modules/rustok-tax/contracts/tax-fba-registry.json`.
- Static and executable no-compile evidence:
  `crates/modules/rustok-tax/contracts/evidence/tax-contract-test-static-matrix.json`
  and `crates/modules/rustok-tax/contracts/evidence/tax-runtime-contract-smoke.json`.
- Diagnostic source evidence:
  `crates/modules/rustok-tax/contracts/evidence/tax-calculation-diagnostic-safety-source.json`
  and
  `crates/modules/rustok-tax/contracts/evidence/tax-calculation-diagnostic-safety-source-review.json`.
- `scripts/verify/verify-tax-fba.mjs` locks provider metadata, root construction,
  port semantics, plan/registry evidence, and fallback metadata.
- `scripts/verify/verify-tax-calculation-policy-context.mjs`,
  `scripts/verify/verify-tax-calculation-error-context.mjs`, and
  `scripts/verify/verify-tax-calculation-local-context.mjs` lock bounded owner policy,
  owner mapper, and post-delegation context retention without promoting runtime
  evidence.

## Public contract extraction (2026-12-23)

The Tax owner retains compatibility exports and the canonical in-process adapter.
The new public package is storage-free and strict FBA-layout compatible. Native
server composition selects the provider only if Tax is installed, while explicit
embedded Commerce compatibility binds the same owner factory. Cart's normal
graph has no Tax/Region/Fulfillment runtime imports; an unavailable Tax provider
refuses regional Cart writes without manufacturing a tax-free total. Cart bounds
provider wait and reuses the portable result validation (including target and
currency scope, exemption, summed total and Decimal bounds); the retained tax
lines use canonical monetary currency precision. The full Cart write transaction
rolls back on invalid requests, replies and timeouts. The owner and Cart use
the same portable request admission before any selected provider is invoked.
Remote transport and adoption remain separate rollout gates.

Verification: 17 Tax owner tests, 114 Cart tests and both server-selected provider
tests passed. Strict FBA layout and the all-targets Clippy checks for Tax, Tax
ports and Cart passed. The Tax ports normal/build tree excludes the Tax owner
runtime and database packages. The Cart normal/build tree contains no other
registered owner runtime; source guards confirm explicit provider choice and
request/result adoption. The existing remote adapter profile remains untested.

## Open results

1. **Execute runtime contract and fallback evidence.** Run tax calculation
   through the canonical in-process and remote-adapter profiles before considering
   FBA promotion.
   **Depends on:** cart consumers and a provider runtime environment.
   **Done when:** deadline, typed validation errors, context retention, fallback
   profiles, and provider-id snapshot propagation have executable evidence.

2. **Close compatibility and consumer context gaps.** Audit direct callers of
   `rustok_tax::ports`, migrate production construction to the canonical root
   wrapper, and retain consumer-side transport context across cart/commerce
   boundaries.
   **Depends on:** mounted consumer inventory and transport ownership.
   **Done when:** production callers cannot bypass canonical construction and
   transport diagnostics retain safe request shape without raw tax payloads.

3. **Extend tax rules without bypassing the provider boundary.** Add
   jurisdiction metadata and rules beyond flat regional rates through the
   module-owned calculation contract.
   **Depends on:** region policy and a defined jurisdiction data model.
   **Done when:** rule selection is deterministic, serialized snapshots retain
   the selected provider, and cart/order totals agree.

4. **Add external engines through a registry, not cart logic.** Introduce
   provider registration and external adapters only after their failure,
   fallback, and operational ownership are explicit.
   **Depends on:** approved provider integration and operational credentials.
   **Done when:** adapter errors remain typed, no external adapter persists tax
   state, and the recovery procedure is documented.

## Verification

- `node scripts/verify/verify-tax-calculation-local-context.mjs`
- `node scripts/verify/verify-tax-calculation-policy-context.mjs`
- `node scripts/verify/verify-tax-calculation-error-context.mjs`
- `node scripts/verify/verify-ecommerce-public-port-error-safety-v2.mjs`
- `npm run verify:tax:fba`
- `cargo xtask module lint tax --embedded`
- `cargo test -p rustok-tax --lib`
- Targeted tax calculation, snapshot propagation, and region-policy tests.

## Change rules

1. Keep tax policy and provider selection in this module.
2. Update local documentation, `rustok-module.toml`, and cart/order contracts
   with any calculation or provider change.
3. Update this status block and `docs/modules/registry.md` with an FBA boundary
   change.
4. Keep diagnostics correlation-aware and shape-only; never route on public messages
   or log complete `PortError` envelopes, raw tax identities, values, provider payloads,
   or internal validation text.
