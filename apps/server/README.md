# RusToK Server

## Purpose

`apps/server` owns the main backend composition root for RusToK.

## First-party module catalog

`ManifestManager::preview_initial_presets` resolves first-party roots, ordinary
dependencies and co-requisites without changing the serving manifest, tenant
defaults or installation. It checks exact local pins, exclusions and advanced
opt-ins. The SHA-256 review hash covers catalog policy and inventory, intent,
selected package facts, co-requisite ranges, reasons, build topology, features
and preflight outcome. `recheck_initial_preset_review` recomputes those facts.
The review leaves source bytes, unselected releases, seed intent and durable
admission generations unbound.

Before setup completes, `POST /api/install/composition/preview` requires the
setup token and returns module slugs, the review hash
and a build-blocked flag. Versions, reasons and blocker details remain internal.
The endpoint cannot select external artifacts, approve a build or apply a release.

The additive native preset preview retains exact installed entries and defaults, returns separate retained/new membership and local package versions, rejects unprotected Core, retained exclusions and version drift, and checks opt-in only for new advanced modules. The platform adapter reads an existing owner revision without bootstrapping, validates the serving registry, and rechecks the revision, active manifest hash and review hash. The trusted server confirmation adapter now admits an owner idempotency receipt, recalculates the review and queues one candidate through the existing revision/hash-locked owner transaction. It rejects empty additions, stale reviews and unsupported new membership (including transitive additions); no active composition is replaced or tenant defaults changed. Exact terminal retries reuse the existing receipt. This is not yet a transport or deployment/activation path: host authorization, local package/source evidence, full physical build coverage and admitted deployment remain prerequisites.

Native candidate and release selection now share a parsed server Cargo feature graph. Before a native candidate can be queued, preflight also validates the selected checkout package metadata through the shared Manifest deployment gate, including co-requisites of owners disabled by tenant defaults. Preflight checks package-local transitive `mod-*` activation, not only explicit roots; excluded Tax pulled by Cart is rejected. Tax joins the source-level managed membership policy as backend-only (no independent admin/storefront feature). This does not prove complete Cargo dependency closure, role artifact admission or physical exclusion from all hosts.

Embedded Leptos Admin no longer selects AI merely through SSR: the
`mod-ai` feature weakly forwards `ui-ai` only when the admin host is
selected. The shared hydration/CSR feature planner follows AI membership,
and Blog cannot enable AI UI by itself. AI's native lifecycle and other
unconditional dependencies remain separate Core-only blockers.

The built-in inventory lists AI, Iggy Connector and Alloy independently of
installed membership. Package manifests supply versions, dependencies and UI
metadata. Native candidate admission and runtime activation have separate checks.

The default native commerce composition now includes Tax, and Cart's package and distribution feature graph include Tax, Region and Fulfillment. Tax remains Optional outside the commerce composition. Existing deployment snapshots must be adopted through the reviewed release flow before running the new registry; this source change does not rewrite active snapshots.

## Responsibilities

HTTP and GraphQL WebSocket preserve the complete tenant-admitted locale in
request and Channel context. The legacy system-message language enum is only
a rendering projection and cannot reject a valid runtime locale. Tenant
locale fallback uses the shared script-aware and regional-parent chain.
Mounted verification remains pending.

Deferred GraphQL WebSocket admission reads the authoritative Tenant locale
policy rather than pairing cached data with a current revision. The connection
lease binds the complete owner projection and existing local tenant version.
Every existing authority revalidation also reads the owner policy under a
bounded timeout; observed invalidation, drift or owner failure closes the
connection through the existing reconnect path. HTTP retains its coalesced
TTL cache. This adds an owner-policy read per WebSocket authority revalidation,
not per HTTP request; mounted runtime verification remains pending.

Tenant locale generation handles the shared platform-wide and wildcard keys
as global invalidations. An unknown or nil tenant coordinate also clears all
local locale snapshots before acknowledging the verified generation; it does
not leave unrelated policies stale or require a listener restart. Owner reads
have an enforced two-second I/O budget, including HTTP cache fills and
unready-listener bypasses. Event publication remains asynchronous after the
owner transaction; cache reconciliation does not promise transactional
cross-replica visibility.
Repeated HTTP Accept-Language fields share one byte/range budget and one quality order. Explicit query/header/cookie choices remain single preferences; otherwise the host tries ranked browser preferences against one tenant policy snapshot before using the site default. Browser negotiation retains canonical exclusions and ranked wildcards. The most specific named range controls exclusion, duplicate identities retain highest quality, and only unmatched enabled locales qualify for a positive wildcard. If every installed language is excluded, language negotiation remains advisory and the host serves the site default.

RBAC generation-watchdog pre-migration diagnostics distinguish the
RBAC generation table from unrelated missing relations. Shutdown
interrupts pending watchdog admission, and multi-stage module
transition/artifact maintenance stops before entering additional
independent durable operations. On graceful artifact-maintenance exit, the
owner closes local published-key CAS admission and records a drain-bound
shutdown acknowledgement only when a current drain and settled effects
permit it. This is not a process-exit or provider-quiescence certificate.


