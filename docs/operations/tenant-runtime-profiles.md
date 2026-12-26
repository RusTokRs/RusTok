# Tenant runtime profiles

## Purpose

`settings.rustok.tenant.profile` is the source of truth for tenant selection behavior. It prevents production behavior from being inferred from a boolean flag or an invalid string mode.

## Profiles

[Tenant remains a required core module](../../DECISIONS/2026-12-26-core-tenant-isolation.md)
in every profile. The legacy value `tenant.enabled = false` asserts fixed
routing and leaves the module registered.

| Profile | Tenant source | `tenant.enabled` if supplied | Production |
| --- | --- | --- | --- |
| `multi_tenant` | Request-derived through the configured resolution mode | `true` | Allowed |
| `single_tenant` | Explicit `tenant.default_id` or the completed installation | `false` | Allowed |
| `development` | Request-derived; optional default-tenant fallback | `true` | Forbidden |

Omit `tenant.enabled` in new configurations. Older configurations may supply it as an assertion: startup rejects any disagreement with `tenant.profile`. The profile alone selects runtime behavior.

## Resolution modes

Request-derived profiles use the typed `tenant.resolution` value:

- `header`: resolve from `tenant.header_name`, with the compatibility `X-Tenant-Slug` assertion supported. If configured as the primary header, `X-Tenant-Slug` remains a slug selector even when its value resembles a UUID. A nil UUID in a primary UUID/slug header is invalid; default tenant selection and development fallback also require a non-nil `default_id`.
- `host`: resolve from the validated effective host. Existing `domain` configuration is accepted as an alias and normalizes to `host` (including its metric label).
- `subdomain`: select the most specific (longest matching) explicitly configured `tenant.base_domains` entry, independent of list order, then extract exactly one tenant label. An exact configured base is never a tenant, even when nested under another configured base. Reject nested labels without falling back to a less-specific base.

Host routing and configured base domains use lowercase ASCII names and
accept one final DNS root dot. Configured entries must be hostnames, not
URLs or host:port authorities; blank and malformed entries are rejected.
The trusted HTTP authority may include a port, which is separated before
hostname validation.

Unknown modes fail configuration deserialization. There is no catch-all runtime fallback.

## Fallback policy

`tenant.fallback_mode: default_tenant` is valid only when all of the following are true:

1. `tenant.profile` is `development`.
2. `tenant.resolution` is `header`.
3. The process is not running with the production deployment profile.

Production rejects the entire `development` profile, even when fallback is disabled.

## Examples

### Production multi-tenant

Use one stable workspace subdomain per tenant as the baseline for a shared
installation. The hostname selects a tenant, not a user or a role. Auth/RBAC
and each data owner still enforce tenant access. Channel selects a delivery
surface only after Tenant selection; creating a Channel web target does not
register an additional Tenant hostname.

```yaml
settings:
  rustok:
    tenant:
      profile: multi_tenant
      resolution: subdomain
      base_domains: [workspaces.example.com]
```

For API deployments selecting the tenant explicitly, use the header mode:

```yaml
settings:
  rustok:
    tenant:
      profile: multi_tenant
      resolution: header
      header_name: X-Tenant-ID
      fallback_mode: disabled
```

### Production single-tenant

```yaml
settings:
  rustok:
    tenant:
      profile: single_tenant
```

The production example uses this profile. A host without a profile still
requires request-based selection to preserve existing shared deployments.
When switching, remove any conflicting `tenant.enabled`, development
fallback and placeholder UUID. The old `features.multi_tenant` field had
no routing effect and can be removed.

The host uses the permanent Root Tenant binding. Installer can reconcile it
from one distinct, non-nil tenant UUID across completed sessions. Without
a binding or an explicit default, the host retries after setup completes.
An externally provisioned database can set `tenant.default_id` to its
actual UUID. Restart the host to apply configuration changes. A request
header or hostname cannot override the fixed identity.

The identity stays fixed. The active Tenant record can change. All profiles
use the [same CacheService](../../apps/server/docs/CACHE_STAMPEDE_PROTECTION.md).
Warm requests reuse a decoded record for at most five minutes, bounded by
its original expiration. On a miss the service checks the configured backend
before the host reads the owner. Concurrent requests for the same key share
that work. Loss of invalidation readiness requires a direct owner read until
recovery. The login form and WebSocket handshake use the same record.
Authentication, permissions and request language remain request-specific.

