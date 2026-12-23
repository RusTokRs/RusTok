---
entities:
  - config://apps/server/config/production.redis.example.yaml#settings.rustok.readiness.outbox_max_pending_lag_seconds
  - config://apps/server/config/production.redis.example.yaml#settings.rustok.readiness.search_max_lag_seconds
---

# Health endpoints (`apps/server`)

This document describes the behavior of health endpoints in `apps/server/src/controllers/health.rs`.

## Endpoints

- `GET /health` — basic process status and application version.
- `GET /health/live` — liveness probe.
- `GET /health/ready` — readiness probe with aggregated status of dependencies and modules.
- `GET /health/runtime` — operator-facing snapshot runtime guardrails.
- `GET /health/modules` — health only for registered modules. Probes run
  concurrently, up to 32 at a time, with a two-second per-module timeout and
  one five-second request budget. Timed-out or skipped probes report
  `degraded`, not `healthy`; other results are retained. The response remains
  HTTP 200 after authorization and lists modules by slug.

## Authentication

- `/health` and `/health/live` remain public.
- `/health/ready` always exposes the aggregate status. Its detailed checks
  and module diagnostics require both host `read` authority
  (`X-RusTok-Host-Token`) and the observability bearer credential in release
  builds.
- `/health/runtime`, `/health/modules` and `/metrics` require both the
  observability bearer credential and host `read` authority. The host token
  alone does not bypass the separate monitoring gate.
- Configure `RUSTOK_OBSERVABILITY_BEARER_TOKEN` and send its raw value in
  `X-RusTok-Observability-Token`. The legacy
  `RUSTOK_METRICS_BEARER_TOKEN` environment variable remains a fallback, and
  `Authorization: Bearer ...` remains a compatibility header. When the
  observability bearer gate is configured, supplying both header transports
  (or duplicate values) is rejected as ambiguous.
- In release/production-security mode, the observability bearer must be
  configured; otherwise the protected endpoints fail closed. In non-release
  mode it is optional only when neither token environment variable is set.
  The legacy variable is considered only when the primary variable is absent.
  An empty, whitespace-only, quoted-empty or non-Unicode selected setting
  is invalid in every mode: protected endpoints return HTTP 503 and public
  readiness remains aggregate-only. To opt out in development, unset both
  variables rather than assigning an empty value.
  Host authority remains required for operator details in every mode.

If `apps/server` is running in `settings.rustok.runtime.host_mode = "registry_only"`, the health/observability surface
works as a read-only catalog host, not as a full monolith.

Important: `host_mode` does not replace deployment profile. `DeploymentProfile` continues to describe build/deploy
surface (`monolith`, `server-with-admin`, `server-with-storefront`, `headless-api`), while
`settings.rustok.runtime.host_mode` describes the exact runtime-exposed surface:
`full`, `api`, `worker`, `admin_ssr`, `storefront_ssr`, or `registry_only`.
The `/health/runtime` snapshot reports this exact value; it does not infer a host mode
from the build/deployment profile.

A separate compile-time profile invariant: `embed-admin` and `embed-storefront`
control not only routes but also linkage of the corresponding UI hosts. Similarly,
`mod-commerce`, `mod-blog`, `mod-forum`, and `mod-pages` control inclusion of their
REST/OpenAPI transport fragments, so reduced profiles do not link transports outside
their selected surface.

## Readiness model

`/health/ready` returns:

- `status`: `ok | degraded | unhealthy`
- `checks`: infrastructure checks
- `modules`: module health from `ModuleRegistry`
- `degraded_reasons`: list of degradation causes

### Dependency checks

- `database` — critical check for DB availability;
- `jwt_cluster_lease` — critical check of the same local monotonic lease used
  by JWT signing and verification. The HTTP host registers it in every host
  mode, including static JWT mode. An expired or unavailable lease yields HTTP
  503, even if the process is alive. No key or generation metadata is exposed;
- `database_schema` — critical check for mandatory runtime schema tables:
  `tenants`, `users`, `sys_events` when the active delivery profile is
  `outbox` or `outbox_iggy`, and the journal checkpoint, publication evidence
  and module completion tables when the active profile is `iggy`.
  `search_documents` is required when `rustok.features.search_indexing = true`;