Cache-managed value targets support atomic memory-only replacement through a
runtime-bound prepared candidate. It is not an administrative command and
does not change Redis coordination or distributed subscribers. Invalidations
wait through reversible admission; retirement wakes queued calls.
Redis status monitor replacement retains aborted but unjoined tasks under its
startup lock; shutdown collects both retired and current monitor tasks.
Cache listener startup for Channel/RBAC invalidation, tenant generation,
tenant locale and Redis-status is stop-interruptible during unfinished
initial recovery and replacement joins. Shutdown still takes and drains
already published JoinHandles under each listener's registration lock.


Public direct worker starters register Product Search channel repair,
Notifications intake/candidate/fanout, Forum Search inbox/contract, Product
Index refresh, Social Graph Index, Comments TCP listener and Comments durable
audit handoff JoinHandles under one runtime-local lock also used when
shutdown takes those handles. This closes
check-stop/publication races without holding the lock during async broker,
database or task-drain operations.


- Compose platform modules into the live runtime.
- Expose GraphQL, HTTP, and Leptos server-function surfaces.
- Serve embedded admin release assets directly from the bundle without copying
  their contents for each request. HTML nonce rewriting still uses a separate
  response buffer. Conditional GET and HEAD handle repeated If-None-Match
  fields and weak comparison of opaque entity tags without assuming UTF-8.
  A HEAD request that supplies Accept-Encoding omits Content-Length rather
  than reporting the uncompressed size of a potentially encoded GET.
  A failed If-Match precondition returns 412 before If-None-Match can return
  304. The asset's weak ETag cannot satisfy a strong If-Match comparison;
  If-Match: * still matches an existing asset.
  Missing assets and browser subresource requests do not fall back to the SPA
  document. Extensionless SPA navigation still works, and fallback responses
  vary on Sec-Fetch-Dest so caches keep navigation and asset misses separate.
- Keep `/api` and `/graphql` reserved for the server. Requests not handled by
  any server path return the JSON 404 rather than being treated as a
  localized storefront route.
  Nested `/admin` paths also stay out of storefront locale routes: they use
  the mounted admin shell or return the JSON 404 if it is disabled.
  Explicit server routes continue to take precedence.
- Host runtime orchestration, background tasks, and platform-owned control planes.
  When `OTEL_ENABLED` selects OTLP export, initialize the exporter on the
  server's Tokio runtime before host startup and flush it before that runtime
  is dropped, including when host startup returns an error.

## Entry points

- `src/main.rs`
- `/api/graphql`
- `/api/fn/*`
- server task/runtime entrypoints under `src/tasks` and `src/services`

## Interactions

- Uses `crates/libs/rustok-core` and platform/domain modules as the backend composition root.
- Serves `apps/admin`, `apps/storefront`, `apps/next-admin`, and `apps/next-frontend`.
- Hosts platform-owned runtime layers such as MCP management, module composition, and orchestration bridges.

## FBA provider composition

Server bootstrap owns deployment configuration, secret supply and provider construction.
This is composition-root work; domain rules and transport mechanics remain with their
owners. Current selectors are deliberately bounded:

- `RUSTOK_PRODUCT_CATALOG_PROVIDER=grpc` selects the remote catalog projection, SKU
  identity, and REST and GraphQL storefront list ports on the same connection.
  Set `RUSTOK_PRODUCT_VARIANT_REPLAY_GRPC_BEARER_TOKEN`
  on both processes to serve ProductVariant replay to Index. The catalog read
  selector leaves command placement to the command selector.
  Use a separate `RUSTOK_PRODUCT_LOCALE_REPLAY_GRPC_BEARER_TOKEN` to enable
  localized Product replay on the same connection.
- `RUSTOK_PROFILE_MEDIA_PROVIDER=grpc` selects Profiles public-image descriptors.
  It does not move all Media operations or image-byte delivery.

Explicit remote selection requires its owner in the validated module registry and
a build with the matching transport (Product: `mod-product`; Media: `media-grpc`
or `mod-profiles`). Otherwise startup rejects the configuration before opening
a connection. Embedded defaults remain inert for unselected owners.
Invalid selected-remote configuration or connection aborts startup. Index query
admission and absence watermarks still require the shared database profile.

Bootstrap prepares the selected native module declaration generation once,
before connecting providers or opening storage and durable Events routes.
The generation is kept unpublished and uniquely owned; after the Events writer
is admitted, the host consumes it to bind runtime-dependent providers. Owner
declaration failures therefore stop startup before those external effects.
The finalized extension registry and deployment-selected providers are
published in one host-owned `SharedHostRuntimeContext` before module-work
registration, GraphQL schema composition or native server-function routing.
All three consumers use the same provider snapshot; GraphQL does not construct
providers or start cache reconciliation workers. Worker hosts retain the shared capability context
without composing an unserved GraphQL schema. Serving-only cache services
are started explicitly by host bootstrap.

