# Documentation `apps/admin`

> **MANDATORY FOR AI AGENTS — Read these guides BEFORE any code changes:**
>
> **Module UI Package Guides (for `crates/modules/rustok-*/admin` packages):**
> - [Architecture Guide](../../../docs/UI/module-package-architecture.md) — explains **FFA** (Fluid Frontend Architecture), `core/transport/ui` split, dual-path model
> - [Implementation Guide](../../../docs/UI/module-package-implementation.md) — **internal libraries** (`leptos-ui`, `leptos-ui-routing`, `rustok-graphql`, etc.), **i18n rules**, file structure, forbidden patterns
> - [Verification Guide](../../../docs/UI/module-package-verification.md) — verification commands, common errors
>
> **FSD Architecture:** This host follows **Feature-Sliced Design** layers: `app`, `widgets`, `features`, `entities`, `shared`. Module business UI must NOT be placed in `apps/admin/src/` — it belongs in owner module packages.
>
> **IMPORTANT RULES:**
> - **DO NOT write custom UI components** — check [Rust UI Component Catalog](../../../docs/UI/rust-ui-component-catalog.md) first
> - **DO NOT invent custom i18n** — use `rustok-ui-i18n` for module UI packages (see Implementation Guide)
> - **DO NOT remove GraphQL** when adding `#[server]` — both must coexist
> - **DO NOT write Leptos code in `core.rs`** — CI will reject it

Local documentation for the Leptos admin host application. This file captures only the live host-level contract; detailed plans, UI catalogs, and rollout notes are kept in separate documents.

## Optional native UI composition

The AI admin package is optional and selected by `ui-ai`. SSR and hydration
forward only weak dependency features; Blog's draft integration also uses
a weak edge. The manifest-driven registry already respects declared
`ui-*` flags. The shared native planner and release feature tool select
`ui-ai` only for Admin with AI membership, while embedded server SSR
forwards it from `mod-ai`. This is UI isolation, not AI lifecycle admission
or proof of a physically Core-only binary.

Order and Commerce use separate `ui-order` and `ui-commerce` features, with
weak forwarding for SSR and hydration. The shared feature planner selects
each only for the matching Admin owner in the reviewed manifest. The embedded
server forwards the same flags from `mod-order` and `mod-commerce` without
selecting the Admin host itself. The Admin generator omits the corresponding
routes, navigation and registrations when not compiled. Developer defaults,
Trunk and cargo-leptos still include both packages. This does not change
Next.js surfaces or native lifecycle admission.

SEO follows the same pattern through `ui-seo`, selected by the manifest
planner and weakly forwarded by `mod-seo`. Admin-only SSR no longer
activates the SEO server and its Content runtime dependency through the
render mode. The historical migration contribution is separate and remains
available; the standalone default profiles still include SEO.

## Purpose

`apps/admin` is the host/composition root for the RusToK administrative interface. The preferred product runtime for Leptos admin is SSR/hydrate in monolith deployment, with standalone CSR preserved as a debug/compatibility profile. The application:

- mounts host-owned screens and module-owned admin surfaces;
- holds a unified shell, navigation, RBAC-aware routing, and search entrypoint;
- uses `apps/server` as the backend surface for GraphQL, Leptos `#[server]`, and related runtime APIs.

The currently shipped embedded `/admin` host is a CSR/WASM document,
not the target SSR/hydrate monolith: the server's Admin router serves the
bundled index document, the native release planner selects `csr`, and the
CSR browser entry calls `mount_to_body`. The standalone SSR document deliberately
omits `HydrationScripts` and uses the GraphQL transport for its native forms.
The presence of the `hydrate` Cargo feature or mounted `/api/fn/*` handlers
alone does not establish a hydrated document. Keep these observed profiles
distinct from the accepted SSR/hydrate target in the
[SSR-first ADR](../../../DECISIONS/2026-04-24-ssr-first-leptos-hosts-with-headless-parity.md).

The explicit `embed-admin-hydrate` server feature is a bounded integration
profile, not the default release. It renders the real guest login document
under `/admin`, passes the already-issued server CSP nonce to Leptos, and
loads the library's separate `hydrate` entrypoint. Guest form controls stay
inert until the existing DOM is bound. The exact declared opt-in records child route can render
protected owner data, hidden and inert until independent Auth, policy and
owner-read comparison. Other document routes retain a non-secret deferred
shell. No SSR session snapshot or credential is serialized. In the explicit
hydration release profile the server loads a fingerprinted JS/WASM/snippet
package embedded with the server, and rejects a missing or malformed
bundle rather than emitting inert HTML with a mismatched loader. The fixed
unversioned fixture is debug-only. Mounted release verification remains
separate from the proven debug profile; the shipped default remains CSR.

`apps/admin` must not become the owner of module business logic. If a module provides its own admin UI, that surface remains alongside the module and is connected via a manifest-driven contract.

Unknown host routes and missing module registrations render their localized
not-found views with HTTP 404 in SSR. A known disabled module remains a distinct
availability decision; this does not change owner authorization or browser-only routing.

The module route provides the tenant's effective module slugs via
`UiEnabledModules`. Module pages use the same host policy result to mount
optional panels. Each owner authorizes its own requests independently.

FFA classification: `apps/admin` is an `FFA-compatible composition host`, not a module-owned UI package. Its FFA responsibility is to maintain shell/routing/context composition and not move module-specific workflows from owner packages into the host.