- `registry_catalog_schema` — verifies the schema used by the authoritative
  catalog projection. Critical in registry-only mode, non-critical on other
  HTTP hosts (their independent surfaces can remain available), absent on
  worker-only hosts. Checks table accessibility, not validity of every release.
- `cache_backend` — basic check of tenant cache path. Its public readiness reason includes the pending-generation count but never echoes raw Redis/recovery error text;
- `marketplace_providers` — non-critical snapshot of configured catalog
  providers. Local-only operation composes no synthetic remote provider; every
  registry in `RUSTOK_MARKETPLACE_REGISTRIES` is unknown until its first
  successful outbound fetch and degraded after a failed outbound fetch.
  Cache hits do not update last-success time or clear failures. Local admission
  failures, such as a filter outside cache-key limits or all fetch permits
  being in use, do not report the remote registry as degraded. The check
  performs no network request itself. Operator detail is exposed through the
  owner-backed `marketplaceRegistryFreshness` GraphQL query and matching native
  admin transport. Both require `modules.manage` and return logical registry
  ID, typed status, last-success time, and consecutive failures without
  endpoint URLs or remote error content.
- `tenant_cache_invalidation` — non-critical check of the durable tenant-cache generation listener for cross-instance invalidation;
- `event_transport` — critical check of event transport initialization;
- `search_backend` — non-critical TCP connectivity check for an enabled
  remote search backend. Disabled search and local drivers omit this check.
  An enabled remote backend without a valid endpoint degrades readiness.
  Local index lag and its metrics still follow `rustok.features.search_indexing`
  independently.
- `storage` — non-critical shared object-store check for every runtime host (independent of the Media feature); registry-only hosts do not initialize or probe storage.
  HTTP readiness and GraphQL `systemHealth` share the same serialized probe.
  It writes and reads back a fresh payload on a runtime-owned staging key,
  then deletes the object even if the read failed or returned stale bytes.
  Cleanup accepts an already absent object and verifies absence with HEAD;
  a successful delete response alone is insufficient.
  Write and read-back share a two-second deadline; cleanup gets its own
  two-second budget. A write-only backend cannot report healthy.
  The probe task publishes `rustok_media_storage_health` before releasing its
  lock, even if the original request times out or is cancelled. Admission
  delays and shutdown rejections can degrade a response without replacing the
  last completed backend sample.
- `email_backend` — non-critical configuration check of email transport: `smtp` must be enabled;
  `none` is explicitly reflected as degraded.
- `outbox_pending_lag` — non-critical check of the age of the oldest pending event, enabled
  when the active delivery profile uses the transactional outbox. The standalone
  Iggy profile marks the Outbox module inactive instead of degrading readiness
  for missing SQL queue evidence;
- `search_index_lag` — non-critical check of maximum lag between `search_documents.updated_at`
  and `search_documents.indexed_at`.

The search lag check and `rustok_search_max_lag_seconds` round nonnegative
intervals to whole seconds. SQLite parses timestamps at millisecond precision,
so sub-millisecond values may differ from PostgreSQL. SQLite's search lag and
stale counts compare parsed instants, including their time-zone offsets, rather
than timestamp text. They compare timestamps in already-indexed rows only. A zero result does **not** prove that the index is
fresh or complete: an empty index, missing documents, or source changes not yet
projected can also yield zero. `rustok_search_metrics_collection_status` reports
query/decoding success, not freshness. If SQLite cannot parse either
timestamp on any indexed row, readiness degrades and the scrape marks only
the time-derived signals as unknown (`NaN`); document and tenant coverage
counts remain available. `rustok_search_bootstrap_pending_tenants`
can identify tenants with source rows but no indexed rows; it does not detect a
partially indexed tenant. Use owner search consistency diagnostics and indexing
error/queue monitoring as additional signals. An authoritative freshness check
requires a durable source checkpoint or reconciliation against all projection
inputs.

Lag thresholds are set in `settings.rustok.readiness`:

```yaml
readiness:
  outbox_max_pending_lag_seconds: 300
  search_max_lag_seconds: 300
```