See the [configuration reference](../../docs/operations/configuration-reference.md#51-fba-provider-selectors)
and [FBA contract](../../docs/backend/module-backend-architecture.md#fba-contracts).

### Forum / Taxonomy in-process composition

When the distribution registry selects both `forum` and `taxonomy`, host assembly
registers `services/forum_taxonomy.rs` as `Arc<dyn ForumTaxonomyPort>` before
Search/SEO/GraphQL/native capability snapshots. Compiling the Cargo features alone
does not enable the adapter for a Forum-only registry. The adapter accesses only
Taxonomy owner APIs and preserves each read's supplied connection or transaction;
missing connections fail explicitly. Sync retains owner alias history and the
canonical `forum-category-{uuid}` key. Hierarchy/tag writes use the same aggregate
transaction. There is no new module dependency cycle or direct host Taxonomy SQL.

Scoped acceptance commands (not executed here: Cargo is absent):

```sh
cargo test -p rustok-server --no-default-features --features mod-forum --lib services::forum_taxonomy::tests
cargo test -p rustok-taxonomy --test owner_category_read strict_module_parent_projection
cargo test -p rustok-forum --test taxonomy_read_wiring
```

The adapter tests use real Taxonomy migrations/APIs, not a fake provider. They cover
transaction-local canonical/alias routes, hierarchy, tags and rollback, tenant/scope
refusal, storage failure and joint-registry selection. Their source and Node guards
are not runtime or mounted cross-client evidence; production readiness remains open.
This adapter is in-process/shared-database only. See the canonical
[Forum plan](../../crates/modules/rustok-forum/docs/implementation-plan.md).

### Mounted Product storefront evidence

To exercise the Query Graph list through both mounted HTTP transports without
external services, run this fixture with the embedded storefront:

```sh
cargo test --locked -p rustok-server --no-default-features --features mod-commerce,embed-storefront \
  --test product_remote_storefront_http mounted_native_and_graphql_catalog_use_one_direct_product_read_per_request
```

The fixture starts a loopback server and uses isolated SQLite platform state
and a counting Product test double. It verifies one selected owner call for
each native or GraphQL request, including empty results and owner unavailability.
To include the real Product owner and authenticated gRPC on loopback, set
`RUSTOK_PRODUCT_QUERY_GRAPH_HTTP_DATABASE_URL` to a **fresh disposable** local
PostgreSQL database named `qg_http_*` (an explicit port is required), then run:

```sh
cargo test --locked -p rustok-server --no-default-features --features mod-commerce,embed-storefront \
  --test product_remote_storefront_http -- --ignored --exact query_graph_postgres::both_mounted_lists_reach_real_postgres_product_over_grpc
```

The real-owner fixture applies owner migrations and seeds test data; it never
uses the application's configured database. It is independent of the
standalone Product and Taxonomy fixture below.


Build the host HTTP test executable with the Commerce profile selected.

```sh
cargo test --locked -p rustok-server --no-default-features --features mod-commerce \
  --test product_remote_storefront_http --no-run
```

Set `RUSTOK_PRODUCT_TEST_COMMERCE_HOST_BIN` to the executable printed by Cargo
before running the Product PostgreSQL fixture with `RUSTOK_TAXONOMY_TEST_SERVICE_BIN`.
The fixture runs the host executable with the live Product credential and endpoint.
It sends HTTP requests through the production router and middleware on loopback.
The consumer uses a fresh SQLite database for platform state, while Product and
Taxonomy use separate PostgreSQL databases and run in their own processes.
The successful run covered localized tags and retryable errors after Taxonomy
shutdown through Commerce REST and GraphQL. The fixture also exercises the Direct
`storefrontProductCatalog` GraphQL list against that live Product process, and
the real Leptos catalog server function when compiled with `embed-storefront`.
It verifies filtered results, exact totals and tags, an empty search result,
and fail-closed behavior for tagged pages after Taxonomy shutdown.
[Provider fixture setup](../../crates/modules/rustok-taxonomy/docs/README.md#verification),
[Product verification record](../../crates/modules/rustok-product/docs/implementation-plan.md#mounted-commerce-storefront-lists-2026-11-25).

For browser parity, compile the same test with `mod-commerce,embed-storefront`.
Set `RUSTOK_PRODUCT_TEST_STOREFRONT_PROBE` to the absolute path of
`apps/next-frontend/tests/run-product-storefront-probe.sh`. Install the Next
storefront dependencies and Playwright Chromium first. The fixture seeds the
active composition from the manifest entries supported by its compiled registry.
While Taxonomy is running, it starts both storefronts against the same API and
checks the Product identity, search form submission, and the zero-match catalog
state in both. See the [browser verification record](../../crates/modules/rustok-product/docs/implementation-plan.md#mounted-storefront-browser-parity-2026-12-02).

## Manifest-derived build plans

Blog, Forum, and Forms select the native runtime and Leptos packages from
the same candidate manifest. Forms uses `ui-forms` in admin and
`forms-intake` in the storefront; it has no storefront UI package. Direct builds still use
the checked-in defaults. Candidate build plans and embedded release builders
share one feature-selection policy. For queued jobs, the executor builds the
embedded admin bundle first and serializes writes to the same workspace.

Install/Uninstall for those modules queues a revision-bound candidate without
updating the serving composition. The runtime still verifies the active
manifest against its own compiled registry. Removing a managed module
excludes its runtime and Leptos contributions, not shared dependencies such
as Taxonomy or Email or the owner packages' installer `migrations` features. Candidate compilation
is not deployment or activation.

The managed membership preflight checks the serving manifest against its
actual registry, then checks the target against the selected server build
features rather than the old registry. A target that retains a module feature
without membership, lacks a required optional native runtime feature, or
selects a different build package is rejected before queueing. This is a
feature-selection check, not proof of transitive Cargo exclusion, a successful
build or deployment. Both dependency preview and mutation enforce it.

Native installation resolves the selected package, transitive ordinary
dependencies and deployment co-requisites against the active manifest and the
local package catalog. Co-requisites expand membership without introducing
reverse dependency or migration-order edges. For example, adding Product
includes Inventory and Pricing and their missing ordinary prerequisites.
Existing installed packages are not replaced or automatically re-enabled.
The preview lists absent required packages; both admin clients allow confirmation
only when the complete target passes validation. A confirmed revision submits
one build request with the entire selected manifest and delta. Existing
packages and their version selections are retained. Unavailable packages,
cycles, incompatible dependency versions and invalid deployment selections
reject the operation; no partial manifest is published. Tenant enablement is a
separate operation. This does not expand the managed native build pilots or
provide signed release activation for modules outside the current build path.

## Production container configuration

The production Docker image is fail-closed by default: it sets `RUSTOK_ENV=production`, `RUSTOK_CONFIG_DIR=/app/config`, and `RUSTOK_HTTPS=true`. Mount the operator-managed `production.yaml` at `/app/config/production.yaml` (or provide an equivalent config through the configured directory). Development and test configuration files are deliberately not copied into the production image. The configured `server.port` and `PORT`/`RUSTOK_PORT` overrides must be in `1..=65535`; port zero is rejected rather than binding an ephemeral port.

Every release build also enforces the host's production-security posture even when `RUSTOK_ENV` is explicitly set to `staging` or `development`. That label cannot relax database, HTTPS/HSTS, JWT, tenant-isolation, Secure-cookie, CORS, WebSocket, observability, or installer setup-token checks. Debug builds may use the selected non-production profile; environment-label-only behavior remains separate where it is intentionally not a security gate.

## Auth config

`apps/server/src/auth.rs` adapts the host configuration snapshot into
`rustok-auth`.
Production also requires an independently provisioned JWT authority via
`RUSTOK_JWT_AUTHORITY_DATABASE_URL`, `RUSTOK_JWT_AUTHORITY_ID` and
`RUSTOK_JWT_WITNESS_DATABASE_URL`. Both external DB URIs require
`sslmode=verify-full`. Follow the
[offline import and recovery contract](../../crates/modules/rustok-auth/docs/README.md#independent-jwt-authority)
before starting a new production host; no automatic fallback is allowed.

`auth.jwt.secret` is the independent host MAC root for host MAC proofs,
OAuth consent CSRF, credential binding and durable authority/witness
authentication. It is never JWT signing or verification material.

The executable requires `RUSTOK_JWT_KEYRING_FILE` in every environment. The
file must contain four independent signing pairs. Access (direct and OAuth)
supports RS256 and explicit ES256; password reset, email verification, and
invite remain RS256-only. Missing files, missing pairs, invalid history, and
key reuse fail closed. See the [Auth key document contract](../../crates/modules/rustok-auth/docs/README.md#process-local-hot-reload).
There is no static/default HS256
fallback and no inline, environment or `settings.auth.algorithm` crypto
override. `settings.auth` is limited to policy fields:
`refresh_expiration`, `issuer`, `audience` and `min_password_length`.

The host validates the document before connecting to the application database
or applying migrations, then admits the generation through the durable fence
before publishing the signer. Production still requires the independent
authority and witness; development uses the same admission interface with its
local fence. Full development Compose runs the Auth-owned
`validate-jwt-keyring` command in the migration container before any
application migration. Both migration and server containers mount the
dedicated keyring directory read-only so atomic replacement remains visible.
See the [root quick start](../../README.md#local-stack-launch).

When `settings.features.oauth_enabled` is true and the host mode is not
`worker` or `registry_only`, `settings.auth.issuer` must be an absolute root URL:
HTTPS in production, or HTTPS / `http://localhost` / `http://127.0.0.1` in
development. Userinfo, path, query, and fragment components are rejected.
OAuth discovery advertises this exact JWT issuer; it never derives an issuer
from request Host or forwarded headers.

## Request trust and client IP

The host ignores `Forwarded` and `X-Forwarded-*` by default. To enable
forwarded client identity, configure `rustok.runtime.request_trust` with
`forwarded_headers_mode: trusted_only` and explicit
`trusted_proxy_cidrs`. Never use a public client subnet as a trusted proxy.

When the immediate peer is trusted, client identity is resolved from the
rightmost `X-Forwarded-For` / RFC `Forwarded` hop towards the caller, stopping
at the first untrusted address. This identity is also used for API rate-limit
keys. Missing or malformed trusted-side hops fall back to the actual peer;
an untrusted peer cannot supply an authoritative forwarding header. If both
header formats are present, `X-Forwarded-For` takes precedence. For
forwarded host and scheme, the host consumes the most recently appended
(rightmost) value instead of trusting a potentially spoofed first value.
The selected value is decoded only after isolating it from the preceding
chain: opaque bytes in caller-controlled earlier values do not invalidate a
valid proxy-appended host or scheme. An opaque nearest value remains invalid.
When `X-Forwarded-Host` or `X-Forwarded-Proto` is present but malformed,
it is not silently replaced by a conflicting RFC `Forwarded` value.
RFC `Forwarded` remains a fallback only when the corresponding `X-Forwarded-*`
header is absent; forwarded schemes other than `http` and `https` are ignored.
RFC Forwarded elements are split from the trusted end with quoted delimiters
preserved. Duplicate parameter names and malformed selected elements are
rejected; malformed forwarded host values do not fall back to the direct Host.
A valid element with no host still permits the direct Host fallback. Duplicate
direct Host fields are never authoritative, even with trusted forwarding.

**Ingress requirement:** the edge proxy must discard untrusted incoming
forwarded headers or append the actual observed client IP. A proxy that
blindly passes through client-supplied forwarding headers without appending
its observed peer cannot supply verifiable client identity. Keep the trusted
CIDRs narrow, including only proxies under operator control.

In production, refresh-session cookies are always marked `Secure`, even
when forwarded-protocol headers are absent or not trusted. Outside production,
the `Secure` flag is enabled only when trusted proxy context reports HTTPS.
Cookie-session login/register issue a canonical HttpOnly token/seed envelope;
refresh derives the generation-bound proof server-side. Deploy with the
matching BFFs and revoke pre-cutover sessions; bare cookies are rejected.

## Docs

- [App docs](./docs/README.md)
- [Platform docs index](../../docs/index.md)

## Known Limitations / Pending Implementation

- Initial marketplace admission is available to direct tenant operators and
  separately to authenticated host-manage operators for explicitly approved
  platform releases. Admission stays inactive; the separate host-only governed
  lifecycle requires explicit platform serving approval and complete owner
  visibility. Private registry reads use a separate mTLS pull worker; deployment credentials, signed verification and fleet-mounted proof remain pending;
  see [initial artifact admission](docs/README.md#tenant-initial-artifact-admission-2026-12-25).

- The built-in catalog lists Digital Keys. Stock excludes it and Digital
  Case selects it. The catalog also adds Customer as a mandatory Commerce
  dependency despite guest checkout support. See [catalog reconciliation](docs/implementation-plan.md#catalog-and-composition).
- Both pilot server feature selections pass. Physical schema and client
  isolation and observed HTTP rollout remain [open checks](../../docs/modules/module-presets-plan.md#module-interaction-review).
  An unbound deployment adapter still blocks installation.
- Atomic successor retirement and lossless retired host completion compaction
  are source-wired offline operations. Multi-owner PostgreSQL/broker runtime
  verification remains pending; owner and neutral poison receipts remain
  under their existing retention authority. See [event transport](docs/event-transport.md).
- Protected Modules GraphQL fields share one read/manage document gate and
  a resolver-side credential ceiling intersected with live scoped RBAC.
  Recovery, reviewed settings CAS, transition and retention fields are
  included; public/shell availability and stronger host authority stay distinct.
- Host GraphQL availability uses the same effective tenant policy as module
  navigation. Some Blog/Forum HTTP and native adapters, Search eligibility,
  and background consumers still check the stored tenant override directly.
  The shared GraphQL check does not verify or replace those separate guards.
- Native package removal is not complete across the catalog. Forum, Blog,
  and Forms are the reference build boundaries: removal excludes their
  runtime and Leptos surfaces without deleting installer migration history.
  The
  [removal matrix](../../scripts/verify/verify-native-module-removal-matrix.py)
  reports these package edges without deploying. The focused Commerce,
  Marketplace and Order fixtures also pass `--strict`, preserving historical
  migrations and excluding the unselected runtimes and UI packages. This does
  not admit live removal or an operator-triggered rollout.
- Managed native candidate snapshots are not yet wired to trusted signed-build
  admission and activation. Staging must prove uninstall, reinstall, preserved
  data and rollback before operators rely on the controls in production.

- The current feature settings use a fixed set of boolean keys. Cohort rollout
  is tracked as a [deployment-driven extension](docs/implementation-plan.md#targeted-feature-rollout-and-database-support).
- Forum's selected hierarchy provider now reaches base/richer topic/reply reads,
  dependent discovery/read-state consumers, vote/subscription transaction gates
  and report preflights in source, plus create-policy admission/management and
  split/fork/reply-range policy comparisons. Native storefront/admin creation
  forwards the same capabilities. Richer/moderation category management and public
  moderation admission now preserve the selected provider/transaction too,
  including GraphQL/HTTP moderation factories. Move/merge comparisons and
  route-tombstone snapshots still contain standalone loaders. Full inherited-policy acceptance remains a
  security-related blocker tracked in the Forum implementation plan; source
  wiring and authored-but-unexecuted Rust tests are not runtime certification.
- The Forum/Taxonomy host adapter's Rust/real-owner regressions and mounted
  GraphQL/REST/native/SEO/Search acceptance remain unexecuted in this environment;
  source registration does not prove production runtime readiness.
- Platform build history, active-build reads, GraphQL buildProgress and GET /ws/builds are host-global and require explicit HostAuthority::Read; tenant module-read/list/manage permissions alone do not grant access. The GraphQL module-permission classifier does not add a second tenant gate to these host-authorized fields. The process-local BuildEventHub is not a durable or distributed stream, so progress can be missed across restarts or replicas. The WebSocket captures host authority at upgrade; rotating the host token requires reconnecting existing sockets. Both GraphQL and `/ws/builds` upgrades participate in the runtime-owned WebSocket shutdown drain; new upgrades return HTTP 503 after shutdown admission closes, and existing sockets attempt a bounded 1001 close.
- Installer HTTP jobs heartbeat every 30 seconds. A five-minute heartbeat gap
  atomically moves a stale `running` job to `recovery_required`; both states
  share one database-enforced admission slot, so a stale attempt is never
  reset to `failed` or silently replaced. The executor marks ambiguous
  database/schema/session/receipt/state outcomes as requiring recovery, and
  `FreshInstallCleaned` is no longer used when cleanup did not actually run.
  Late heartbeats and terminal writes cannot revive or overwrite a quarantined
  job. The status API exposes the host job even when its target session is not
  in the runtime database; the receipts API returns an explicit conflict
  rather than a misleading empty list in that case. The host job ledger and
  target session/receipts remain separate persistence boundaries: this detects
  interruption and blocks retries, but does not automatically resume or
  reconcile remote target effects. Operators must inspect the target database
  and receipts before retrying. Lease expiry is never permission for takeover.
- OAuth manifest synchronization is atomic and serialized per tenant. The
  all-tenants bootstrap pass commits one tenant at a time, not as a single
  cross-tenant transaction. Built-in auth email delivery remains best effort.
- Static module-settings changes use the canonical transactional outbox. The
  legacy in-process EventBus-to-Outbox bridge is still not crash-durable before
  its first outbox insert: a process crash or forced abort in that window can
  lose a non-transactional event. Business mutations requiring atomic publication
  must use `TransactionalEventBus`. Search lag and worker readiness do not cover
  all failure modes; see the server implementation plan.
- First-party in-place refresh rotation records each superseded refresh-token
  digest in `session_refresh_history` in the same transaction as the rotation.
  Reuse of any recorded generation after the 30-second concurrency grace
  revokes the session. During grace, a matching independent operation proof
  can recover the still-current successor, including when the new cookie
  arrived but the response body did not. Other duplicates conflict without
  revoking the live session. Recovery does not extend the refresh deadline.
  The migration backfills only the last available old digest; overwritten
  pre-migration generations cannot be reconstructed. Built-in client proof
  persistence/forwarding, API reference updates and runtime evidence remain
  open; see the [Auth plan](../../crates/modules/rustok-auth/docs/implementation-plan.md).
- Direct-user authentication for `POST /api/graphql` returns HTTP 401 with
  `x-rustok-auth-admission: direct-session-unavailable` and `Cache-Control: no-store`
  when an authenticated bearer identifies a direct session the tenant-scoped
  owner lookup finds missing, revoked, or expired. The middleware has not
  invoked GraphQL. An ordinary invalid access token, workspace/RBAC denial,
  transient authority error, or resolver failure does not carry this marker.
- WebSocket authentication leases use the earlier of signed JWT expiry and
  the persisted direct-session (including the absolute cap) or OAuth access
  registration deadline. Revalidation rejects a shortened deadline and never
  extends an existing connection lease. Source regression added; compilation
  and mounted verification remain pending.
- OAuth refresh-token reuse now propagates failed revocation persistence as
  `server_error`, allowing the caller to retry after a storage outage instead of
  falsely reporting only an invalid grant. Its 30-second grace window suppresses
  family revocation for a likely concurrent duplicate. A retry carrying the same
  `x-rustok-refresh-retry-key` proof can recover only the exact still-current
  successor for that refresh-token generation; requests without a matching proof,
  outside the grace window, or after the successor is no longer current return
  `invalid_grant`. Recovery never extends the successor or family deadline.
  Durable incident/retry evidence and two-replica failure-injection verification
  remain pending.

- Artifact execution leases bind each host execution to its exact installation,
  sandbox grant constraints, direct request scope, dependency/co-requisite
  closure, security revisions, selection generations, tenant lifecycle/override
  intent, active composition revision/hash, deployment readiness and exact
  node-assignment observations. For server-composed structured-data and
  event-outbox SQL effects, admission locks direct Auth/RBAC authority, all
  artifact activation fences in the closure, active composition, reconciliation
  state, registry release authority and captured HTTP channel generation. The
  current installation/grant and capability constraints are rechecked, and the
  fences remain held through commit. Composition replacement/restore does not
  renew older leases. Remaining gaps are full effective-policy revision,
  operational maintenance authority, deferred/background channel context and
  continuous worker/node liveness. Non-SQL effects (HTTP, MCP, secrets and
  object storage) still rely on per-call host admission and owner-specific
  checks rather than the same commit fence. PostgreSQL cross-owner lock
  ordering/contention and deployed worker/runtime/cancellation evidence remain
  unverified. Do not treat the in-memory lease as durable replay authority or
  automatically retry ambiguous effects. **Owners:** server host,
  `rustok-modules`, Auth/RBAC and individual capability owners. **Removal
  condition:** add owner-side fences for the remaining effective-policy/
  maintenance and non-SQL effect boundaries, then pass PostgreSQL contention
  and both in-process/worker runtime regressions. See the [execution capability
  lease ADR](../../DECISIONS/2026-11-27-artifact-execution-capability-lease.md);
  source regressions remain unrun at the user's request.


## Acknowledged sealed delivery (source only)

The reservation-fact continuation source-wires acknowledged sealed module startup on the actual
listener bus. `outbox` awaits explicit local handlers; `outbox_iggy` accepts the original frame
at the configured primary, then awaits required local delivery. Failure retains the same Outbox
identity for retry, potentially resending remotely. Root `DomainEvent` delivery through the
Outbox target now awaits matching registered module handlers; the generic in-process broadcast
API remains best-effort. The host composes owner handlers and durable artifact intake; it never
publishes Inventory facts. See the [root-delivery decision](../../DECISIONS/2026-11-18-acknowledged-root-event-delivery.md).
The new transport-double and regression definitions are uncompiled/unrun, not real Iggy/cursor/ACK
or relay/restart/concurrency evidence. Canonical digests, SQL/Search, generic Index and Product
step 8 remain open. See the [runtime contract](docs/README.md#acknowledged-sealed-delivery-2026-11-01-source-only)
and [source packet](../../crates/modules/rustok-inventory/contracts/evidence/reservation-events-source.json).

## Inventory source fan-out continuation (2026-11-02; source only)

Fan-out checks compiled sealed required-module policy before primary sending: an active but
unmatched registry cannot silently ACK Inventory source/reservation facts. With a match, primary
acceptance precedes awaited local completion; failure retains the original frame for at-least-once
retry. Product remote-only routes remain supported; host has no Inventory source SQL/conversion.

Four memory/fan-out definitions use transport/listener doubles, not Iggy cursor or Index evidence.
At this publication handoff the production consumer code was not yet selected. The following
selected-consumer source continuation supersedes that missing-code boundary, not deployment proof. Tests/compilation/runtime remain unrun;
[owner evidence](../../crates/modules/rustok-inventory/contracts/evidence/source-delivery-source.json)
claims no readiness. No live baseline before real handlers and current operator recovery.

## Selected current worker contexts and Index replay (2026-11-02; source only)

Host-provider composition now supplies the Auth-owned current-service context port before source
factories. It resolves exact tenant/consumer SecretRef bindings using canonical secrets/current
OAuth authorization and module availability, not event actors, saved grants or invented service
UUIDs. `RUSTOK_WORKER_SERVICE_TOKENS_JSON` and optional
`RUSTOK_WORKER_SERVICE_SECRET_MOUNT_ROOT` are documented in the
[selected Distribution contract](../../crates/modules/rustok-distribution/docs/inventory-index.md).
The canonical Index materializer registers generic `index_replay` work through the existing
ModuleWork lifecycle; only a server role running background workers polls it. There is no host
Inventory SQL/conversion or domain-specific root worker.

### Known Limitations / Pending Implementation

Tests/build/SQL/runtime were not executed. Native source/listener/worker code is authored, not
proof of deployed credentials, PostgreSQL locking, broker ACK/restart or source readiness. Page
failures currently park; automatic backoff/original-job and full operator-client recovery remain
pending. Do not initialize a live baseline/cutover without explicit credential/schema/digest/
worker/backlog/history/recovery preflight. Original job/lease metadata grants no source authority.

## Recovery deadline and revision fence (2026-11-26)

Administrative custom-role provisioning now validates both request-bound and
current persisted delegation under actor, module-policy and ordered role-grant
fences, then uses the same direct role creation path as invitation acceptance.
The target account has no temporary Customer membership; metadata, localized
values and response projection stay inside the transaction. Existing-account
role replacement retains its separate continuity checks. Built-in admin
provisioning still uses its previous request-authority contract. Source
regression unrun; PostgreSQL contention remains unverified.

Custom-role invitation acceptance inserts the account and assigns only the
already-authorized persisted target role inside the consumption transaction.
It does not bootstrap, assign or remove a temporary Customer membership, so
one new membership advances the membership revision once. The shared account
insertion preserves duplicate-email handling; the existing RBAC writer owns
assignment and continuity checks. Missing role or assignment failure rolls back
the account and receipt. Source regression unrun; admin provisioning is a
separate path, and PostgreSQL contention evidence remains pending.

Invite acceptance uses an unlocked ledger lookup only to locate the issuer,
then locks the issuer before the exact invitation and revalidates the digest,
account epoch and revocation under those fences. This avoids the inverse
issuer-delete/FK SET NULL lock order; committed consumption is rejected before
module/RBAC locks, with the unique receipt insert retained as final authority.
SQLite starts with the user write fence. PostgreSQL contention is unverified.

Before invoking the email sender, the host re-reads the active account and
checks the JWT's exact recipient, tenant, user and recovery revision. Reset
also checks its password-hash MAC; already-verified accounts skip verification
mail. Email-change dispatch reads the exact tenant/user/target/digest challenge
and its owner in one statement, reuses the confirmation binding, and never
extends the committed expiry. No account locks are held during SMTP; a change
after the read can still make a link stale. Confirmation remains authoritative.
Source regressions are unrun.

Stored email-change challenges use the account recovery revision in addition
to their existing mailbox and password timestamp binding. Stop old binaries,
apply the platform and Auth migrations, then deploy current readers and
writers; existing pending email-change links must be requested again.
Reset, verification, email change and invitation acceptance recheck expiry
before requesting transaction commit. Durable clock rollback protection and
runtime contention/migration evidence remain open.

## Durable Auth application admission clock (2026-11-26)

Apply the Auth application-clock migration before deploying current host
readers. Selected credential admission and retention paths independently
persist corroborated host/primary time floors; in-domain checks only read
them. A lower DB observation latches the local guard; a lower host sample
refuses admission. Never reset the floors in a clock incident. This is not
complete cross-restart expiry protection or an independent JWT clock fence.

## Witnessed JWT authority clock extension

The independent witness checkpoint now records the last checked authority
DB time. Before deploying, stop all older writers and drain outstanding
leases using reliable external time; an authenticated legacy checkpoint
starts its floor at the first corroborated post-cutover observation.
Do not downgrade, reset or strip the checkpoint. The new checked read
requires a durable witness write when time advances; measure supervisor
and metrics-path contention. The application late-observation boundary
remains incomplete.

## Application late-observation durability

The host opens one additional PostgreSQL clock writer connection to the
application primary after migrations. Reserve pool capacity accordingly.
Verified late observations commit separately from domain writes; a clock
commit failure or cancellation fences the process. SQLite can optionally
use an offline-bound distinct persistent clock file via
`RUSTOK_AUTH_SQLITE_CLOCK_DATABASE_URL`; never point this at the application
file or omit it on a bound database. See the
[clock ADR](../../DECISIONS/2026-11-25-jwt-clock-discontinuity.md) for
provisioning and recovery. No new automatic migration/sidecar creation;
full expiry non-resurrection and runtime performance remain unverified.

### Native candidate diagnostics

`rustok-server native-candidate <port>` binds only `127.0.0.1` on the
explicit nonzero port, regardless of normal HTTP binding settings. Use the
usual host config and a PostgreSQL identity with SELECT on
`public.seaql_migrations`, `public.tenants`, and `public.users`, and disable
auto-migration. The sole route, `GET /health/candidate`, returns a status-only
schema preflight (HTTP 200 or 503). It validates startup config and the
keyring without installing schema, seeding accounts, obtaining signing
authority, or starting application workers. It does not offer business
routes or `/health/ready` and cannot be promoted in place. Do not route
traffic to this listener or use it as a substitute for serving readiness.

The explicit deployment binding is now admitted in the common host extension
composition and captured by the Taxonomy module listener registry. Request and
dispatcher snapshots share the same selected public/read/write instances.
Absent bindings register no listener; inconsistent or duplicate selection fails
closed. A running dispatcher cannot switch its binding, and the worker profile
requires the existing durable transactional Events writer. The owner commands
still do not publish detachment events or populate assignment IDs. Remote Media
namespace authorization, digest admission and coordinated cutover remain pending.
The registration regression is authored, not compiled or executed.

### Social Graph source-route operator

The binary `rustok-social-graph-source-route` is composed at the server
host because it selects the native connector group receipt authority.
Use `cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- --help`.
The same binary name and commands remain; no second module-local CLI.