The first host-level FFA slice has already been applied to app shell navigation: a portable sidebar policy
lives in `src/widgets/app_shell/core.rs` without Leptos dependencies, while `sidebar.rs` remains
a Leptos render/bind adapter. This split is enforced by a quick verifier
`npm run verify:frontend:host-ffa-contract`.

Host-shell messages use Fluent catalogs through the framework-neutral `rustok-ui-i18n` owner.
`app/providers/locale.rs` is only a Leptos lifecycle adapter for the effective locale signal and
explicit operator selection persistence; it does not parse catalogs or define fallback semantics.
Standalone SSR renders the selected locale and theme on the document root and
uses the same locale for host transport requests. Locale, theme and desktop
sidebar visibility are independent, allowlisted presentation cookies; a native
same-origin POST changes only one cookie and redirects to the current local
document address, preserving its query. The preference endpoint neither
consumes nor updates Auth credentials. The existing host cookie security
middleware enforces Secure where required. No inline styles or scripts are
needed; embedded hydration and CSR retain their existing browser storage.
Mobile navigation uses a native checkbox, independent of the desktop preference.
The same sidebar and its module/permission filters are available below the desktop
breakpoint, including in scriptless documents. The panel is bounded and scrollable.
Mounted browser verification remains pending.

Workflow exposes its operator journal at `/modules/workflow?workflow_id=<uuid>`.
The `ui-automation` feature contributes `/modules/automation`, the scenario editor
and its `templates` child page. Both modules must be enabled for authoring.
Each owner package provides the screen and transport. Mutations need a
hydrated or CSR client. These paths are logical. In a rendered link,
`leptos_ui_routing::mounted_href` adds the host mount, e.g.
`/admin/modules/workflow?workflow_id=<uuid>` in the embedded host.

The CSR document uses the shared 32×32 RusToK logo as its browser icon.
Trunk resolves the icon against the public URL. The embedded scaffold fixture
stages the same file below `/admin/`.

The host-owned `/modules` control plane also receives only a narrow database snapshot from
`HostRuntimeContext`; `apps/admin` has no host-framework dependency.
Its update workspace displays every active transition and any distinct transition
selected by URL. Failed transition and retention reads are shown to the operator,
and queued composition changes refresh the owner-issued installed-module projection.
Module availability distinguishes an unresolved or failed policy read from a
successful empty decision; a read failure is not reported as a disabled module.
The module guard and module-owned admin route offer a localized retry of the
owner policy read without exposing the raw transport error as an availability
decision. The serialized resource also contains only a fixed failure message,
never a raw transport payload. Leptos `Resource` retains its previous value while a new fetch is
pending, so availability accepts only results stamped with the current ready
client-auth scope generation and refresh generation. The resource result does
not serialize credentials. Rust, hydration, and scope-switch runtime tests are
still required to verify this path; server authorization remains authoritative.
Generated and raw settings forms share `rustok-settings` parsing with the
server. They retain JSON i64/u64 integers, reject overflow in nested documents,
and display integral floats such as `1.0` in integer fields. Unchanged fields
keep their original number representation. Floating-point decimals still use
`serde_json`'s number representation.
Top-level numeric controls retain incomplete input as text so it is rejected on
save instead of being silently sanitized by the browser to an empty field.
Structured nested numeric values, including numeric options and untyped numbers,
are displayed read-only with instructions to edit them in the field's raw JSON
textarea. This avoids showing an unaccepted numeric draft while saving the old
value. Restoring structured numeric input requires tracking invalid drafts through
nested editor lifecycles and blocking the parent save. A failed tenant-module read or an ambiguous 100-entry bounded
projection prevents the management page from loading; it is not treated as a
missing override. Settings editing is disabled for malformed snapshots or values
the generated form cannot represent. Generated-form saves merge only changed
fields into the original object and use that snapshot's revision, preserving
unknown fields for the owner to validate rather than silently deleting them.
Unrelated reactive updates do not reset settings drafts; if the same module's
snapshot or schema changes while a draft is dirty, the editor retains the draft,
blocks save and offers an explicit discard-and-reload action. A late settings
response does not overwrite another module's editor or roll back a newer local
revision. Module-detail requests are fenced by request sequence, selected slug,
and auth-scope generation; the page and editor also reject stale auth-scope
results. Dirty drafts survive switching modules or closing and reopening the
panel while this page remains mounted. They stay in memory only, are bound to
their original snapshot/schema, and do not survive navigation away, reload or
an auth-scope change. A late successful response clears a cached draft only if
it is exactly the submitted draft and has not been superseded. The owner rejects
unknown settings, so old incompatible data can still require
repair. Raw JSON parsing is not an arbitrary-precision guarantee. Rust,
SSR/hydration, auth-scope switch and browser tests for this path must be run with
the Rust toolchain.

The host-owned OAuth apps feature follows the same boundary: DTOs live in
`src/features/oauth_apps/model.rs`, list transport is selected through
`src/features/oauth_apps/transport/mod.rs`, GraphQL mutations stay behind
`transport/graphql_adapter.rs`, and the removed `src/features/oauth_apps/api.rs` facade must not be
restored.