Exceeding the threshold moves `/health/ready` to `degraded`, but not to `unhealthy`: lag requires operator action,
but by itself does not mean the process should be removed from service discovery as hard failure.

A metrics scrape refreshes health and counters for the same four configured
rate-limit namespaces as readiness: API, Auth, OAuth and Search. These
observations run concurrently, so a slow namespace does not defer the others.
Scrapes do not replace readiness's circuit or report missing limiters as healthy.

### Dependency circuit recovery

Guarded dependency and module checks share a breaker per runtime and check
name. Three consecutive actual failures (including the two-second per-check
timeout) open it for 30 seconds. During that interval the dependency is not
called and the existing criticality determines the reported failure status.
After the cooldown, one check at a time may attempt recovery. A failed
recovery immediately reopens the circuit; a successful one clears the streak.
Overlapping callers reuse a completed observation published after they entered
the circuit instead of counting it twice. The circuit uses an observation
sequence for this decision, so equal clock ticks cannot double-count a failure
or cause a sequential probe to reuse an older result. Independent check names
remain concurrent. The five-second overall readiness deadline still bounds
waiting for checks. Completed results are retained; unfinished work is cancelled
and each unfinished check reports a timeout with its declared criticality. An
optional timeout degrades readiness without making it unavailable; an unfinished
critical check still fails readiness. Required checks enter the bounded queue
before optional checks. Cancellation releases the per-check guard without
recording a synthetic breaker observation or clearing recovery state. This is process-local
readiness observation, not a distributed circuit breaker. Source regression
tests are authored, not run.

### Runtime worker checks

Every HTTP-serving runtime host verifies the cache-reconciliation
supervisors that protect its local schema and routing caches. These checks run
in `full`, `api`, `admin_ssr`, and `storefront_ssr` modes even though the
API/SSR hosts do not run the general background-worker set:

- `worker:field_definition_cache_generation` — critical only in HTTP-serving
  modes; the GraphQL field-definition cache must reconcile the durable
  generation and invalidate stale schemas after missed events or database recovery;
- `worker:seo_redirect_cache_reconciliation` — critical when `mod-seo` is
  compiled and the host serves requests; it is not required in worker-only or
  registry-only mode.

Worker and registry-only hosts do not compose GraphQL and do not start these
GraphQL-owned cache services. In `full` and `worker` host modes
`/health/ready` additionally verifies the mandatory general background
workers with actual handles in the server runtime shared store.

Checks are published in `checks` with `kind = "worker"`:

- `worker:outbox_relay` — critical worker if the active delivery profile uses
  the transactional outbox and runtime built relay config;
- `worker:outbox_retention` — critical worker when the resolved `EventRuntime`
  includes an Outbox retention configuration;
- `worker:remote_executor_reaper` — critical worker if
  `rustok.registry.remote_executor.enabled = true`;
- `worker:event_forwarder` — critical once the server-owned `EventBus` and its
  in-process Outbox forwarder have been composed; it is optional before that bus exists;
- `worker:seo_bulk`, `worker:seo_sitemap`, and `worker:seo_index_repair` —
  critical when their corresponding settings are enabled and the build contains
  `mod-seo`. They observe the same supervised SEO worker handle under distinct
  configuration gates.
- `worker:auth_retention` — critical if auth retention is enabled;
- `worker:module_event_dispatcher` — critical once the event runtime has been
  composed. An explicit empty listener registry still requires a live dispatcher:
  it distinguishes “no local handler” from “listener registry not initialized”.
  Before composition binds that registry, readiness fails closed;
- `worker:module_work_scheduler` — critical when module composition registered scheduled work.
  Before the registration set is evaluated it is treated as required; an absent or empty
  registration set does not require a scheduler task. Startup is serialized per
  runtime context; this does not establish fleet-wide ownership or work progress;
- `worker:module_transition_watchdog` and `worker:module_artifact_maintenance` — critical;
- `worker:payment_provider_event_recovery` (`mod-payment`),
  `worker:paid_order_create_label` (`mod-commerce`),
  `worker:marketplace_financial_recovery` (`commerce-marketplace-financial`), and
  `worker:product_media_release` (`mod-product`) — critical when compiled in;