Both admin sign-in forms use `GET /api/auth/login-options` or its embedded
equivalent. The host returns `{"mode":"fixed","slug":"my-site"}` for an
active single site and `{"mode":"select"}` for request-based profiles.
Only selection renders a tenant input. A discovery error blocks submission
and offers a reload. A sign-in still requires valid credentials for the
admitted tenant.

### Local development fallback

```yaml
settings:
  rustok:
    tenant:
      profile: development
      resolution: header
      header_name: X-Tenant-ID
      default_id: 00000000-0000-0000-0000-000000000001
      fallback_mode: default_tenant
```

## Root Tenant administration

Installer commits the Root Tenant binding with the verified installation.
The UUID survives both runtime profiles. An installation without verified
identity has no Root administration authority. A Root Tenant remains
active and cannot be deleted or reassigned.

To transition a fixed installation, configure request-derived routing for
the existing Root Tenant, then roll out `multi_tenant` to every tenant-aware
replica. Verify that login discovery returns `select` and that the Root
workspace resolves through the new selector before provisioning a customer.
A bound installation rejects `single_tenant` at startup if another tenant
exists, including an inactive one, or if the configured default differs
from the Root UUID.

The tenant-scoped API accepts a current direct session with built-in
SuperAdmin membership in the routed Root Tenant. The write transaction
revalidates the active tenant, actor, session and membership before changing
state or returning a grant receipt.

| Request | Effect |
| --- | --- |
| `GET /api/root/tenants/access` | Confirm current Root workspace admission. Authorized responses return HTTP 204. |
| `GET /api/root/tenants` | Read the active profile, Root UUID and tenant identity and activity with the same pagination as the host operator list. |
| `POST /api/root/tenants` | In multi-tenant mode, provision a tenant with an initial Admin who verifies their own email. Host routing requires a valid domain. Subdomain routing requires a slug that yields a valid hostname under a configured base. |
| `GET /api/root/tenants/{id}` | Inspect the identity and activity of one explicit tenant. |
| `PUT /api/root/tenants/{id}/active` | Pause or resume an explicit tenant. Root must stay active. |
| `GET /api/root/tenants/{id}/modules` | List registered optional native modules with grant, tenant intent, default intent, effective policy reasons and lifecycle CAS revision. |
| `GET /api/root/tenants/{id}/modules/{slug}` | Read assignment and current lifecycle revision for an optional native module. |
| `PUT /api/root/tenants/{id}/modules/{slug}` | Set `allowed` using `expected_revision` and a UUID `idempotency_key`. |

Allowance defaults to true. Denial takes effect in authoritative module
admission and preserves enablement intent and settings. A command changes
the target tenant's lifecycle revision and emits the scoped Modules
policy transition. A replay with the same actor and request returns the
original receipt after current authorization. Core modules and artifact
installation grants follow their respective owner contracts.

Both Admin workspaces show the deployment profile. While it is fixed, they
display the deployment requirement and withhold customer provisioning and
grant controls. In multi-tenant mode, they use the Root API for lifecycle
and grant operations. The Next gateway binds requests to the authenticated
document session and forwards only the supported Root Tenant operations.

## Company lifecycle

The host operator API is available in the `multi_tenant` profile. Initial administrator provisioning uses the Auth owner on PostgreSQL and SQLite. Use the
existing host authority credential on a trusted operator connection; a
company admin session or tenant role does not authorize this API. Do not put
host credentials or initial passwords in browser bundles, URLs or logs.

| Request | Host authority | Effect |
| --- | --- | --- |
| `GET /api/operator/tenants` | Read | List companies, including inactive ones; `page` and `per_page` are optional. |
| `GET /api/operator/tenants/{id}` | Read | Inspect one company by UUID, whether active or inactive. |
| `POST /api/operator/tenants` | Manage | Create a company with an initial tenant `Admin`. |
| `PUT /api/operator/tenants/{id}/active` | Manage | Set `is_active` to pause or resume routing to an existing company. |

Creation takes `name`, `slug`, optional `domain` (tenant routing only), and
`admin` with `email`, `name`, and `password`. Set
`admin.email_verified` only if the operator has verified the address
independently. The tenant, initial languages, initial administrator, role and
tenant creation event commit together. Creation is strict: a repeated slug or
domain returns a conflict rather than replacing the account or resetting its
password. If a result is lost, reconcile through the operator list before
retrying. The API does not delete company data or manage Channel targets.
Routing caches still follow the host's documented generation/invalidation
contract across replicas.