The host-owned installer feature is a thin REST wizard over the server installer API. Installer DTOs
live in `src/features/installer/model.rs`, HTTP request code lives only in
`src/features/installer/transport/mod.rs`, and the page calls that transport facade instead of
holding raw REST wiring. The removed `src/features/installer/api.rs` facade must not be restored.
The wizard includes one instance-root field. The server normalizes and binds it;
production ignores unrestricted client placement and requires the host-selected
`RUSTOK_INSTANCE_ROOT`. The status DTO consumes the server's latest job ID and
state, restores protected job polling after the operator re-enters the setup token,
and treats `recovery_required` (including unknown future job states) as unresolved:
Apply stays disabled. Recovery-required jobs also attempt receipt retrieval so a
remote target's explicit conflict is shown instead of an empty receipt list.

The host-owned cache health operator page keeps its read model in
`src/features/cache/model.rs` and selects native or GraphQL transport only through
`src/features/cache/transport/`. The page renders the transport result and does not own a raw
GraphQL request or server-function call.

Dashboard reads and header search respect the host-selected transport (GraphQL for standalone SSR, native for the embedded server). Dashboard resource payloads are scoped to the current verified Auth generation and redact upstream failure text. Interactive header search is mounted only when its registered module page is enabled and the verified operator has the owner's effective settings:read permission; standalone scriptless SSR exposes a link to the Search workspace instead of a nonfunctional autocomplete control. In interactive profiles, selection rechecks module availability and uses the target owner's typed UUID selector (product, blog post, page, forum category/topic), otherwise it opens the search playground with the encoded query. Header search invalidates on every edit/close and accepts results only for the current request, raw query and verified scope; retired owners and late replies cannot publish stale suggestions. Each rendered result action carries the response generation, Auth scope and original query and checks them again before navigation. Result rows are buttons rather than independent links so a retired action cannot bypass the check through default link navigation. Module navigation validates a complete page with the canonical slug grammar before adding it to the accumulated snapshot. Mounted browser verification remains pending.

Query-only navigation and Admin route sanitization use the shared Leptos URL builder,
preserving the existing mount path and fragment when selectors are replaced or removed.

The host-owned dashboard keeps its read DTOs, GraphQL selected path, SQL snapshots and native
server functions in `src/features/dashboard/`. Its page owns only host composition and rendering.
The native read endpoints require `analytics:read` for statistics and `users:list`
for recent activity, using the effective permissions of the authenticated tenant.
They reject missing runtime context and redact database failures. The Leptos dashboard renders
unavailable reads separately from successful zero or empty results. Native retry links reload the
current document even in the standalone SSR profile without hydration. Recent activity
is ordered by creation timestamp and immutable user ID, both descending, as in GraphQL.

The host-owned email settings page keeps its settings DTOs and selected read/write transport in
`src/features/email/`; its page component owns form state only and does not issue raw GraphQL or
call a native adapter directly.

## Boundaries of Responsibility

`apps/admin` is responsible for:

- host routing, layout, navigation shell, and global UI capabilities;
- wiring module-owned admin pages through the generated registry;
- cross-module composition via separate host adapters and public owner contracts; `SearchAdminComposition` connects product-owned catalog option transport with search-owned UI props, passes `UiRouteContext.locale` and considers tenant module enablement without moving domain logic into the host; the composition waits for the catalog metadata resource before mounting Search and exposes optional metadata failures without disabling manual filters;
- host-level locale propagation, auth/session UX, and permission-gated navigation;
- integration of host-owned operator scenarios that do not belong to a specific module.

`apps/admin` is not responsible for:

- moving module-specific CRUD and domain workflows into host code;
- its own locale negotiation chain inside module-owned packages;
- replacing the GraphQL transport just because a Leptos `#[server]` path exists.

## Runtime contract

GraphQL endpoint selection is shared with module UI adapters via
[`rustok-graphql`](../../../crates/ui/rustok-graphql/README.md); the host does
not implement a separate environment or URL normalization policy.

- `apps/admin` supports three distinct runtime profiles that must not be mixed:
  `csr` for standalone Trunk/WASM, `hydrate` for the client half of SSR, and `ssr` for the server-side
  half/monolith.
- The preferred product path for Leptos admin is `ssr` + `hydrate` over `apps/server` as a same-origin backend. In this profile, native `#[server]` transport is the preferred internal data-layer.
- In the `csr` profile, the base transport must not require Leptos `#[server]`: GraphQL, auth, and REST go
  directly to `apps/server` via `/api/graphql`, `/api/auth/*`, and module-owned REST endpoints. Local
  `trunk serve` must proxy `/api/*` to `http://localhost:5150/api/*`. This profile is needed for debug/compatibility, not as a production default.
- In the `hydrate`/`ssr` and monolith profile, native `#[server]` endpoints `/api/fn/*` are considered available
  on the same backend origin and can be the preferred path for surfaces that need server-side runtime.
- If a surface supports a dual-path model, the GraphQL/REST selected path must actually work in `csr`;
  `#[server]` cannot be the only critical transport for standalone debug.
- Every profile provides the Content Security Policy nonce of its document to module surfaces as
  `rustok_ui_core::UiCspNonce`. The `ssr` host takes it from the request (`request_csp_nonce`). The
  `csr` and `hydrate` builds have no request and read the `nonce` property of a script of their own
  document (`document_csp_nonce` in `src/main.rs`); `apps/server` writes its nonce on the trusted
  tags of the embedded `index.html`. A document served without a nonce provides nothing.
