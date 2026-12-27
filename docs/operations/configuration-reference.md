# RusToK Platform Configuration & Environment Reference

This document is the canonical reference for runtime configuration, environment variables, and deployment profiles in RusToK.

---

## 1. Configuration Hierarchy and Precedence

Host configuration values are resolved in this order (highest to lowest):

1. **Environment variables** override the corresponding supported YAML fields.
2. **Deployment YAML** from `{RUSTOK_CONFIG_DIR}/{environment}.yaml`.
3. **Compiled defaults** for fields explicitly declared with defaults.

The `rustok-server` executable does not accept generic `--config` or `--port`
flags. It starts the host with no arguments or runs the database-free
`validate-jwt-keyring` command. Use `RUSTOK_CONFIG_DIR`, `RUSTOK_PORT`,
`RUSTOK_BINDING`, and the documented environment overrides instead.

Host-owned YAML sections are strict: unknown top-level, `server`, `database`,
and `auth.jwt` fields fail startup instead of being silently ignored. The old
YAML `logger` block and `server.host` field are not supported. Configure
logging with the environment variables in section 10.

### Release security posture

Every non-debug `apps/server` binary enforces production-grade host security gates even when `RUSTOK_ENV` explicitly names `staging` or `development`. An environment label cannot relax database, HTTPS/HSTS, JWT, tenant-isolation, session-cookie, CORS, WebSocket, observability, or installer-authentication checks. Debug builds may use non-production profiles; environment-label-specific feature behavior remains distinct from these security gates.

---

## 2. Server & Network Configuration

| Key | Environment Variable | Default (Dev) | Description |
| :--- | :--- | :--- | :--- |
| `server.binding` | `RUSTOK_BINDING`, `HOST` | `127.0.0.1` | Network interface address to bind (`0.0.0.0` in Docker/production). |
| `server.port` | `PORT`, `RUSTOK_PORT` | `5150` | TCP port for HTTP and GraphQL API listener. |
| — | `RUSTOK_HTTP_MAX_CONNECTIONS` | `1024` | Per-host accepted TCP sockets, including upgraded HTTP/1 sockets; range 1–16384. Saturation leaves connections in the OS listen backlog. |
| — | `RUSTOK_HTTP_HEADER_TIMEOUT_SECONDS` | `15` | First complete request deadline (including protocol detection) and HTTP/1 header timeout; range 1–120 seconds. |
| — | `RUSTOK_HTTP_SHUTDOWN_GRACE_SECONDS` | `30` | Shared HTTP connection and Hyper executor graceful drain budget; range 1–3600 seconds, followed on expiry by a two-second abort-join grace. Separate from worker and WebSocket drains. Set appropriately for long accepted uploads. |
| — | `RUSTOK_CONFIG_DIR` | adjacent `config/` or compiled `apps/server/config/` | Directory containing `{RUSTOK_ENV}.yaml`; the path is read as an OS path, not restricted to UTF-8. |
| — | `RUSTOK_ENV`, `RUST_ENV`, `APP_ENV` | `development` in debug builds; `production` in release builds | Selects the configuration filename. If multiple aliases are set, their normalized values must agree. |
| — | `RUSTOK_HOST`, `APP_HOST` | unset | Development-only CORS bind-host hints; never browser-origin grants in production. Listener binding uses `RUSTOK_BINDING` or `HOST`. |
| Host authority credentials (host-only) | `RUSTOK_HOST_AUTHORITY_CREDENTIALS` | unset | JSON array of host operator credentials (`actor_id`, `authority` set to `read` or `manage`, and a SHA-256 `token_sha256`); present the raw credential in `X-RusTok-Host-Token`. `manage` is required for process-wide MCP scaffold filesystem writes. |
| `RUSTOK_HTTPS` | `RUSTOK_HTTPS` | `false` | When `true`, enables HSTS and marks session cookies as `Secure`. Mandatory in production. |


The three transport limit overrides above are validated before startup side effects;
explicit malformed, non-Unicode, zero or out-of-range values fail startup.

