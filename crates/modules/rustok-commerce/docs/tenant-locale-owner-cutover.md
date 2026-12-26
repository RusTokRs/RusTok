# Commerce tenant-locale owner cutover

Status: `source_only` (host language adapter, 2026-12-26)

## Finding

`StoreContextService` previously queried `tenants.default_locale` and
`tenant_locales` directly and normalized locale tags with a package-local
lowercasing rule. That made commerce a second authority for tenant locale
policy, bypassed the tenant owner's revisioned policy projection, and diverged
from canonical locale semantics such as `pt_br -> pt-BR`.

Severity: `P1` cross-module ownership and multilingual consistency defect.

## Source correction

- The host gives Commerce `StorefrontLanguages`, a distinct `LocalePolicyPort`
  for admitted storefronts. Commerce declares no Tenant package or lifecycle
  dependency. Both general language settings and storefront reads can be
  selected independently. Missing storefront admission fails closed.
- The platform verifies the exact active project and the identity of the
  subsequent policy response. Each read has a three-second deadline. The
  policy supplies the current default even if it changed after admission.
- Commerce validates the snapshot using `LocalePolicy::validate`. Only an
  empty policy with revision zero retains default-only behavior. Region
  receives the admitted language. Canonical tags use the shared parser.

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
- The shared Commerce fixture uses the test host's owner schema and language
  helpers. Changes to module enablement target one project and module.
  Commerce and Pricing admin packages include shared fixtures and declare
  the host as a development dependency.
- Focused verification uses formatting, the source guard,
  `cargo check -p rustok-commerce --test context_service_test`,
  `cargo test -p rustok-commerce --test context_service_test`, and
  `cargo xtask module validate commerce` on one SHA.

## Historical verification before the host language adapter

The scoped context suite passed 11/11 on the selected Tenant binding.
The tests verify explicit owner withdrawal over a valid local tenant, the
current owner locale policy, foreign/inactive tenant refusal, malformed and
duplicate locale policy refusal, and caller-side deadlines for both reads.
The native delivery and fresh-payment cases also refuse withdrawal while
historical payment reuse still succeeds. Strict Tenant ports layout and the
locked table/architecture guards passed; this does not promote Commerce FBA/FFA status. Broader deployment and remote-profile gates remain governed by
`crates/modules/rustok-commerce/docs/implementation-plan.md`.