- `worker:product_index_refresh` (`mod-product`), `worker:social_graph_index`
  (`mod-social_graph`), `worker:forum_search_inbox` and
  `worker:forum_search_contract_consumer` (`mod-forum`),
  `worker:comments_tcp_listener` and `worker:comments_schedule_audit_handoff`
  (`mod-comments`), and the notification intake/fanout/candidate workers
  (`mod-notifications`) — critical once their corresponding handles are
  registered; optional before those module runtimes start them;
- `worker:module_work_scheduler` — supervises registered module work, including Workflow cron when installed and enabled.

Comments audit handoff takes the exact source row lock before evaluating
lease expiry using the PostgreSQL wall clock. Publication rechecks the lease
after its canonical event write and rolls both back on expiry. The retry and
dead-letter settlement entrypoints share the same locked failure transition;
a worker blocked beyond its deadline cannot settle the expired claim.

An explicitly enabled module-owned consumer requires its selected owner before
opening broker subscriptions, registering Outbox obligations, or electing the
worker as required. Unselected optional owners do not start their default
workers. A selected Forum owner without its projection source is a startup
error, not a silently disabled reconciler.

If a worker is disabled by settings, check remains `ok` and `non_critical` with reason
`worker disabled by runtime settings`. If a mandatory worker is not registered in `shared_store`
or its task has already finished, check becomes `critical` + `unhealthy`. This prevents considering full
runtime ready until mandatory relay/worker lifecycle is started.
Worker and cache-supervisor readiness are sampled after awaited dependency
and module checks, immediately before the final bootstrap, JWT lease and
shutdown checks. A required worker that terminates during a slow dependency
probe therefore cannot leave a previously captured healthy worker result in
the final response. This is a late local observation, not an atomic snapshot
across independently running tasks. Source regression authored, not run.
Most checks establish local task liveness; the cache-reconciliation checks also
require the supervisor's latest reconciliation state to be healthy. They do not
measure continuous progress, backlog age, or remote workers, and do not yet cover
every background worker. Monitor the relevant queues and errors separately; a green
readiness result is not proof that every recovery queue is draining.

### Registry-only mode

In `settings.rustok.runtime.host_mode = "registry_only"` readiness aligns with actually started surface:

- `database_schema` checks the admitted writer: Outbox requires `sys_events`;
  Iggy requires its journal checkpoint and publication ledger, not Outbox
  or the Iggy consumer completion table. The search table is not required
  even when the shared configuration enables search indexing;
- database connectivity, cache, marketplace provider, shutdown, and
  host-level lease checks still apply;
- `tenant_cache_invalidation`, `event_transport`, `search_backend`, rate-limit runtime and module runtime are not checked;
- GraphQL schema and its Flex field-definition cache tasks are not composed;
  the shared worker inventory marks the Flex reconciler disabled for this
  mode, so Prometheus does not report a required missing worker;
- `modules` in readiness are not used as hard gate and return operator marker instead of attempting to validate full module runtime.

### Module health and context-bound dependencies

`RusToKModule::health()` does not receive host-wide context, so the module cannot itself check host-owned runtime dependencies: DB schema, SMTP mailer, outbox relay worker, backlog/DLQ, search connector or indexing lag. For such modules, module-level health should not return unconditional `Healthy`.

Specific checks are performed in `/health/ready`:

- `email_backend` checks effective email transport;
- `event_transport`, `worker:outbox_relay` and `outbox_pending_lag` check outbox runtime;
- `search_backend` and `search_index_lag` check search runtime.

Therefore, context-bound modules like `rustok-email`, `rustok-outbox` and `rustok-search` return `Degraded` at module health level as operator marker, and the final readiness decision is made by readiness aggregation based on runtime checks.

## Aggregation

- if there is a `critical` check with status `unhealthy`, overall status is `unhealthy`;
- if there is no critical `unhealthy`, but there are non-`ok` checks, overall status is `degraded`;
- if all checks are `ok`, overall status is `ok`.

## Runtime guardrails