- GraphQL and the native Leptos `#[server]` path must coexist in parallel; `#[server]` does not replace `/api/graphql`.
- The reason for the split: monolith admin benefits from same-origin SSR/hydrate, server-side auth/session/policy, and a short Rust path via `#[server]`, but headless and standalone debug require a live GraphQL/REST fallback.
- The current data-layer for admin supports a dual-path model: the host selects native `#[server]` or GraphQL/REST by build/runtime profile, when that is provided for by the specific surface.
- `rustok-pricing/admin` is now one of these dual-path surfaces: the pricing package
  by default uses the native `#[server]` pricing runtime, leaving GraphQL
  fallback, and shows operator-side effective price context for
  `currency + optional region_id + optional price_list_id + optional quantity`,
  including a pricing-owned selector for active price lists, and also performs base-price
  variant updates via module-owned server-function transport.
- `apps/admin` is not considered a CSR-first host. CSR remains a mandatory standalone debug profile, but the architectural target for Leptos admin is an SSR-first host with headless GraphQL/REST parity.
- WebSocket transport `/api/graphql/ws` remains an active path for live update scenarios. In the Leptos module workspace, build progress is a refresh hint coalesced into the next polling tick, not an authoritative snapshot: the scoped owner reads still run every five seconds while active and every thirty seconds while idle. One mounted scope owns one socket; cleanup detaches handlers and closes it. Missing acknowledgement is bounded by three polling ticks, transient failure retries at most every thirty seconds, and operation error/completion stops reconnects for the current mount. The exact subscription ID and current Auth/tenant scope must match before a hint can trigger a read. Mounted browser lifecycle verification remains pending.
- Build/release native and GraphQL reads deserialize the same browser-safe
  `rustok-api` snapshots. The admin does not define a parallel build/release
  DTO or map owner persistence models.
- Host-owned `/install` is a Leptos wizard layer for the hybrid installer.
  It does not contain its own bootstrap logic: the screen collects an `InstallPlan`,
  calls `/api/install/preflight`, invokes `/api/install/apply`, polls
  `/api/install/jobs/{job_id}`, and shows persisted receipts from
  `/api/install/sessions/{session_id}/receipts`. The web layer works as a thin
  facade over `apps/server` and `rustok-installer`; full typed CLI install commands
  follow the shared executor-port extraction. This route is accessible before
  normal admin-auth, because the first install may not yet have a created
  superadmin; mutating install requests are protected by a setup-token guard on
  `/api/install/*`. The wizard does not prefill a sample admin password and admin
  PostgreSQL URL by default: production-like secret values must come
  via secret refs, and database creation is an explicit opt-in with a mandatory
  `pg_admin_url`. Fresh setup suggests Demo + Content with import selected;
  the installation still requires an admitted build review and plan preflight.
  The checkbox belongs to build/module selection, stays independent of presets,
  and resets to off on entering Production. A changed checkbox invalidates
  preflight; applying a stale plan is refused.
- The Marketplace tab contains a separate tenant artifact admission workspace:
  select a non-yanked Optional registry release, review exact manifest/payload
  and dependency identities, approved capability names and trust/capability/grant
  revisions, then explicitly confirm. Shared `rustok-api` REST DTOs flow through
  native SSR/hydrate server functions (fixed backend routes, bearer/tenant
  context, no redirect) or standalone CSR bearer REST (no cookies, cache or
  redirects). The mounted scope invalidates previous-auth results. Confirmation
  shares the workspace write lock and triggers owner reconciliation. Unknown
  outcomes and pending permission registration retain the exact digest/UUID for
  manual retry during the same scope; navigating tabs preserves the review.
  No persistent retry journal or automatic retry is introduced. A receipt
  does not change platform composition, activate a module or grant a role.
- The Marketplace installation inventory is a bounded owner projection of retained
  tenant-owned installations and active inherited Optional platform installations.
  Inherited rows expose only tenant intent operations. Both exact installation and
  tenant-intent CAS revisions are shown and reviewed separately; tenant-owned
  controls include governed activation, deactivation, inactive uninstall and direct
  predecessor rollback with exact reviewed target and grant revision. Held active
  predecessors are not offered for uninstall. Each confirmation uses the original
  ready credential scope, read generation and workspace write gate; an uncertain
  response retains the exact action/UUID and never silently resends a new command.
  Activation, rollback and finalization use the same host-authorized GraphQL
  boundary in CSR, hydrate and SSR; the old unguarded native rollback/finalize
  server functions are removed. An owner receipt is not observed rollout.