The executable has no separate `server.host` or `RUSTOK_BASE_URL` setting. The public JWT/OAuth issuer is configured by `settings.auth.issuer`; TLS termination and public routing belong to the reverse proxy.

---

## 3. Database & Connection Pooling

| Key | Environment Variable | Default (Dev) | Description |
| :--- | :--- | :--- | :--- |
| `database.uri` | `DATABASE_URL` | `postgres://rustok:rustok@localhost:5432/rustok_dev` | Connection string for PostgreSQL or SQLite (`sqlite://rustok.db?mode=rwc`). Production rejects placeholder credentials, reserved example domains, local/unspecified hosts, and SQLite. |
| `database.min_connections` | `DATABASE_MIN_CONNECTIONS` | `5` | Minimum idle connections retained in the pool. |
| `database.max_connections` | `DATABASE_MAX_CONNECTIONS` | `30` | Maximum concurrent pooled connections. Omitted or zero uses 10 for PostgreSQL and 1 for SQLite; explicit values are capped at 1024. |
| `database.connect_timeout` | `DATABASE_CONNECT_TIMEOUT` | `10000` | Connection/acquisition timeout in milliseconds; positive values are honored up to 300000 ms, while zero selects the 10-second default. |
| `database.idle_timeout` | `DATABASE_IDLE_TIMEOUT` | `300000` | Connection idle timeout in milliseconds; zero disables the idle timeout and positive values are honored up to 86400000 ms. |
| `database.enable_logging` | `DATABASE_ENABLE_LOGGING` | `true` | When `true`, logs SQL queries at DEBUG/TRACE level. Accepts `true/false`, `1/0`, `yes/no`, or `on/off`; production startup rejects `true`. |
| `database.auto_migrate` | `DATABASE_AUTO_MIGRATE` | `true` | Automatically run migrations on server startup. Accepts `true/false`, `1/0`, `yes/no`, or `on/off`; production startup rejects `true` and requires a controlled migration step. |

---

## 4. Authentication, JWT & Security

| Key | Environment Variable | Default (Dev) | Description |
| :--- | :--- | :--- | :--- |
| `auth.jwt.secret` | `RUSTOK_JWT_SECRET`, `JWT_SECRET` | *dev placeholder* | Independent host MAC root for MAC proofs, OAuth CSRF, credential binding and durable authority/witness authentication. Never JWT signing material. Requires at least 32 non-whitespace bytes; production requires >= 64 bytes and rejects placeholder-like values. `RUSTOK_JWT_SECRET` takes precedence over the compatibility alias `JWT_SECRET`. |
| `auth.jwt.expiration` | `JWT_EXPIRATION` | `604800` (7 days) | Access token lifetime in seconds. Recommended `3600` (1 hour) in production. |
| `settings.auth.refresh_expiration` | `REFRESH_TOKEN_EXPIRATION` | `1209600` (14 days) | Refresh token lifetime in seconds before re-authentication is required. |
| `settings.auth.issuer` | `JWT_ISSUER` | `rustok` | Claim issuer (`iss`). Must match deployment API URL in production. |
| `settings.auth.audience` | `JWT_AUDIENCE` | `rustok-admin` | Intended token audience (`aud`). |

---

## 5. Multi-Tenancy & Runtime Profiles

RusToK enforces tenant isolation at runtime through explicit profiles defined in [tenant-runtime-profiles.md](./tenant-runtime-profiles.md):