The HTTP request budget covers queued admission and handler work until response
headers. On each poll the deadline takes priority over a ready admission or
handler, even if its wake arrives before the timer wake. Expiry returns the
usual HTTP 504 without polling the handler again. The budget does not preempt
a synchronous poll, time out subsequent response streaming, or roll back
already completed side effects.

A request matched by Axum retains its route-template metrics label even if it
times out while waiting for admission or middleware returns before the handler.
Unmatched requests still use the fixed fallback labels; raw URL segments are
never used as metric labels.
If the server bypasses a storefront locale route to serve embedded admin or
return its JSON 404, HTTP metrics instead use the existing fallback bucket
for the original server path.

A GraphQL WebSocket that cannot confirm its inbound task stopped within the
join grace leaves failure evidence for runtime shutdown, even if the peer
disconnected before shutdown began. A task error that was already joined
during ordinary connection teardown is logged but does not mark the later
runtime shutdown incomplete.

The HTTP rate-limit runtime owns its periodic in-memory counter cleanup tasks.
Explicit shutdown closes registration, cancels the tasks and waits for their
completion within the drain budget. Dropping the last registry owner without
an explicit drain still requests cancellation rather than detaching tasks;
this fallback does not wait for their completion. Redis counters and rate-limit
admission are unchanged.

`/health/runtime` returns a rollout-aware snapshot for operators:

- `status` and `observed_status` for effective/raw severity;
- `rollout` (`observe|enforce`);
- `host_mode` (`full|registry_only|api|admin_ssr|storefront_ssr|worker`);
- `runtime_dependencies_enabled` — whether full runtime dependency layer is up;
- `reasons` with human-readable degradation causes;
- `rate_limits`, `event_bus`, `event_transport`, `remote_executor`.

Prometheus surface now also publishes:

- `rustok_runtime_guardrail_runtime_dependencies_enabled`
- `rustok_runtime_guardrail_host_mode{mode="full|registry_only|api|admin_ssr|storefront_ssr|worker"}`
- `rustok_runtime_guardrail_remote_executor_enabled`
- `rustok_runtime_guardrail_remote_executor_state`
- `rustok_runtime_guardrail_remote_executor_active_claims`
- `rustok_runtime_guardrail_remote_executor_expired_claims`
- `rustok_runtime_guardrail_remote_executor_config{setting="lease_ttl_ms|requeue_scan_interval_ms"}`

Worker/readiness metrics:

- `rustok_runtime_worker_state{worker}`: `-1 = missing`, `0 = disabled`,
  `1 = running`, `2 = stopped`. Worker labels include the readiness workers above
  (using underscores instead of the `worker:` prefix), including
  `field_definition_cache_generation` and the feature-gated
  `seo_redirect_cache_reconciliation`, retention, and enabled SEO variants.
  Newly covered worker labels are also emitted as disabled for host modes
  that do not require them; feature-gated labels exist only when compiled in.
- `rustok_runtime_worker_lifecycle_state{worker,state}`:
  `starting = 1`, `ready = 2`, `degraded = 3`, `stopping = 4`, `failed = 5`.
- `rustok_runtime_worker_restarts_total{worker="outbox_relay"}` — number of restart cycles for relay supervisor
  after unexpected termination of internal worker task.

Worker lifecycle transitions are logged structurally through `worker` and `instance_id`: handle start,
relay loop start, shutdown signal, panic/restart and unexpected exit. Auth/email paths log only delivery status
and recipient/error; reset, verification, invite and refresh token values are not included in logs/metrics.

Email backend metrics:

- `rustok_email_backend_state{provider="none|smtp"}`:
  `0 = disabled`, `1 = enabled`, `2 = degraded/miswired`.
- `rustok_email_send_success_total`
- `rustok_email_send_failure_total`
- `rustok_email_send_skipped_total`

Outbox relay metrics:

- `rustok_outbox_backlog_size`
- `rustok_outbox_pending_lag_seconds`
- `rustok_outbox_retries_total`
- `rustok_outbox_dlq_total`
- `rustok_outbox_relay_processed_total`
- `rustok_outbox_relay_success_total`
- `rustok_outbox_relay_failure_total`
- `rustok_outbox_relay_retry_total`
- `rustok_outbox_relay_dlq_total`
- `rustok_outbox_relay_latency_ms_total`
- `rustok_outbox_relay_latency_samples`

