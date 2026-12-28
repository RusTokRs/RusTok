# Commerce admin order-change native diagnostic safety

## Current selected public contract (2026-12-27)

The native Leptos endpoints `commerce/admin/order-changes`,
`commerce/admin/apply-order-change` and
`commerce/admin/cancel-order-change` preserve their mounted routes. The
non-SSR file contains client declarations only for these operations.
The SSR transport selects the authoritative optional Order read and
post-order command ports from the serving host. No direct OrderService,
native OrderError, request-local event-bus prerequisite, or stale bare
provider fallback remains.

Request admission requires the trusted tenant/auth/request context,
effective Commerce module policy and appropriate Order permission.
The port context carries actual actor, claims, channel, locale, trace
and deadline. The shared portable response proof validates exact tenant,
resource/filter scope, known lifecycle and bounded unique page identity.
Apply uses the same Commerce-owned orchestration as GraphQL/REST,
including exchange Payment refund permission, exact effect fingerprint
and receipt replay. Stable input-derived apply/cancel keys are shared
by the native and GraphQL transports; a UI-only random key that neither
transport honored is removed. Native Order is a dev fixture dependency.

### Public envelopes

| Typed PortError kind | Static public message | Severity |
| --- | --- | --- |
| Validation | Order change request is invalid | warning |
| NotFound | Order resource was not found | warning |
| Conflict | Order change conflicts with the current order state | warning |
| Forbidden | Order change permission is required | warning |
| Unavailable / Timeout | Order change is temporarily unavailable | error |
| InvariantViolation | Order change could not be completed safely | error |

The complete framework extraction errors are not logged; the context
helpers no longer require a `Debug` bound. Missing request context is
no longer diagnostic-only: it refuses before an owner operation.
The complete `PortError` and identity values are not logged. The event
contains only stable owner/consumer/operation and correlation reference,
identity-presence/non-nil facts, channel/locale lengths, typed error kind,
code length, retryability and a static public disposition. Payment
orchestration errors use the same bounded envelope; no raw owner
message or technical cause is returned. The cart-promotion transport
in the same file is not changed by this cut.

Focused guard:
`scripts/verify/verify-commerce-admin-order-change-native-error-safety.mjs`.
The new selected-contract continuation passed 594 scoped Rust cases
(including 42 Leptos SSR/contract), two ignored, 106 source mutation
regressions, hydrate WASM and production marketplace-financial server
library compilation. Scoped test and build results are tracked in the
[Commerce implementation plan](implementation-plan.md#leptos-order-change-selected-contract-and-executor-parity).

## Historical diagnostic-only source slice (2026-08-03)

Status: `source-complete / unvalidated` (historical source evidence, not
the current implementation or verification status).

The retained [source evidence](../contracts/evidence/admin-order-change-native-error-safety-source.json)
and [source review](../contracts/evidence/admin-order-change-native-error-safety-source-review.json)
describe the earlier native error-shape hardening before the public-port
cut. Their original unvalidated claims remain historical; the direct
OrderService/event-bus composition and raw OrderError mapping they
describe have been superseded by the current selected contract.
