# Typed tenant resolution boundary

- Status: Accepted
- Date: 2026-07-17

## Decision

Tenant resolution is a typed domain boundary, not a string switch in HTTP middleware.

`TenantSettings.resolution` uses `TenantResolutionMode`. Unknown configuration values fail during deserialization. Structural combinations are validated by `TenantSettings`, including subdomain base domains and development-only fallback policy. The older `domain` spelling deserializes as `host`; both previously ran the same lookup and no distinct runtime strategy is needed.

`middleware/tenant_resolution.rs` is the single owner of tenant identifier extraction, validation, source classification and typed resolution failures. `middleware/tenant_route_policy.rs` separately owns route-scope classification so transport exposure cannot become resolver logic.

Every tenant-bound transport consumes a `TenantResolution` and records telemetry from its typed source. HTTP derives the resolution from the request; self-resolving handshakes create an explicit typed slug resolution before using the same cache-aware context loader. No transport invents source labels or predicts fallback behavior. When both the configured tenant header and `X-Tenant-Slug` are supplied, the slug is treated as a correlated assertion and must match the tenant loaded by the primary identifier.

## Route scopes

- `TenantBound`: normal HTTP requests resolved by tenant middleware.
- `GlobalOperator`: health, metrics, schema, installer and read-only platform registry surfaces.
- `SelfResolvingHandshake`: GraphQL WebSocket, which requires `connection_init.tenantSlug`, resolves an active tenant and binds authentication to that tenant before executing operations.

Adding a route to either non-tenant scope requires changing the canonical route policy and its tests. Prefix matching is segment-aware, so a route such as `/healthcare` is tenant-bound and cannot inherit `/health` privileges.

## Tenant and delivery Channel separation

Tenant identity defines the isolated workspace. Delivery Channel resolution is
downstream of tenant admission and tenant-bound authentication. A Channel
target domain is not an alias for a Tenant routing domain. Header routing
reserves `X-Channel-ID` and `X-Channel-Slug` for Channel selection and rejects
either as the configured tenant header (case-insensitively). An unresolved
Channel does not remove the admitted tenant. The Channel middleware discards
pre-existing Channel context before applying its own scoped result or bypass.
Mounted source regressions cover missing tenant selectors, foreign Channel
IDs and host targets, shared channel slugs, and tenants without channels;
execution remains pending.

## Consequences

- Unsupported modes cannot silently select the default tenant.
- Slug and host identifiers no longer carry fabricated UUID values.
- Development fallback is observable only when it actually occurs.
- Clock failures propagate from cache timestamp creation instead of becoming epoch zero.
- Startup validation remains defense in depth but delegates to the same typed settings policy.

## Durable namespace continuity (2026-11-27)

Tenant UUID identifies the namespace, not a reusable routing label. Owner
migration 000015 records a permanent UUID birth witness that survives parent
deletion and cascades; ordinary DML cannot reuse it or mutate the UUID.
Slug/domain remain routing identifiers and can be reused with a new UUID.
Previously deleted IDs cannot be recovered during backfill; database restore
and privileged DDL remain separate trust boundaries. Source tests unrun.

## Overlapping subdomain bases (2026-12-01)

The canonical resolver selects the longest case-insensitive, label-delimited
matching base before interpreting the tenant label. Configuration order and
prior deserializer sorting are not routing authority. An exact configured
base is reserved even if it is also a single label beneath a broader base;
reject it without selecting a tenant. Reject multiple tenant labels beneath
the selected base without retrying a broader match. No persistence or
handshake contract changes. Unit and mounted middleware sources are unrun.

## Positive cache payload admission (2026-12-01)

The shared typed tenant loader checks returned UUID, slug or host against
its resolved selector and rejects nil UUIDs and inactive contexts. Apply
before writing an owner-loaded positive envelope and again before returning
any decoded, filled or coalesced payload. Mismatches fail with the existing
cache-unavailable response; matching inactive payloads are forbidden. This
does not authenticate cache contents or establish durable freshness of a
matching active snapshot. Retain the generation stability fence, key layout,
schema and TTL. Regression source is unrun.

## Fixed installations and login discovery (2026-12-25)

Use the explicit `single_tenant` profile in the production installation
example. Keep the strict request-derived default for unspecified deployments.
With an explicit non-nil UUID only that identity is eligible. When the single
profile omits the UUID, Installer must attest one distinct valid tenant ID
across completed sessions. Pin that installation identity for the lifetime
of the host. An incomplete installation can be retried. Missing, ambiguous
or corrupt evidence cannot select an arbitrary workspace. Changing the
installation requires restarting the host. Development fallback stays separate.

HTTP and WebSocket use one CacheService resolution path for every profile.
The profile determines only the selector. An installation identity resolves
to the same UUID key as a request for that UUID. One bounded typed snapshot
per selector and generation avoids shared backend reads on warm requests.
CacheService owns admission, expiry and coalescing. On a miss the configured
backends retain the existing typed envelopes and negative policy. A snapshot
cannot outlive the envelope or five minutes. The host checks the trusted
generation before and after a hit or fill and reads the owner directly during
listener degradation. No new generation, configuration or worker.
Only the identity is fixed. Permissions, authentication and write fences
remain live. WebSocket slug assertions must still agree.

The exact public GET `/api/auth/login-options` uses global route scope.
It returns only the fixed active slug or a manual selection instruction.
This presentation hint cannot authorize an operation or select a different
tenant. Embedded rendering uses the same decision from the admitted request.
The two admin login forms must not solicit a fixed slug or substitute demo
credentials when discovery fails. Verify cold and warm reads, withdrawal,
listener failure, exact route boundaries and the two login states.