Search metrics:

- `rustok_search_queries_total{surface,engine,status}` — search throughput and error rate by `status`;
- `rustok_search_query_duration_seconds{surface,engine}` — latency histogram for search query path;
- `rustok_search_slow_queries_total{surface,engine}`;
- `rustok_search_indexing_operations_total{operation,entity,status}`;
- `rustok_search_indexing_duration_seconds{operation,entity}`;
- `rustok_search_max_lag_seconds`;
- `rustok_search_lagging_tenants_total`.

The detailed snapshot contract and its Prometheus representation are described in [runtime-guardrails.md](../../../docs/guides/runtime-guardrails.md).

## Local runbook for `registry_only`

If you need to locally run a read-only catalog host from the same `apps/server` binary, the canonical
minimum is currently:

```bash
RUSTOK_RUNTIME_HOST_MODE=registry_only cargo run -p rustok-server
```

```powershell
$env:RUSTOK_RUNTIME_HOST_MODE="registry_only"
cargo run -p rustok-server
```

Minimum smoke after start:

```bash
curl -i http://127.0.0.1:5150/health/ready
curl -i http://127.0.0.1:5150/health/runtime
curl -i http://127.0.0.1:5150/health/modules
curl -i http://127.0.0.1:5150/catalog?limit=1
curl -i http://127.0.0.1:5150/catalog/blog
curl -i http://127.0.0.1:5150/api/openapi.json
```

Expected behavior:

- `GET /health/ready` and `GET /health/modules` return `200`, despite reduced surface;
- `GET /health/runtime` explicitly returns `host_mode="registry_only"` and `runtime_dependencies_enabled=false`;
- `GET /catalog` returns the current read-only catalog contract with `ETag`, `Cache-Control` and `X-Total-Count`;
- `GET /catalog/{slug}` is the canonical detail contract for external discovery;
  both routes use the negotiated locale and, if available, the site default from
  the same request policy snapshot before applying owner translation fallback;
- `GET /api/openapi.json` advertises only registry/health/metrics/swagger surface;
- startup skips default SuperAdmin tenant/user/RBAC provisioning in `registry_only`, preserving the read-only durable-state contract;
- `POST /v2/catalog/publish`, `POST /v2/catalog/publish/{request_id}/validate`, `POST /v2/catalog/publish/{request_id}/stages`, `POST /v2/catalog/publish/{request_id}/request-changes`, `POST /v2/catalog/publish/{request_id}/hold`, `POST /v2/catalog/publish/{request_id}/resume`, `POST /v2/catalog/runner/claim`, `POST /v2/catalog/owner-transfer` and `POST /v2/catalog/yank` should not be available and normally give `404`;
- `GET /api/graphql`, `GET /api/auth/me`, `GET /admin` should not be available and normally give `404`.

Marketplace hosts follow `X-Total-Count` using `limit` and `offset` when
reading an external catalog. A registry without this header is treated as
returning a complete, single-page catalog. The entire catalog read shares one
request deadline and one response byte budget, and is limited to 16 pages.
Incomplete or inconsistent page sequences are not cached; the host reports
that provider as degraded and keeps serving its local catalog.
The host sends the caller's resolved language and fallback as a normalized
`Accept-Language` preference on every catalog page and module detail request.
List, detail and not-found cache entries are scoped to that preference, and
the host never forwards raw browser headers or cookies to the registry.
A successful detail response must identify the exact requested module. A
mismatch is a provider failure, not a cacheable card or not-found response.

For automated local checking, the same runtime contract is covered in
`scripts/verify/verify-deployment-profiles.sh` and `scripts/verify/verify-deployment-profiles.ps1`.
If you need to run the same smoke against an external dedicated host, these same scripts now
understand `RUSTOK_REGISTRY_BASE_URL`, optional `RUSTOK_REGISTRY_SMOKE_SLUG` and optional
`RUSTOK_REGISTRY_EVIDENCE_DIR`.

