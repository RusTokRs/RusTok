# Commerce tenant-locale owner cutover

Status: `runtime_verified` (scoped native tests, 2026-12-24)

## Finding

`StoreContextService` previously queried `tenants.default_locale` and
`tenant_locales` directly and normalized locale tags with a package-local
lowercasing rule. That made commerce a second authority for tenant locale
policy, bypassed the tenant owner's revisioned policy projection, and diverged
from canonical locale semantics such as `pt_br -> pt-BR`.

Severity: `P1` cross-module ownership and multilingual consistency defect.

## Source correction

- `StoreContextService` receives a selected `TenantStorefrontReadBinding` with
  `TenantReadPort` and `TenantLocalePolicyPort` from the portable Tenant package.
  The host selects the pair; detached callers and tests bind it explicitly.
  No Commerce constructor opens Tenant storage.
- Tenant existence and active-state admission use `TenantReadPort` with an
  explicit deadline and `include_inactive: false`.
- Default and enabled locales come from `TenantLocalePolicyPort`; commerce no
  longer reads tenant owner tables.
- Requested locale normalization uses `rustok_api::TenantLocale` instead of a
  package-local normalizer.
- Tenant admission and language policy reads are separate. Each response is
  checked against the requested tenant. The active tenant identity is used for
  admission only, not as a second default-locale authority: a save between the
  reads may legitimately return a newer policy with a different default.
- Region lookup receives the locale selected by tenant policy, not a raw
  disabled or unknown locale supplied by the requester. A populated policy
  must contain one enabled default matching the owner default. Only the
  legacy zero-revision empty projection keeps the default-only behavior.
- Cargo declares the portable Tenant contract only in normal/build profiles;
  `rustok-module.toml` and `CommerceModule::dependencies()` retain the Tenant
  deployment requirement. Caller-side deadlines cap both selected reads.

## Retained evidence

- `scripts/verify/verify-commerce-tenant-locale-boundary.mjs` rejects direct
  tenant SQL, the removed local loaders/normalizer, or dependency declaration
  drift.
- `context_service_test::resolve_context_uses_owner_canonical_locale_tags`
  inserts `pt-BR`, requests `pt_br`, and requires the owner-canonical `pt-BR`
  result.
- Retained regression sources cover a default switch between owner reads,
  a foreign or malformed policy projection, and region presentation after a
  requested language is disabled.
- The shared commerce SQLite fixture now contains the current tenant locale
  `policy_revision` and `updated_at` columns required by the owner entity.
- Focused verification uses formatting, the source guard,
  `cargo check -p rustok-commerce --test context_service_test`,
  `cargo test -p rustok-commerce --test context_service_test`, and
  `cargo xtask module validate commerce` on one SHA.

## Current verification

The scoped context suite passed 11/11 on the selected Tenant binding.
The tests verify explicit owner withdrawal over a valid local tenant, the
current owner locale policy, foreign/inactive tenant refusal, malformed and
duplicate locale policy refusal, and caller-side deadlines for both reads.
The native delivery and fresh-payment cases also refuse withdrawal while
historical payment reuse still succeeds. Strict Tenant ports layout and the
locked table/architecture guards passed; this does not promote Commerce FBA/FFA status. Broader deployment and remote-profile gates remain governed by
`crates/modules/rustok-commerce/docs/implementation-plan.md`.