| Key | Environment Variable | Supported Values | Description |
| :--- | :--- | :--- | :--- |
| `settings.rustok.tenant.profile` | — | `multi_tenant`, `single_tenant`, `development` | The production example uses `single_tenant`. Omission retains `multi_tenant`. Only non-production hosts can use `development`. |
| `settings.rustok.tenant.enabled` | — | Omitted, `true`, `false` | Optional legacy assertion; if set it must agree with the profile. |
| `settings.rustok.tenant.resolution` | — | `header`, `host`, `subdomain` (`domain` is a legacy alias for `host`) | How the request tenant is extracted from incoming HTTP requests. |
| `settings.rustok.tenant.header_name` | — | `X-Tenant-ID` | HTTP header name used when resolution mode is `header`. |
| `settings.rustok.tenant.default_id` | — | Optional non-nil UUID | Pins the workspace for [single-site routing](tenant-runtime-profiles.md#production-single-tenant). Omission uses completed Installer evidence in this profile and the seed UUID for explicit development fallback. |
| `settings.rustok.tenant.base_domains` | — | `[]` | Allowed root domains when extracting tenants via `subdomain`. |

### 5.1 FBA provider selectors

These existing selectors are parsed from environment during server bootstrap, separately
from the tenant-profile settings above. Both default to `embedded`. They select bounded
capabilities, not complete module placement.

| Selector | Required remote configuration | Scope |
|---|---|---|
| `RUSTOK_PRODUCT_CATALOG_PROVIDER=grpc` | `RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT` and `RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN` | Catalog projections and SKU identity reads. ProductVariant Index replay also uses this connection and requires `RUSTOK_PRODUCT_VARIANT_REPLAY_GRPC_BEARER_TOKEN` on both processes. Product commands have a separate selector. |
| `RUSTOK_PROFILE_MEDIA_PROVIDER=grpc` | `RUSTOK_PROFILE_MEDIA_GRPC_ENDPOINT`; optional `RUSTOK_PROFILE_MEDIA_PUBLIC_ORIGIN` | Profiles public-image descriptors only; HTTP bytes and other Media operations retain their owner path. |

Both connection configurations support their documented TLS-domain, bounded connect-timeout
and explicit insecure-loopback options. Remote-only variables are rejected in embedded
mode, including builds without the optional transport. Explicit remote Product
selection requires `mod-product` and Product in the validated module registry.
Media public-image remote selection requires `media-grpc` or `mod-profiles` and
Media in the registry; Profiles need not be selected for this Media capability.
Unsupported or unselected deployments fail before connecting; invalid remote
configuration or connection aborts startup. There is no silent local
failover. The narrow Media selector does not configure provider authentication or client
certificates; these remain deployment gates.

Use the [Product connection contract](../../crates/modules/rustok-product/ports/README.md),
[Product provider host](../../crates/modules/rustok-product/README.md#standalone-catalog-profile)
and [Media connection contract](../../crates/modules/rustok-media/ports/README.md)
for exact options and limits. There is no current whole-module `RUSTOK_MEDIA_PROVIDER`
selector. See [FBA scope](../backend/module-backend-architecture.md#fba-contracts).

**Channel stock Index projection (opt-in).** With native Inventory selected
on PostgreSQL, `RUSTOK_CHANNEL_STOCK_INDEX_SCOPES_JSON` enables the existing
Inventory Events consumer to refresh explicitly configured stock scopes:

```json
[
  {
    "tenant_id": "11111111-1111-1111-1111-111111111111",
    "index_storage_id": "22222222-2222-2222-2222-222222222222",
    "channels": [{"id": "33333333-3333-3333-3333-333333333333", "slug": "retail"}]
  }
]
```

Use the same allowlist on hosts that can handle these events. IDs must be
non-nil; at most 256 tenants and 16 distinct Channel IDs/slugs per tenant
are accepted, in at most 64 KiB. Unset or `[]` leaves the projection off
on builds with Inventory; invalid configuration fails composition.
The Index UUID must match the provisioned local Index identity, not a tenant
or Channel UUID. Omitting a channel's optional `backfill_id` leaves initial
fill off. A non-nil UUID enrolls that exact channel for background fill on
worker-enabled roles, once its native Inventory baseline is active and
its current `inventory-stock-primary` service authority is available.
Keep the ID across restarts; use a new ID for an intentional rescan,
for example after re-enabling a Channel. This does not switch storefront reads.
See the
[Inventory bridge](../../crates/modules/rustok-distribution/docs/inventory-index.md)
for initial fill and replay requirements.


---

### 5.2 Initial artifact admission

Optional scoped artifact admission uses a deployment-owned policy,
not operator-supplied network addresses or grants. The application host
validates and caches this configuration before mounting the application
router; changes require a process restart on all replicas. Unset configuration
disables new admission; explicitly malformed configuration or missing
durable storage with admission enabled fails application router bootstrap.
Authorized exact committed receipt recovery remains available on a running
host with admission disabled.

| Environment variable | Purpose |
| :--- | :--- |
| `RUSTOK_MODULE_INITIAL_ADMISSION_VERIFICATION_ENDPOINT` | Explicit HTTPS gRPC worker endpoint; absence disables new admissions. |
| `RUSTOK_MODULE_INITIAL_ADMISSION_VERIFICATION_CLIENT_CERT_PEM` | Client certificate file path. |
| `RUSTOK_MODULE_INITIAL_ADMISSION_VERIFICATION_CLIENT_KEY_PEM` | Client private key file path. |
| `RUSTOK_MODULE_INITIAL_ADMISSION_VERIFICATION_SERVER_CA_PEM` | Trusted verifier CA file path. |
| `RUSTOK_MODULE_INITIAL_ADMISSION_VERIFICATION_SERVER_DOMAIN` | Expected verifier TLS server identity. |
| `RUSTOK_MODULE_INITIAL_ADMISSION_POLICY_JSON` | Bounded strict JSON: trust/capability revisions, approved registry IDs/hosts and exact tenant or explicitly platform-scoped release policies. |
| `RUSTOK_MODULE_INITIAL_ADMISSION_REGISTRY_ENDPOINT` | HTTPS gRPC endpoint of the isolated pull-only worker; required exactly when at least one registry uses private access. |
| `RUSTOK_MODULE_INITIAL_ADMISSION_REGISTRY_CLIENT_CERT_PEM` | Pull worker client certificate file (its exact leaf fingerprint is independently allowed by that worker). |
| `RUSTOK_MODULE_INITIAL_ADMISSION_REGISTRY_CLIENT_KEY_PEM` | Pull worker client private key file path. |
| `RUSTOK_MODULE_INITIAL_ADMISSION_REGISTRY_SERVER_CA_PEM` | Trusted pull worker CA file path. |
| `RUSTOK_MODULE_INITIAL_ADMISSION_REGISTRY_SERVER_DOMAIN` | Expected pull worker TLS server identity. |

The policy shape is:

```json
{
  "trust_policy_revision": 1,
  "capability_policy_revision": 1,
  "registries": [{"registry_id": "official", "host": "<deployed-registry-host>", "access": "private"}],
  "releases": [{
    "tenant_id": "<tenant-uuid>",
    "slug": "<published-module-slug>",
    "version": "1.0.0",
    "manifest_digest": "<canonical-sha256-digest>",
    "payload_digest": "<canonical-sha256-digest>",
    "capability_grant_revision": 1,
    "allow_platform_fallback": false,
    "grants": [],
    "limits": {
      "wall_clock_ms": 100,
      "instruction_budget": 50000,
      "max_memory_bytes": 67108864,
      "max_output_bytes": 1048576,
      "max_concurrency": 1
    }
  }]
}
```

Replace placeholders with the exact owner-published identities. Registry
`access` is either `anonymous` (also the default for existing public registry
configuration) or `private`. A host cannot be configured with conflicting
access modes through different logical registry IDs. Private access requires
the complete separate pull-worker endpoint and mTLS configuration at bootstrap.
There is no anonymous retry or broker credential in the application process.
The pull worker validates the same exact registry/repository and authenticated
deployment peer against its own mounted allowlist before calling a pinned
read-only credential helper. See the
[isolated pull worker configuration](../../crates/workers/rustok-registry-validation-worker/README.md#isolated-initial-admission-pull-worker).
The independent trust verifier still requires its own approved read-only
registry access for signature and attestation evidence; the pull worker does
not grant verifier or serving authority. Registry access mode and trust-root
mode are independent: private transport alone never disables transparency
checking. For an explicitly approved first-party private key-only deployment,
configure the verifier's dedicated `private_kms_key` policy with exact
repository identities and pinned Cosign 3.x, as described in the
[verification worker deployment contract](../../crates/workers/rustok-verification-worker/docs/README.md#explicit-first-party-private-key-trust).
The application selects one mounted verification endpoint. The verifier
reads `RUSTOK_VERIFICATION_POLICIES_JSON` and selects one complete policy by
exact OCI repository; multiple independent private and Marketplace routes
may coexist, without a cross-mode fallback. Align the application
trust/capability policy revisions with the policies it uses. Unknown and
ambiguous repository selectors fail closed. Each route owns a private trust
cache; separate deployment identities remain necessary for provider IAM
isolation.

The corresponding publication signer is configured independently and cannot
sign a different repository. For module builds and Alloy publication, set
`RUSTOK_MODULE_BUILD_COSIGN_SIGNING_MODE` or
`RUSTOK_REGISTRY_VALIDATION_COSIGN_SIGNING_MODE` respectively, to
`transparency_required` or explicitly approved `private_key_only`. The
optional corresponding `..._COSIGN_SIGNING_ENV_FILE` points to an absolute
protected provider/CA input mount, not inherited environment. Static
publication uses mandatory `cosign_signing_mode` and optional
`cosign_signing_env_file` in its digest-pinned publisher JSON. Align the
exact OCI target and signer key with the independent verification route and
configure the parent registry client's trusted CA separately. See the
[shared signer contract](../../crates/utils/rustok-build-publication/docs/README.md).

The `tenant_id` field is mandatory: a nonnil UUID approves only that tenant and explicit
JSON `null` approves only platform scope. Omission is invalid; the same
slug/version can have distinct scope approvals. Platform entries cannot set
`allow_platform_fallback` to true. Admission consumes them through
`POST /api/operator/modules/artifact-admission/preview` and
`POST /api/operator/modules/artifact-admission` with a separately configured
`X-RusTok-Host-Token` of `manage` authority (see host authority credentials
above). Never expose this credential in a browser, tenant token or request
body. The confirmation digest and durable receipt bind platform scope; the
platform actor comes solely from the host credential. The tenant endpoints
and tenant session privileges cannot admit a platform artifact. Both paths
share the same two concurrent external-I/O slots per application host.
Platform admission does not activate the artifact or grant tenant access.

Platform serving is separately opt-in. On an exact **platform** release entry
(`"tenant_id": null`), set `"allow_platform_serving": true` only when the
deployment has approved it as the platform default, including the exact
frozen platform dependency closure. Omitted/false denies new selection;
tenant entries cannot set it. The global default is inherited according to
the existing per-installation tenant intent contract. A prior explicit tenant
withdrawal cannot be lost when replacing/restoring a platform release: the
target must retain an explicit disabled intent for that tenant before selection.
This requires review, not synthesizing tenant receipts.

The machine-operator lifecycle uses the same host manage credential on these
application-host-only paths:

- `GET /api/operator/modules/artifacts`: bounded platform admission inventory
  and exact selection CAS revisions, not observed node readiness.
- `POST /api/operator/modules/artifact-transitions/start`: reviewed
  `installationId`, decimal-string `expectedRevision`, bounded
  `observationSeconds`, `reason`, and `idempotencyKey`. The host derives
  placement, matching executor pools and readiness; no direct activation.
- `GET /api/operator/modules/artifact-transitions/checkpoint?operationId=<uuid>`:
  exact platform checkpoint; no tenant checkpoint fallback.
- `POST /api/operator/modules/artifact-transitions/rollback`: exact
  `operationId`, decimal-string `expectedRevision`, `reason` and
  `idempotencyKey`; the owner selects only its retained direct predecessor.
- `POST /api/operator/modules/artifact-transitions/finalize`: exact
  `operationId`, decimal-string `expectedRevision`, `idempotencyKey`;
  the owner checks observation/finalization conditions.
- `POST /api/operator/modules/artifacts/deactivate` and `/uninstall` use
  `installationId`, decimal-string `expectedRevision`, `reason` and
  `idempotencyKey`; only inactive eligible installations are removable,
  and removal never purges retained data.

Fresh global selection/withdrawal fails closed when the database owner cannot
prove complete admission, uninstall and tenant intent visibility under RLS.
Do not weaken tenant policies to bypass this guard. A successful owner
selection is not fleet-mounted readiness. Host credentials must never be
exposed through either tenant Admin.


An empty grant list explicitly denies all host capabilities; nonempty grants must
name declared capabilities with their concrete constraints. Neither
descriptor capability claims nor registry metadata create permissions.
Advance policy/grant revisions when the corresponding authority changes.
For a previously admitted, active Optional platform artifact, set
`allow_platform_fallback` to true only on the exact tenant/release policy
entry that is approved to select this inherited provider. Its exact digests,
trust/capability/grant revisions and tenant-effective sandbox grants and limits
must still match; every dependency requires its own applicable approval.
Omitted/false is default deny. This tenant-effect opt-in is not permission to
admit, activate, roll back or uninstall platform-scope installations. Configuration is loaded
at host initialization; distribute the same reviewed revision across all
replicas and restart them before treating policy changes as fleet-wide.
The server compares the exact actual policy/graph confirmation digest on
every new write. The chosen registry reader uses either approved anonymous strict HTTPS or
authenticated, bounded mTLS pull-worker streaming from an approved private
registry. No private credential or arbitrary remote host fallback is available
to the application process. Durable storage and strict transactional event
publishing must be configured. The normal HTTP timeout bounds an admission
attempt; use the original digest and idempotency UUID to recover an uncertain
response rather than assuming the operation did not commit.

The endpoints and remaining boundaries are documented in the
[server README](../../apps/server/docs/README.md#tenant-initial-artifact-admission-2026-12-25).

---

## 6. Rate Limiting & Protection

| Key | Environment Variable | Default | Description |
| :--- | :--- | :--- | :--- |
| `settings.rustok.rate_limit.enabled` | `RATE_LIMIT_ENABLED` | `true` | Global toggle for ingress rate limiting. |
| `settings.rustok.rate_limit.backend` | `RATE_LIMIT_BACKEND` | `memory` | Rate limit storage backend: `memory` (in-process, 100,000 live keys per namespace; new keys receive 503 at capacity) or `redis` (distributed; prevent eviction of unexpired counters, preferably dedicated noeviction Redis; ACL must permit SET NX PX, PTTL, GET, INCR, PEXPIRE and Lua script execution). |
| `settings.rustok.rate_limit.requests_per_minute` | — | `60` | General API request quota per IP window, shared by HTTP and GraphQL WebSocket operation starts. Optional verified tenant/app scope is additional, never replaces IP. |
| `settings.rustok.rate_limit.burst` | — | `10` | Allowable burst capacity for standard requests. |
| `settings.rustok.rate_limit.auth_requests_per_minute` | — | `20` | Shared IP-only quota for REST and GraphQL credential operations (including password change and logout), verification, reset, invite, and GraphQL WebSocket authentication endpoints. Trusted bearer dimensions do not partition this budget. |
| `settings.rustok.rate_limit.oauth_requests_per_minute` | — | `30` | Quota for OAuth token, authorization, consent, revocation, and browser-session flows; always charged per IP. |
| `settings.rustok.rate_limit.trusted_auth_dimensions` | — | `true` | Add a verified bearer-derived IP+tenant/app counter to the mandatory IP counter outside the Auth namespace. Does not increase IP quota; WebSocket operations remain IP-only. |

---

## 7. Event Bus, Transactional Outbox & Messaging

| Key | Environment Variable | Default | Description |
| :--- | :--- | :--- | :--- |
| `settings.rustok.events.delivery_profile` | `RUSTOK_EVENT_DELIVERY_PROFILE` | `outbox` | Select `outbox` (database queue and relay) or `iggy` (PostgreSQL journal and Iggy delivery). |
| `settings.rustok.events.relay_interval_ms` | `OUTBOX_RELAY_INTERVAL_MS` | `1000` | Polling interval in ms for the transactional outbox relay worker. |
| `settings.rustok.events.channel_capacity` | `EVENT_CHANNEL_CAPACITY` | `128` | In-memory broadcast buffer capacity for domain event subscribers and the hard event-forwarder admission bound. |
| `settings.rustok.events.backpressure.enabled` | — | `false` | Enables configurable warning/critical thresholds; a hard admission bound at `channel_capacity` is always enforced. |
| `settings.rustok.events.backpressure.max_queue_depth` | — | `10000` | Configurable outstanding-event limit when enabled; the effective value is capped at `channel_capacity`. |
| `settings.rustok.events.backpressure.warning_threshold` | — | `0.7` | Configurable warning threshold when backpressure is enabled. |
| `settings.rustok.events.backpressure.critical_threshold` | — | `0.9` | Configurable rejection threshold when backpressure is enabled. |
| `iggy.tcp_address` | `IGGY_TCP_ADDRESS` | `127.0.0.1:8090` | TCP connection endpoint for bundled or external Iggy message stream. |
| `iggy.root_username` | `IGGY_ROOT_USERNAME` | `iggy` | Administrative credentials for stream creation and topic management. |
| `iggy.root_password` | `IGGY_ROOT_PASSWORD` | `iggy` | Secret credentials for Iggy cluster authentication. |

---

## 8. Search & Projection Engine

| Key | Environment Variable | Default | Description |
| :--- | :--- | :--- | :--- |
| `settings.rustok.search.enabled` | `SEARCH_ENABLED` | `true` | Toggle for platform search indexing and queries. |
| `settings.rustok.search.driver` | `SEARCH_DRIVER` | `postgres` | Search provider: `postgres` (native tsvector), `meilisearch`. |
| `settings.rustok.search.url` | `SEARCH_URL`, `MEILISEARCH_URL` | `""` | Search service endpoint URL when using remote search drivers. |
| `settings.rustok.search.api_key` | `SEARCH_API_KEY` | `null` | Authentication key for external search clusters. |
| `settings.rustok.search.index_prefix` | `SEARCH_INDEX_PREFIX` | `rustok_dev_` | Multi-tenant index prefix preventing namespace collisions. |

---

## 9. Caching & Redis

| Key | Environment Variable | Default | Description |
| :--- | :--- | :--- | :--- |
| `redis.url` | `REDIS_URL`, `RUSTOK_REDIS_URL` | *none* | Redis connection URI (e.g. `redis://localhost:6379/0`). |
| `cache.backend` | `CACHE_BACKEND` | `memory` | Caching engine: `memory` (Moka in-process), `redis`. |
| `cache.default_ttl_secs` | `CACHE_DEFAULT_TTL_SECS` | `300` (5m) | Base TTL for domain query results and permission cache snapshots. |

---

## 10. Logging & Observability

The host does not read a YAML `logger` section. Use these environment variables;
`RUST_LOG` controls the tracing filter and `RUSTOK_LOG_FORMAT` selects output
format. The release container sets JSON format by default.

| Key | Environment Variable | Default | Description |
| :--- | :--- | :--- | :--- |
| — | `RUST_LOG` | `info` | Tracing `EnvFilter` directives; defaults to `info` when unset or invalid. |
| — | `RUSTOK_LOG_FORMAT` | `pretty` | `json` selects JSON output; unset or other values select pretty output. |
| — | `RUST_BACKTRACE` | Rust runtime default | Standard Rust panic backtrace control. The release container sets `1`. |
| — | `RUSTOK_METRICS` | `true` | Enables metrics unless set to `0`, `false`, `no`, or `off`. |
| — | `RUSTOK_SERVICE_NAME` | `rustok-server` | Fallback service name when `OTEL_SERVICE_NAME` is unset. |
| — | `RUSTOK_THREAD_STACK_SIZE` | `8388608` bytes | Tokio worker thread stack size; accepted range is 2 MiB through 64 MiB, otherwise the 8 MiB default is used. |
| — | `OTEL_ENABLED` | `false` | Enables OpenTelemetry distributed tracing export when set to `true`, `1`, `yes`, or `on`. |
| — | `OTEL_EXPORTER_OTLP_ENDPOINT` | `http://localhost:4317` | gRPC/HTTP endpoint for the OpenTelemetry collector when tracing is enabled. |
| — | `OTEL_SERVICE_NAME` | `rustok-server` | Highest-priority service identifier reported to tracing backends. |
| — | `OTEL_SAMPLING_RATE` | `1.0` | Head-based trace sampling ratio; values are clamped to the range 0.0–1.0. |
| — | `RUSTOK_OBSERVABILITY_BEARER_TOKEN` | *none* | Dedicated monitoring credential. Send its raw value in `X-RusTok-Observability-Token`; required in release builds for `/metrics`, detailed health endpoints and full readiness diagnostics. The legacy `RUSTOK_METRICS_BEARER_TOKEN` is a fallback. Host-global endpoints also require the separate `RUSTOK_HOST_AUTHORITY_CREDENTIALS` read credential. |

---

## 11. Email & Outbound Communication

| Key | Environment Variable | Default | Description |
| :--- | :--- | :--- | :--- |
| `settings.rustok.email.enabled` | `EMAIL_ENABLED` | `false` | Master toggle for outbound transactional email. |
| `settings.rustok.email.provider` | `EMAIL_PROVIDER` | `smtp` | Mail transport provider. |
| `settings.rustok.email.from` | `EMAIL_FROM` | `no-reply@rustok.local` | Default sender email address in RFC 5322 format. |
| `settings.rustok.email.reset_base_url` | `RESET_BASE_URL` | `http://localhost:3000/reset-password` | Base URL used to construct password reset verification links. |
| `settings.rustok.email.smtp.host` | `SMTP_HOST` | `localhost` | Outbound SMTP relay hostname. |
| `settings.rustok.email.smtp.port` | `SMTP_PORT` | `1025` | Outbound SMTP relay port (587 requires STARTTLS; 465 and custom ports use implicit TLS). |
| `settings.rustok.email.smtp.username` | `SMTP_USERNAME` | *none* | Authentication username for SMTP relay. |
| `settings.rustok.email.smtp.password` | `SMTP_PASSWORD` | *none* | Authentication secret for SMTP relay. Scrubbed on debug inspect. |

All eight environment variables above are read by `RustokSettings::from_settings`
and override their YAML counterparts. `EMAIL_ENABLED` accepts true/false,
1/0, yes/no, or on/off; `EMAIL_PROVIDER` accepts `smtp` or `none`;
`SMTP_PORT` must be an integer from 1 through 65535. SMTP username and
password must either both be set or both be empty. SMTP never falls back to
plaintext, and an individual exchange has a 30-second ceiling (a shorter
caller deadline still wins). Port 1025 also requires implicit TLS; a plaintext
local development relay is not supported by this configuration.

The runtime readiness check connects to the configured SMTP relay and issues a
NOOP under the existing bounded dependency check. Failure degrades readiness
without taking unrelated HTTP traffic offline. This check submits no mail and
does not prove recipient delivery.

In production, enabled SMTP email requires a non-local, non-placeholder SMTP
host and sender domain, an HTTPS reset URL on a non-placeholder host, and no
placeholder credentials. Reserved example domains and common `CHANGE_ME`
values are rejected during settings validation.

---

## 12. Verification and Operational Runbooks

For specific operational workflows, consult the dedicated guides:
- [Safe Database Migrations & Squashing](../guides/safe-database-migrations-and-squashing.md)
- [Tenant Runtime Profiles Specification](./tenant-runtime-profiles.md)
- [Security Audit & Vulnerability Runbook](../guides/security-audit.md)
- [Continuous Code Review & Slop Remediation Standards](../CONTINUOUS_CODE_REVIEW.md)