The host-wide `rustok.cache.mode` selects the cache backend; Tenant has no
separate cache setting. Memory-mode invalidation is process-local. When using
shared invalidation, a reconnected subscriber does not make the routing cache
eligible until it has reconciled the durable generation. If reconciliation
fails, Tenant routing keeps reading from the owner rather than trusting old
positive or negative cache entries.

### Two-company runtime smoke

The [Tenant Isolation Smoke workflow](../../.github/workflows/tenant-isolation-smoke.yml)
runs this scenario on two loopback Rust processes with shared disposable
PostgreSQL and Redis, and a generated per-run operator credential. To run it manually, use a
**disposable** loopback host with `profile: multi_tenant` and
`resolution: header` using `X-Tenant-ID` or `X-Tenant-Slug`.
Configure a dedicated, test-only host Manage
credential through `RUSTOK_HOST_AUTHORITY_CREDENTIALS`. Supply the matching
temporary token to Playwright as `RUSTOK_BROWSER_HOST_OPERATOR_TOKEN` through
your test environment, not in the command or in version control.

From `apps/next-admin`:

```bash
RUSTOK_BROWSER_MUTATIONS=1 RUSTOK_BROWSER_MULTI_TENANT=1 \
  npx --no-install playwright test --config playwright.rust-hosts.config.ts \
  tests/rust-hosts/tenant-company-isolation.spec.ts
```

Use `RUSTOK_BROWSER_BASE_URL` if the test host is not on the default loopback
port. Set `RUSTOK_BROWSER_REPLICA_URL` to a different loopback port to enable
the replica checks. The second process must share PostgreSQL, Redis, the JWT
keyring and operator policy with the first process, and have a distinct
artifact node ID. Without this variable the fixture checks only one process.

The scenario creates two companies with the same admin email and
independent credentials. It checks each authenticated directory, host authority
separation, session revocation, and company suspension/resumption while the
other company stays usable. In replica mode it requires healthy Redis and
invalidation listeners, warms the active and disabled cache entries through
the second process, and checks that lifecycle changes sent to the first
process reach both. In GitHub Actions it also disconnects only the second
process from the disposable Redis instance. The second process must reject a
newly suspended company with its listener offline, recover the missed
invalidation after reconnecting, and observe reactivation. An unrelated
company remains routable during the disconnect. The fixture allows time for
asynchronous delivery; it does not model a total Redis outage or check work
admitted before suspension. Discard the fixture database and credentials afterward.

### Background service authority

The [Tenant Background and Persistence Evidence workflow](../../.github/workflows/tenant-background-evidence.yml)
runs the Tenant owner tests, the worker OAuth admission regression, and the
two-company Pricing queue regression independently. It uses a disposable
PostgreSQL service on the runner and does not replace the HTTP smoke above.


The server also has a separate regression for the worker Auth adapter. It binds
two registered OAuth service credentials through tenant-specific mounted secret
references and checks that pausing one company denies its next worker admission
without changing the other company's service actor or effective grants. This
covers credential admission against a disposable SQLite database, not queue
execution, external delivery or multi-replica cache convergence.

```bash
cargo test -p rustok-server --lib worker_service_context_isolated_across_two_companies
```

## Observability

Tenant resolution records the dedicated metric:

```text
rustok_tenant_resolutions_total{transport,source,outcome}
```

The bounded labels identify the transport (`http` or `graphql_ws`), the typed resolution source, and the final success or failure class. Tenant resolution is not reported as a cache operation.

## Verification

```bash
cargo test -p rustok-server tenant_policy_
cargo test -p rustok-server middleware::tenant_resolution::tests
cargo test -p rustok-server graphql_ws_tenant_handshake_fails_closed
cargo test -p rustok-server --test tenant_resolver_invariants_test
cargo test -p rustok-telemetry --test metrics_test
node scripts/verify/verify-tenant-resolution-architecture.mjs
```

The negative integration coverage includes REST-style middleware paths, GraphQL HTTP, GraphQL WebSocket handshake resolution, and storefront paths. Missing, malformed, unknown, conflicting, and disabled tenant assertions must fail closed.
