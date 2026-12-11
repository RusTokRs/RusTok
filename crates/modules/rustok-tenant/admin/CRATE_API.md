# rustok-tenant-admin / CRATE_API

## Platform Capability Bindings
- Implements Leptos FFA UI components for tenant management and module enablement inspection.
- Integrates with `rustok-ui-core`, `rustok-ui-i18n`, and `rustok-auth-ui`.

## Domain Collaborations
- Collaborates with `rustok-tenant` and `rustok-modules` for tenancy lifecycle, configurations, and active module states.
- Collaborates with `apps/admin` as a registered admin module package.

## Public surface
- `pub use ui::leptos::TenantAdmin`: Root admin view component for tenancy operations.

## Minimum Contract Set

### Input DTOs/Commands
- Tenant configuration view models, active module summaries, and tenant status indicators.
- Native language policy commands bind the tenant, actor and session returned
  with the policy to the expected revision, idempotency key and exact language
  changes; the server checks the binding after authentication.

### Domain Invariants
- FFA boundary separation: `core/` contains no UI framework types.
- Tenant context is authoritative from host runtime; package does not invent tenant credentials.
- Availability and the source badge come from the same Modules owner decision.

### Events / Outbox Side Effects
- UI adapter package; tenant mutations delegate events to `rustok-tenant`.

### Errors / Failure Codes
- Settled language saves and definitive policy rejections use a typed outcome.
  Request errors with no confirmed outcome retain the original command for
  explicit retry instead of being interpreted as a rollback.