If checking the reduced build matrix specifically, it's useful to separately confirm the compile-time slice:

- `cargo check -p rustok-server --no-default-features` for the narrowest headless compile-time binary;
- `cargo check -p rustok-server --no-default-features --features redis-cache` for headless binary with Redis-backed runtime integrations;
- with server-side SEO/catalog/runtime changes, additionally one module-sliced profile like
  `cargo check -p rustok-server --no-default-features --features mod-commerce` or targeted
  no-commerce content host, if the specific deployment should not pull foreign transport surface.

## Production rollout for `modules.rustok.dev`

For the external dedicated catalog host, the canonical deployment contract is currently:

- build profile: `headless-api` (`--no-default-features`; add `redis-cache` only if deployment actually uses Redis-backed runtime integrations);
- runtime host mode: `RUSTOK_RUNTIME_HOST_MODE=registry_only`;
- process role: separate read-only host for V1 catalog, not a reduced monolith;
- V2 write-path is not routed to this host and should not be available after rollout.

For this dedicated host, `mod-commerce` is not a mandatory compile-time dependency if the catalog
does not publish ecommerce REST/OpenAPI surface.

Minimum production checklist before switching traffic:

1. Ensure deployment is built with the same `apps/server` binary, but without embedded admin/storefront surface.
2. Ensure runtime env explicitly sets `RUSTOK_RUNTIME_HOST_MODE=registry_only`.
3. Check `/health/ready` and `/health/runtime` on target instance.
4. Check `GET /catalog?limit=1` and `GET /catalog/{slug}` on target instance.
5. Check `ETag`, `Cache-Control` and `X-Total-Count` on `GET /catalog?limit=1`.
6. Check `GET /api/openapi.json` and ensure the spec has no `/v2/catalog/*`, `/api/graphql`, `/api/auth/*`.
7. Check negative smoke: `POST /v2/catalog/publish`, `POST /v2/catalog/publish/{request_id}/validate`, `POST /v2/catalog/publish/{request_id}/stages`, `POST /v2/catalog/publish/{request_id}/request-changes`, `POST /v2/catalog/publish/{request_id}/hold`, `POST /v2/catalog/publish/{request_id}/resume`, `POST /v2/catalog/runner/claim`, `POST /v2/catalog/owner-transfer`, `POST /v2/catalog/yank`, `GET /api/graphql`, `GET /admin` should give `404`.

Provider-agnostic edge/runtime invariants for this host:

- edge/CDN/reverse proxy must not rewrite path prefix and query string for `/catalog*`, `/health/*`, `/metrics`, `/api/openapi.*`;
- edge must not remove `ETag`, `Cache-Control`, `If-None-Match` and `X-Total-Count`, because this is part of the live catalog contract;
- edge must not replace API responses with its own HTML error pages for `404` on write/admin paths;
- `GET /catalog*` can be cached only with respect to origin headers; `/health/*` and `/api/openapi.*` should not become long-lived CDN cache;
- TLS termination/HSTS and redirect policy should be configured on edge, but without path rewrites and without downgrade to `http`;
- WAF/rate-limit layer must not inject auth headers and must not turn expected `404` on write-path into provider-specific `401/403`, otherwise external reduced-surface contract is lost.

Canonical automated smoke for already deployed host:

```bash
export RUSTOK_REGISTRY_BASE_URL="https://modules.rustok.dev"
export RUSTOK_REGISTRY_SMOKE_SLUG="blog"
export RUSTOK_REGISTRY_EVIDENCE_DIR="./tmp/modules-rustok-dev-smoke"
./scripts/verify/verify-deployment-profiles.sh
```

```powershell
$env:RUSTOK_REGISTRY_BASE_URL="https://modules.rustok.dev"
$env:RUSTOK_REGISTRY_SMOKE_SLUG="blog"
$env:RUSTOK_REGISTRY_EVIDENCE_DIR="C:\tmp\modules-rustok-dev-smoke"
./scripts/verify/verify-deployment-profiles.ps1
```

This external smoke does not replace the local build/profile matrix, but complements it:

- checks `/health/ready` and `/health/runtime` already on public host;
- checks `/health/modules` as live marker for registered `ModuleRegistry` even on reduced host;
- checks `GET /catalog?limit=1` and `GET /catalog/{slug}` on live instance;
- checks `ETag`, `Cache-Control` and `X-Total-Count`;
- checks reduced OpenAPI (`/api/openapi.json` and `/api/openapi.yaml`) for absence of write/API/UI surface;
- checks that `POST /v2/catalog/*`, `POST /v2/catalog/runner/claim`, `POST /v2/catalog/owner-transfer`, `POST /v2/catalog/yank` and `GET /admin` actually give `404`.

Minimum evidence package after rollout:

- save stdout/stderr external smoke from `scripts/verify/verify-deployment-profiles.sh` or `.ps1`;
- save `/health/runtime` response as rollout snapshot for this release;
- save snapshot `GET /api/openapi.json` as proof of reduced surface;
- record artifact identifier / build SHA / image tag and smoke check timestamp;
- if CDN/WAF is in front of host, separately note effective cache/TLS policy and absence of path rewrites for catalog endpoints.

If `RUSTOK_REGISTRY_EVIDENCE_DIR` is set, verify script automatically saves there at least:

- `runtime-headers.txt` and `runtime-body.json`;
- `catalog-headers.txt` and `catalog-body.json`;
- `openapi-headers.txt` and `openapi-body.json`;
- `openapi-yaml-headers.txt` and `openapi-yaml-body.yaml`;
- `registry-smoke-metadata.txt` with `base_url`, `smoke_slug` and UTC timestamp.

Minimum acceptance after rollout:

- `/health/ready` returns `200`;
- `/health/runtime` returns `host_mode="registry_only"` and `runtime_dependencies_enabled=false`;
- `GET /catalog` responds as the cache-friendly current contract;
- `GET /catalog/{slug}` responds as the canonical detail contract;
- reduced OpenAPI does not advertise write/API/UI surface;
- V2 write-path and monolith shell are actually unavailable from outside.

Rollback for this host remains normal rollback of deployment artifact or traffic switch to previous release. Important invariant: do not switch `modules.rustok.dev` to `full` runtime as temporary measure, because this breaks dedicated read-only catalog host contract.
Separately for rollback/incident path: if smoke fails specifically on reduced surface, first rollback deployment or traffic switch, not fix problem with temporary full-host routes enablement.

## Production rollback and incident ownership

For full runtime, rollback should not change event delivery, auth or search/index path semantics. Basic order:

1. Record failing artifact identifier, image tag/build SHA, configuration snapshot and rollback reason.
2. Switch traffic to previous verified release or rollback deployment artifact without changing runtime contracts.
3. Do not enable `registry_only` or `full` runtime as hidden workaround if it changes the public surface of current host.
4. Check `/health/ready`, `/health/runtime` and `/metrics` after switch.
5. Check outbox backlog/DLQ, auth login/token flows and search lag before re-enabling traffic.
6. Record post-rollback evidence: timestamp, artifact id, health snapshot, key metrics backlog/lag/error-rate and list of follow-up tasks.

Incident response ownership is established at team responsibility level, without binding to specific people:

| Area | Primary owner | Mandatory escalation path |
|---|---|---|
| Outbox/event delivery | Platform foundation on-call | `crates/modules/rustok-outbox` owner + server runtime owner |
| Auth/JWT/RBAC | Platform security/auth on-call | `crates/modules/rustok-auth` owner + server API owner |
| Search/index projection | Search module on-call | `crates/modules/rustok-search` owner + platform database/runtime owner |

If incident affects multiple areas, Platform foundation on-call becomes coordinator, because it owns composition root and runtime readiness gates.

## Check reliability

For readiness checks, the following are used:

- timeout on check execution;
- in-process circuit breaker;
- fail-fast behavior on open circuit.

Most checks have a two-second execution timeout. Storage instead uses the
shared probe's separate admission, write/read, and cleanup timeouts. That lets
readiness report the actual cleanup result rather than timing out a healthy
probe after two seconds. The five-second overall readiness deadline still
applies; an admitted storage probe can finish cleanup after the response.
