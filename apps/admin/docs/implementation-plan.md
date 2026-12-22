# Admin App Implementation Plan

## Current Contract

`apps/admin` is an FFA-compatible Leptos composition host. It owns shell, routing,
host-level operator screens and cross-module composition, while module business UI
belongs in owner packages under `crates/modules/rustok-*/admin`.

The live host structure is:

- `app/` for app wiring, generated module registry and providers;
- `widgets/` for host shell widgets with portable policy in `core.rs`;
- `features/` for host-owned operator features and cross-module composition;
- `entities/` for host-local read models;
- `shared/` for host shared transport, UI and context helpers.

Host-owned features use explicit model/transport boundaries:

- `features/workflow/model.rs` and `features/workflow/transport/`;
- `features/oauth_apps/model.rs` and `features/oauth_apps/transport/`;
- `features/installer/model.rs` and `features/installer/transport/`;
- `features/cache/model.rs` and `features/cache/transport/`;
- `features/dashboard/model.rs` and `features/dashboard/transport/`;
- `features/modules/transport/` for module control-plane transport.

Pages and components call public transport facades only. Raw GraphQL, REST and
native `#[server]` functions stay behind those transport boundaries.

Module-control-plane GraphQL adapters now propagate transport/owner failures
instead of constructing successful-looking registry, installation, tenant, or
marketplace responses from compile-time navigation metadata. This removes a
second state model while preserving the native and GraphQL transport paths.
Native marketplace and registry lifecycle reads consume the host-provided
`SharedModuleMarketplaceCatalog`, whose public list and detail view is
`rustok_api::MarketplaceModule`. The server converts its owner-private
`ModuleMarketplaceEntry` once, reduces registry-principal JSON to display-label
scalars, and gives GraphQL and native the same canonical facts. Admin aliases
the shared DTO family; it does not parse principal JSON, define fallback
lifecycle types, or supply transport-specific defaults. The former direct
registry SQL, workspace/Cargo scanning, catalog synthesis, canonical hashing,
dependency solving, and build planning have been deleted from the admin host.
Registry publish-status and generic governance mutation responses likewise use
the strict shared `rustok_api::RegistryPublishStatus` and
`RegistryMutationResult` types. The native adapter consumes the complete
owner-issued validation-stage contract directly, without a local status model,
defaulted execution-policy fields, or a response-schema fallback.
Lifecycle events also carry the canonical typed
`RegistryAutomatedCheckLifecycle` collection. The GraphQL selection includes
`automatedChecks`, and the detail panel displays the newest owner-issued check
set with its optional detail rather than parsing raw event JSON or creating a
local empty result.
The module operator surface also consumes per-registry freshness through the
same owner catalog facade. Both native and GraphQL paths require
`modules.manage`; the UI renders logical registry identity, status, last
success, and consecutive failures without learning endpoint or remote error
details.

Effective module availability is an owner decision, not a host calculation
over tenant rows. Navigation and direct-route guards need only enabled module
slugs. The native `module_navigation_slugs_native` endpoint requires an
authenticated tenant, uses the host-composed active policy reader, and returns
only its enabled slugs. Both GraphQL admin clients use `moduleNavigation`
without needing module-operator permissions. The query pages the owner
projection with the standard pagination contract. Clients publish the complete
list only after all pages match one tenant-specific fingerprint of the
actual enabled slugs. If eligibility changes mid-read, the shell reports
unavailability and can retry instead of inferring that omitted modules are disabled. Module administration keeps its own
permissions, and lifecycle commands refresh the owner decision rather than
optimistically mutating an enabled set. Core identity does not override
channel, maintenance, or other owner availability decisions.

The shell consumes module-owned page descriptors and the `nav_item` slot
from the generated registry. Both follow the current effective module policy;
changing a tenant toggle does not require rebuilding the host. Adding a new
native UI package does require composing it into the build. The Email owner package now registers its settings page. MCP remains a direct
host-mounted capability route rather than a tenant module declaration. Auth
keeps route mounts in the host, but owns the account and identity links and
labels through its manifest. The shell renders them from the enabled policy.