- For `module-system` purposes, `/modules` exposes native install, removal and upgrade candidate preparation with progress feedback. Queueing or successful compilation does not prove deployment; verified release admission and observed rollout are separate owner operations.
- Host-owned `/modules` governance UI does not hold local policy heuristics: `registryLifecycle` remains a summary/read-model, but actor-agnostic `governanceActions` there are now limited to release-management hints (`owner-transfer`, `yank`), and the authoritative request-level contract for interactive governance is read by a separate bearer-auth fetch to `GET /v2/catalog/publish/{request_id}`; `reason` / `reason_code` and request-level availability are taken only from this status. Reject, request-changes, hold and resume require a matching positive reviewed status revision and send it unchanged with an explicit idempotency key; same-scope, same-command retries retain the key, and rejection confirmation is bound to the exact revision and input. Mismatched/uncertain review receipts trigger an owner refresh, and stale auth/tenant replies are not published. Validation uses the same exact scoped status and receipt checks, submits the reviewed revision and explicit retry intent with its retained UUID, and exposes retry only when the owner permits it. Approval also forwards the exact owner-reviewed revision, displayed effective publisher identity and retained UUID with required override fields only, and checks scoped receipt identity. Only an independent platform reviewer is offered approval. Release yank/unyank and owner transfer likewise submit the reviewed lifecycle revision with their exact retained UUID, bind destructive confirmation to revision and payload, and verify outcome identity under the original credential scope.
- `/modules` reads the typed registry audit payload only: `stage_key`, nested `owner_transition`, structured principal objects, and the current lifecycle/event read-side fields.
- For `apps/admin` this is considered the final repo-side contract: no new client-owned lifecycle is needed here going forward, only targeted verification mapping and periodic reconciliation of `/modules` UX with the server-driven policy surface.
- The mounted Leptos module workspace serializes toggle, settings, recovery and composition callbacks before dispatch and keeps writes blocked through owner reconciliation. Every mutation checks the original ready Auth generation and credentials before dispatch and publication. Failed registry/tenant reconciliation blocks further writes; a failed active-build read cannot admit platform commands. Registry and tenant projections must agree on shared lifecycle revisions and reach the floor of acknowledged writes before they can replace the previous observation. A removed acknowledged module requires confirmed installed composition. Build and recovery reads distinguish unavailable from empty; recovery plans are loaded on entry and refreshed while idle as well as during active builds. An unconfirmed response is not proof of rollback: reread owner state, never silently resend with a new key. Recovery retries within the same mount reuse their exact operation/action, revision and UUID; same-input toggle/settings/install/uninstall/upgrade retries also retain their UUID until a confirmed receipt; owner-denied plans remain disabled. No persistent replay journal or automatic retry is introduced.
- Toggle/install/uninstall/upgrade module composition must not have a local SSR SQL lifecycle duplicate: the host uses canonical server GraphQL/control-plane entrypoints. Install, uninstall, and upgrade first read the owner-issued composition revision, forward that positive revision with a fresh UUID idempotency key, and never supply tenant or actor identity. The owner verifies the serving revision and hash, then atomically commits the candidate build and durable receipt without changing the serving composition; an exact retry returns the original build. Both the upgrade acknowledgement and candidate progress distinguish queueing/compilation from serving activation. The host neither computes the composition digest nor parses the distinct build execution identity.
- For module toggle, `apps/admin` maintains a GraphQL-only entrypoint contract (without a native fallback toggle path): each submission carries a fresh UUID idempotency key, while the authenticated server derives tenant, actor, and permission. Error taxonomy, dependency/core checks, correlation, and journal semantics (`module_operations`) are defined by the server lifecycle service, not by local Leptos logic. The Leptos SSR adapter and UI must propagate `BAD_USER_INPUT`/`IDEMPOTENCY_CONFLICT`/`MODULE_HOOK_FAILED`/`INTERNAL_ERROR`, `correlation_id`, `requested_by`, `status`, `retryable_issue`, and related recovery fields without client-side remap.
- Transition commands are owned by the mounted module workspace, not individual cards. Finalization and rollback both forward the reviewed owner checkpoint revision; rollback additionally requires an explicit nonempty reason. The workspace excludes concurrent writes, rejects stale checkpoint callbacks and fences reads and receipts by current Auth scope and selection. After success or uncertain failure it rereads transitions, holds and module state. Same-input manual retries retain the original UUID within the mount; a changed checkpoint revision or rollback reason is a different command. No automatic replay, persisted client journal or status-only recovery is introduced. Rollback still delegates predecessor validation to the owner.
- Module-control-plane GraphQL reads fail closed on transport or owner errors.
  The admin host does not synthesize registry, installation, tenant intent, or
  marketplace facts from its generated navigation registry. Native marketplace
  and registry lifecycle reads use the host-provided catalog whose public view is
  `rustok_api::MarketplaceModule`. The server maps its owner-private
  `ModuleMarketplaceEntry` once, reduces governance principals to display labels,
  and supplies the same canonical data to GraphQL and native Admin. The Admin
  entity aliases the shared DTOs rather than decoding raw principal JSON or
  defining local marketplace and lifecycle models. The admin host contains no
  direct registry SQL,
  workspace/Cargo scanner, catalog hashing, dependency solving, or build
  planning path.
- Automated validation evidence is selected as typed `automatedChecks` from the
  same lifecycle event contract. The detail panel renders the newest
  owner-issued check set, including an optional owner-supplied explanation; it
  neither parses raw governance-event JSON nor substitutes an empty placeholder
  when validation evidence exists.
- Marketplace filter changes and background module refreshes share one catalog publisher. Only the latest request for the current ready Auth generation, tenant and applied filters may publish results or clear its loading state. Periodic polling does not supersede an in-flight catalog read, but explicit reconciliation after a lifecycle operation does. Orchestration responses recheck their request and auth scope after every await; failed composition-revision reads invalidate the revision rather than retaining an old write precondition. Periodic polling does not supersede an in-flight orchestration read.
- The Marketplace tab renders owner-projected freshness for each configured
  federated registry. Its native and GraphQL transports require
  `modules.manage` and expose only logical registry ID, typed status, last
  success, and consecutive failures; aggregate readiness and registry endpoint
  topology are not used as the detail contract.

## Local debug launch

For local debugging without Docker, use `localhost` instead of `127.0.0.1`: on Windows, a loopback via `127.0.0.1`
may accept a TCP connection but not return an HTTP response. Working profile:

```powershell
# backend already listens on http://localhost:5150
$env:RUSTOK_MODULES_MANIFEST = (Resolve-Path ..\..\modules.local.toml)
$env:PATH="$env:USERPROFILE\.rustok\tools\trunk;$env:PATH"
trunk serve --address ::1 --port 3001
```

For this profile, the backend starts with `modules.local.toml`, where embedded admin/storefront are disabled. The root
`modules.toml` describes monolith/release composition and requires `embed-admin`; in the current Windows debug environment
the SSR build of embedded `apps/admin` crashes due to memory (`rustc-LLVM ERROR: out of memory`), so local debug
splits the backend and the external Trunk host.

`apps/admin` in standalone debug runs as a CSR host, so Trunk must build the binary artifact
`rustok-admin`, not the library artifact `rustok_admin`. This is specified in `index.html` via
`data-target-name="rustok-admin"`: the binary runs `main()` and mounts the shell in `body`.
The Trunk entry uses `data-no-demangle` to keep the debug WASM's Rust symbol
names compact. In a build with the generated module, Chromium rejected the
demangled asset at its 1 GiB module limit and compiled the compact asset.

Tailwind CSS for this debug profile is built by the Trunk post-build hook `scripts\tailwind-build.cmd`.
The hook writes `output.css` to `TRUNK_STAGING_DIR`, so CSS survives the `dist` cleanup inside the Trunk pipeline.
The same post-build phase copies the immutable `@rustok/richtext` frame and its
browser adapter into `dist/richtext/frame/`. The frame is served by the Leptos
static fallback at `/richtext/frame` with the dedicated sandbox CSP and
`SAMEORIGIN` headers. Bootstrap HTML and the adapter are `no-store`; hashed
assets are immutable. A module-owned Leptos form mounts
`mountLeptosRichTextFrame` from a browser-only hydration `Effect`, synchronizes
controlled document changes, and disposes the handle from `on_cleanup`. SSR
only emits iframe markup; no Rust editor implementation or second toolbar is
introduced.
Locally, the command can be run separately just for a quick CSS check:

```powershell
npm.cmd install
npm.cmd run tw:build
```

`apps/admin/input.css` uses Tailwind v4 `@import "tailwindcss"` and explicit `@source` entries. `tailwind.config.js`
must include `apps/admin/src`, shared Leptos UI crates and module-owned admin UI packages
`crates/modules/**/admin/src/**/*.rs`. If `dist/output.css` is missing or the source globs do not cover module UI packages,
the shell will load partially or without styles. This does not change the production target: the architectural path for Leptos admin remains
SSR/hydrate over `apps/server`, and CSR is needed for standalone debug and testing module-owned UI packages.

Leptos admin must not visually diverge from Next admin as a separate product. Auth shell, navigation shell,
route-selection UX, and module-owned UI containers must follow the common admin UI contract. Next admin remains
a parallel React/Next host, while Leptos admin is the canonical operator surface for the SSR/monolith path; any
discrepancies found are filed as parity debt and fixed on a case-by-case basis.

## Contract for module-owned admin UI

- Source of truth for connecting UI modules: `modules.toml` plus `rustok-module.toml`.
- `apps/admin/build.rs` reads the manifest layer and generates wiring into `OUT_DIR`.
- A publishable Leptos admin surface must declare `[provides.admin_ui].leptos_crate`; the presence of `admin/Cargo.toml` alone is not considered integration.
- The host mounts module-owned pages via `/modules/:module_slug` and nested variant `/modules/:module_slug/*module_path`.
- The sidebar is built from manifest-driven navigation metadata. `[provides.admin_ui].nav_group` and `nav_order` are optional overrides; if they are not set, the host groups first-party modules into standard buckets `Content`, `Commerce`, `Runtime`, `Governance`, `Automation`, `Other`.
- The canonical source for module submenu is `[[provides.admin_ui.child_pages]]`.
- Each module-owned admin surface gets a root `Overview` item; declared child pages become nested links under the module container. The host hides disabled tenant modules and empty containers.
- Tenant/module settings remain in the host-owned `/modules` governance UI. If `rustok-module.toml` contains `[settings]`, the sidebar adds a contextual link `/modules?module_slug=<slug>`; module-owned packages do not duplicate this editor. The editor reads the owner-issued lifecycle revision, sends it with a fresh UUID idempotency key through `updateModuleSettings`, and replaces the local revision only from the returned owner state; it has no native/server-function write fallback.
- Recovery for failed module lifecycle post-hook operations remains a host/control-plane scenario: Leptos admin shows a host-owned `Lifecycle recovery` block, reads `failedModuleOperationRecoveryPlans`, and calls `retryFailedModuleOperationPostHook` / `compensateFailedModuleOperation` via canonical GraphQL helpers in `features/modules/transport`. Each user action provides a fresh UUID idempotency key and the current module lifecycle revision while the server derives tenant and actor identity; local SQL, local rollback, and custom lifecycle taxonomy are prohibited.
- Effective availability is read only from the owner-issued `ModuleEffectivePolicyView`. Native and GraphQL transports use the same active-composition policy decision; `EnabledModulesProvider` and the module registry refresh that result after lifecycle commands and do not locally infer enablement from mutation responses or tenant rows. A module's Core identity never overrides an unavailable owner decision.
- Installed static-module reads use the canonical `StaticInstalledModuleView`. The server composes a `SharedStaticInstalledModuleReader` from the active composition, GraphQL maps the same projection, and the Admin entity only aliases that type. The native function never decodes the manifest; source-control and filesystem locators (`git`, `rev`, and `path`) do not cross the browser boundary.
- Static tenant-lifecycle views use `SharedStaticModuleLifecycleReader`. The server resolves the active-composition-aware owner projection once; native Admin functions never deserialize active-manifest defaults.
- The full static module registry uses `rustok_api::StaticModuleRegistryView` through `SharedStaticModuleRegistryReader`. The server resolves one active composition and applies its catalog, effective-policy, lifecycle, and locale projections before GraphQL or native Admin receives the DTO. Admin aliases the shared type, and no transport may reconstruct it from generated manifest metadata, direct lifecycle reads, or false UI defaults.
- Native and GraphQL static inventory reads are paged under the same owner
  snapshot. The workspace validates the count and identities on every page
  before publishing registry, installed composition or tenant override rows.