Installed static-module reads use `rustok_api::StaticInstalledModuleView`. The
server injects `SharedStaticInstalledModuleReader` into the host runtime;
GraphQL maps the same projection and the Admin entity aliases it. Native Admin
does not decode the active manifest or expose source-control and filesystem
locators.

Static tenant-lifecycle views use the host-composed
`SharedStaticModuleLifecycleReader`. Native Admin receives the same
active-composition-aware owner projections as GraphQL and never deserializes
manifest defaults to rebuild lifecycle state.

The full static module registry uses
`rustok_api::StaticModuleRegistryView` through
`SharedStaticModuleRegistryReader`. The server resolves one active composition
and applies catalog metadata, effective policy, lifecycle revisions, and the
host-provided locale before either GraphQL or native Admin consumes the view.
The Admin entity aliases that DTO; it does not generate manifest metadata,
rebuild lifecycle/policy state, omit UI flags, or invent defaults.

Static composition install, uninstall, and upgrade use GraphQL only. The host
reads the owner-issued composition revision, passes it as a required optimistic
precondition with a fresh UUID idempotency key, and relies on authenticated
server context for tenant, actor, and permission. It has no local manifest,
hash, build-plan, retry, or fallback implementation; terminal owner receipt
replay returns the original build after a later composition change.

Static lifecycle enablement uses the same GraphQL-only ownership boundary. The
host sends a fresh UUID idempotency key but never supplies tenant, actor,
permission, correlation, or `requested_by` text; the server derives those facts
from authentication and the owner journals exact replay, including an explicit
no-op intent. Static lifecycle revision CAS across enablement and settings is
still unfinished and must not be represented as composition-revision parity.
Post-hook retry and compensation use the same typed GraphQL boundary with a
fresh UUID idempotency key per user action; the host does not provide actor
display text or lifecycle correlation.

## Active Work

- Keep host FFA guardrails current in `scripts/verify/verify-frontend-host-ffa-contract.mjs`.
- Keep `apps/admin/docs/README.md` synchronized with host-owned feature boundaries.
- Keep module-owned UI out of `apps/admin/src/features/`, except host composition and
  platform operator surfaces.
- Keep GraphQL and native `#[server]` paths in parallel where a surface is
  public/headless-capable.
- Keep locale propagation host-owned; module UI receives effective locale from
  host context and must not add local cookie/header/query fallback chains.
- Keep module-control-plane native reads behind owner services and the
  host-composed marketplace catalog, static-installed-module, and
  static-module-registry handles.
- Continue the owner-by-owner
  [Richtext cutover](../../../docs/modules/rich-text-implementation-plan.md).
  Blog now mounts the shared sandboxed editor during hydration and selects
  native `#[server]` for SSR/hydrate with parallel GraphQL for CSR/headless use.
  Remaining owners must reuse that capability and must not retry failed
  mutations through another protocol.

## Open Improvement Areas

- The opt-in embedded hydration bootstrap now has a live PostgreSQL browser
  check for guest SSR DOM reuse, the existing CSP nonce, native Auth,
  generated record operations and policy disable/recovery. The initial
  protected document deliberately deferred owner content while the browser
  verified the session. The registered protected owner route now prepares
  authenticated SSR data without serializing credentials or granting stale
  client authority; release promotion still requires mounted acceptance. The Auth-owned
  document binding now compares a fresh independently restored projection with
  the server's non-secret per-document marker and retires the local admission
  on a generation or projection mismatch. The selected embedded mounted
  document now consumes a tenant-bound cookie only for eligible navigation
  and reuses canonical native HTTP admission before exposing the
  request-scoped snapshot/runtime to SSR. The authenticated marker is
  emitted only from an exact matching projection. The entire document is
  buffered and the same scope revalidated before release. Protected
  owner content was initially deferred. The shared native read scope now
  wraps the generated record/list/settings and host navigation reads,
  restoring and revalidating the originally admitted request for
  asynchronously spawned resources. Mounted protected SSR owner content,
  owner policy/revision freshness and protected-data handoff acceptance
  remain. The embedded browser now consumes the comparison marker via
  the same canonical Auth owner, admitting only one settled generation and
  retiring it on mismatch or subsequent invalidation. Mounted PostgreSQL
  and Chromium acceptance passed with one independent cookie restore,
  real same-actor session replacement during bootstrap, subsequent new
  document admission and sign-out retirement; guest hydration and native
  generated-owner operations remain green. The owner-policy comparison now
  uses the exact uncached Modules decision and durable continuity, bound to
  the tenant and document nonce; the independently restored browser reads
  this through the native direct-session endpoint (once for deferred
  shells; before and after the protected data comparison for the selected route). Any mismatch or
  unavailable response retires the handoff while fresh interactive owner
  reads remain independent. The generated native list/detail comparison
  contract now binds the trusted document scope, complete typed request
  and exact ordered owner response; an independently admitted native read
  must match the initial marker and canonical serialized value. Actual
  mounted protected SSR uses an explicit declared owner child URL (no
  query string in this first profile), a pre-read under the original
  native scope and one-shot policy/read seeds in the normal App. The
  browser brackets its independently authorized read with Modules
  comparison after Auth restore, discards mismatched HTML and serialized
  data, or genuinely hydrates the original protected view. Other routes
  remain deferred. The opt-in protected records profile passed two
  consecutive unmodified Chromium runs on PostgreSQL 18.7 after fresh
  owner generation. The actual SSR node survives hydration; tampered
  data, replaced session, policy ABA/unavailability and changed owner
  revision retire the old HTML and fall back to fresh native reads.
  One prior replacement-session fresh read failed to load; it did not
  recur in the following diagnostic and two unmodified runs. Continue
  investigating reproducibility separately. The optional two-process real
  PostgreSQL profile also passed SSR GET and native BFF refresh lost-response
  retries across replicas, retaining the exact committed cookie and new
  document markers, followed by the full Chromium matrix. The explicit
  release packer produced a 34 MiB optimized WASM and fingerprinted JS/WASM
  directory. The optimized native server compiled; its production startup
  correctly refused the local browser-smoke database. The same release
  client bundle passed 1/1 Chromium on two real debug native replicas with
  PostgreSQL 18.7, verifying immutable/ETag/304 and unknown fingerprint 404
  alongside the complete protected records matrix. This is packaged-client
  acceptance, not a production runtime rehearsal. Mixed-version rollouts,
  browser-process failover and late cookies remain separate.
  Keep the scriptless standalone and CSR paths independently available.

- Complete standalone SSR delivery of native Search document execution and
  remaining script-dependent shell/account controls (excluding the native
  account disclosure, standalone sign-out and desktop interface preferences),
  with owner permission,
  tenant and real browser verification. The header currently links to the Search
  workspace rather than advertising unavailable interactive autocomplete.

- Add route-level and action-level permission checks where a host screen still
  relies only on backend rejection.
- Add UX flow metrics for critical admin actions, failures and latency.
- Propagate correlation ids through host transport helpers where backend surfaces
  expose them.
- Expand focused component and contract tests for host operator features.
- Keep Leptos admin and Next admin behavior aligned for loading, empty, error and
  permission-gated states.
- Prove richtext frame CSP, host-provided i18n/locale, accessibility,
  save/reload, and server-rendered read parity without weakening the parent
  `style-src-attr 'none'` policy.

## Verification

For host FFA changes, run:

```powershell
cargo fmt --manifest-path apps\admin\Cargo.toml --check
cargo check --manifest-path apps\admin\Cargo.toml --lib -j 1
node scripts\verify\verify-frontend-host-ffa-contract.mjs
node scripts\verify\verify-module-control-plane-write-path.mjs
node scripts\verify\verify-workflow-admin-boundary.mjs
git diff --check
```

When touching module-owned packages mounted by this host, also run the relevant
module verifier and `cargo xtask module validate <slug>`.