- Marketplace list and detail reads use the shared `rustok_api::MarketplaceModule` contract. Registry-governance principals are browser-safe display-label scalars; the Admin host has no fallback JSON parser, local lifecycle DTO family, or transport-specific defaulting path.
- Admin-consumed registry publish status and generic governance mutation results use the strict shared `rustok_api::RegistryPublishStatus` and `RegistryMutationResult` contracts. The native adapter preserves the owner-provided execution mode, runnable/manual-confirmation facts, terminal reason codes, and suggested stage outcomes; it does not default missing lifecycle fields or accept a response-version fallback.
- The host passes the effective locale via `UiRouteContext.locale`; module-owned Leptos packages must use this value and must not introduce their own query/header/cookie fallback chain.
- Module-owned admin packages must support the same runtime split: `#[server]` preferred in SSR/hydrate, GraphQL/REST fallback for standalone CSR/debug. The package must become neither GraphQL-only for monolith nor `#[server]`-only for headless/debug.
- Core modules with UI are subject to the same ownership rule as optional modules: the presence of UI does not make the host the owner of the module surface.
- The capability-owned MCP surface is connected via the host route `/mcp`, which mounts only `rustok_mcp_admin::McpAdmin`; persisted scaffold writes and transport logic remain in the owner port/server provider, not in `apps/admin`.
- The route-selection contract is also host-owned: `apps/admin` sanitizes the query against a typed schema from
  `rustok-api`, gives module packages an already canonical route context, and provides generic
  Leptos query plumbing via `leptos-ui-routing`.
- `rustok-seo-admin` after cutover no longer holds entity selection/state at all: the `seo` route
  uses only `tab` for control-plane navigation, and page/product/blog/forum SEO authoring
  lives in owner-module packages.
- The same `rustok-seo-admin` holds route/query orchestration in a shell component, and renders bulk/redirects and
  sitemaps/robots/defaults/diagnostics via separate section components inside the package,
  without moving this UI split into the host.
- Canonical ownership is separately established: entity SEO authoring must live in owner-module
  admin packages (`pages`, `product`, `blog`, `forum`), while `rustok-seo-admin` after cutover remains
  only a cross-cutting SEO infrastructure surface.
- This cutover has already begun in code: `rustok-pages/admin`, `rustok-product/admin`, and `rustok-blog/admin`
  embed owner-side SEO panels via `rustok-seo-panel`, while `rustok-forum/admin`
  holds a capability slot until forum targets appear in the shared runtime.
- For module-owned admin pages, selection state lives only in the URL; absence of a valid key leads to an
  empty state, and an invalid/missing entity must not leave stale detail/form state.

## Interactions

- With [`apps/server` documentation](../../server/docs/README.md): backend runtime, GraphQL, `#[server]`, auth/session, registry, and health surfaces.
- With [hybrid installer ADR](../../../DECISIONS/2026-04-26-hybrid-installer-architecture.md): installer-core, canonical CLI, HTTP adapter, and thin Leptos wizard layering.
- With [manifest layer contract](../../../docs/modules/manifest.md): module registration, UI ownership, and settings schema.
- With [module and application registry](../../../docs/modules/registry.md): map of platform modules, support crates, and host applications.
- With module-owned admin packages: the host knows only the registration contract, route context, and secondary nav metadata; internal sub-routing and domain UI remain inside the package.

## Verification

Minimal local path for changing `apps/admin`:

- `cargo xtask module validate <slug>` for modules whose admin surfaces are affected;
- targeted `cargo check` or `cargo test` for affected Leptos crates;
- `npm run verify:i18n:ui` and related contract checks, if locale bundles or host-provided translations are affected;
- targeted check of host routing and permission-aware navigation for affected screens.

## Related documents

- [Implementation plan](./implementation-plan.md)
- [Manifest layer contracts](../../../docs/modules/manifest.md)
- [Module and application registry](../../../docs/modules/registry.md)
- [Rust UI component catalog](../../../docs/UI/rust-ui-component-catalog.md)
- [ADR: SSR-first Leptos hosts with headless parity](../../../DECISIONS/2026-04-24-ssr-first-leptos-hosts-with-headless-parity.md)
- [Documentation map](../../../docs/index.md)

## SSR Auth cookie transition ownership

The explicit embedded hydration host accepts a server-side document
snapshot only after the actual mounted fallback has run the tenant-bound
Auth cookie exchange and the canonical native HTTP admission/revalidation
(see [server document authority](../../server/docs/README.md#embedded-admin-native-document-authority)).
The HTML receives opaque per-document Auth and Modules comparison markers,
and for an expressly prepared owner route its authorized typed read.
Neither the server snapshot nor request bearer is serialized. Other
protected routes remain deferred. The native module-navigation read and newly generated
record/list/settings adapters extract the shared host `NativeReadScope`
and wrap the entire read future, including owner authorization, instead of
relying on a cloned Leptos request context as credential authority. The
document continuation re-enters the original host scope for async resources
and rejects results if authority changes. Actual mounted protected record
rendering and exact owner record-revision freshness remain separate acceptance
work. The embedded browser captures the HTML marker once, installs the
canonical Auth provider under the bootstrap owner and observes its
independent cold-session restoration via `DocumentAuthHandoff`. The
nested App reuses that owner. A mismatch or subsequent generation/projection
loss permanently retires the initial document; the ordinary fresh client
route still uses the verified Auth/owner read path. The diagnostic body
attribute is not admission for module data. After Auth admission the
deferred bootstrap performs an independent native Modules policy comparison
using the original CSP nonce (the protected owner route brackets its data
read with the same comparison), retaining the matched projection only for the
still-current Auth observation. This uses the same uncached owner policy
port as the admitted document, not a navigation-only slug comparison; an
unavailable/different policy permanently retires the observation even when
the enabled set is restored. The ordinary interactive route still fetches
fresh authorized data. The generated owner packages now support exact
native document list/detail comparison using
`NativeReadScope::observe_document_read`, with the complete original input
and ordered result bound to the document and trusted scope. This is a
comparison-only API. In the explicit embedded hydration profile a
module may declare an exact protected child path in its manifest and
export `read_admin_document`. The host prepares that view through the
original admitted native request and renders the normal App with the
exact policy and request-local read projection (repeated SSR passes reuse
the same prepared read; the browser seed is one-shot). The protected HTML is hidden
and inert; the browser independently verifies Auth, policy, actual owner
read and the policy again before hydrating the original document. Refusal
discards the original HTML/data payload and mounts the fresh App under the
same verified Auth owner. The first supported profile is the exact child
URL without a query string; other routes stay deferred. See the scaffold
plan for actual mounted acceptance; default embedded CSR remains unchanged.

The shared Auth UI native BFF retains a generation-bound proof seed in one
HttpOnly refresh envelope, with bounded same-operation retry. Admin SSR
middleware uses the shared Auth SSR adapter, excludes Auth server functions,
health/assets/installer and non-navigation reads, does not overwrite a
handler's cookie update, and marks credential-bearing HTML private/no-store.
The standalone security middleware also makes nonce-bearing HTML private/no-store
regardless of credential or speculative-navigation state, removing validators.
Static CSS/JS/WASM assets retain their own cache policy. Preview responses
preserve existing Vary dimensions when adding Cookie and Authorization.
Only the mounted `/api/admin/pages/{page_id}/preview` route shape (including
layout draft preview) receives the preview framing policy; arbitrary nested
paths under the API prefix retain the restrictive API policy.
The standalone Admin response boundary uses the same `rustok-web` cookie protection
as the composed server. Production or declared `RUSTOK_HTTPS` requires `Secure`
on every outgoing cookie, including rotation and deletion, even without Origin or
forwarding metadata. All cookie-bearing responses are private/no-store; local HTTP
development does not force `Secure` and never removes an existing attribute.
Explicit Page Builder preview/intents and cookie-consuming native POST calls
retain snapshot admission; explicit bearer requests never exchange the cookie.
The account menu uses a native disclosure in every profile. Standalone logout
posts the rendered tenant and expected session UUID to the Auth-owned document
handler. It admits only same-origin document forms, does not exchange the
refresh cookie in middleware, and clears it with a 303 to sign-in only after
the Auth owner confirms revocation. Rejected or unconfirmed requests are
private/no-store, preserve the cookie, and report failure. The form contains
no bearer or refresh token. Embedded/CSR logout retains the Auth client
transition and its browser fence. Mounted browser verification remains pending.

The `/api/fn/admin/graphql` relay uses only its explicit request-body token and tenant,
never exchanges the ambient refresh cookie, and returns private/no-store responses
without validators even when the upstream response is anonymous.
Cookie-consuming POST requests must have exactly one `Sec-Fetch-Site: same-origin`
before the middleware exchanges a refresh credential. Missing, foreign or duplicate
metadata cannot trigger rotation; handler-specific CSRF validation is still required.
Native Auth login, registration, refresh and logout enforce the same origin admission
inside the Auth-owned adapter before upstream IO.
Old bare-cookie sessions require coordinated revocation and reauthentication.
Mounted SSR/hydration, response-loss and out-of-order cookie tests are pending.
See [Auth UI](../../../crates/modules/rustok-auth/ui/README.md).

### Admin registry admission

The host build rejects missing local package manifests, mismatched module slugs,
missing selected surface Cargo dependencies, simultaneous surface/support declarations,
invalid or duplicate route segments and duplicate component IDs. Invalid admin slots and duplicate child paths are errors, not silently omitted navigation.
Runtime registry registration rejects duplicate ownership rather than selecting the
first registered route. Installed build selection and tenant availability remain
separate; this does not convert hardwired packages to removable Cargo features.

Direct authenticated Auth routes (`/users`, `/users/:id`, `/apps`, `/profile`, `/security`) use the same tenant module availability decision. A failed decision offers native document reload in scriptless SSR; owner permissions remain independently authoritative.
