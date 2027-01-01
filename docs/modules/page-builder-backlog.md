---
id: doc://docs/modules/page-builder-backlog.md
kind: development_plan
language: en
status: active
---

# Fly / Page Builder Backlog (the one owned plan)

This is the single forward-looking backlog for Fly and the Page Builder. It exists
because the audit of 2026-10-14 (P3-19) found three parallel plans whose checkboxes
could not distinguish release blockers from "someday". Historical plans and
actualization notes keep their records; **remaining work is tracked only here**.
Status source of truth per item: the phase ADRs in `DECISIONS/`.

## Storefront and identity continuation (2026-11-13) — OPEN

Fly document-page creation now uses one ID allocator in the browser intent dispatcher
and local Leptos workspace. Localized or long titles remain unchanged, while the
generated ID satisfies Fly's ASCII/length constraints and does not collide. The
owner regression is authored but unrun; mounted editor evidence remains open.

Fly editor hardening (2026-11-24, source-only): the core style patch builder preserves
ordered merge/replace/remove semantics and rejects invalid reserved-field types; `fly-ui`
preserves failed drops and in-flight edits; `fly-browser` fences stopped adapters and refuses
fetch redirects. Save starts now carry a UUID-backed `SaveAttempt` through the controller,
UI state machine, Leptos facade runtime, Dioxus session and callback-host transport. Success,
failure and conflict responses must match that exact attempt; transient request identity is
not serialized, so a response from a pre-rehydration controller cannot acknowledge a retry
whose local sequence and hash happen to repeat. Known server revision-conflict codes survive
the Leptos server-function boundary and fence only the matching attempt read-only; the classic
JS adapter also fences server conflicts when BroadcastChannel misses a peer notification and
clears the parked fence after a newer revision is reloaded. Draft save is edit-gated rather than blocked
by the separate release/publish gate. Leptos Rust and JS adapters share a document nonce plus
editor-root scope on the peer-write channel, avoiding same-editor false conflicts while fencing
other tabs and editor roots; the Dioxus host also participates. The Dioxus Page Builder host now
has source integration for the isolated iframe, pointer/drag/drop and bounded resize path.
Dioxus recovery is now implemented in source behind an explicit opaque tenant/actor scope:
each tab writes a separate browser-local record with its server base revision/document and current
draft; after reload, records are merged against the latest server document using recursive object
merging and stable-id array merging. Before selecting active records, the reader validates every
persisted supersession link as an acyclic graph; a cycle is fatal and preserves all records even
when an unrelated valid writer remains. Ambiguous or overlapping changes remain preserved and put
the editor in a read-only conflict state; storage errors expose a manual JSON-copy path. The
localStorage record ceiling is 2 MiB and this is recovery, not live collaborative editing.
The default file-backed SSR editor store uses a persistent per-user state directory and
30-day sliding retention; containers must mount that path persistently, and multi-replica hosts
must use a shared KV backend. File mutations now use native OS file locks held for the full
token operation. A stable directory guard serializes lock-file open/reap, so a waiter never keeps
an open descriptor while cleanup can unlink the token file. Process exit releases held locks;
there is no mtime-based stale-lock breaking. `prune` removes only idle session and owner-cap lock files, and
temporary-write cleanup plus capacity eviction recheck under the owning token lock; per-owner
create scans and the subsequent record write serialize under a stable owner-key lock so
simultaneous creates cannot exceed the eight-session cap. All writers
sharing the file directory must use the new protocol; drain pre-upgrade writers during rollout.
The filesystem must propagate OS file locks; otherwise use the shared atomic KV backend.
Focused regressions cover descriptor-drop/unwind release, pruning with a waiting writer, stale
temporary cleanup under an active token lock, and generation-checked eviction; they are authored
but not executed.
Dioxus palette/layer drag sources now use native HTML5 dragstart/
dragend, failed drops cancel the Fly drag, iframe dropEffect is explicit, and parent pointer
events no longer cancel a cross-iframe drag. Selected-layer move now selects and begins moving
as one rollback-safe browser intent. The existing independent-connection PostgreSQL save-race
test now also asserts that exactly one complete winner body is persisted through the secondary
connection.

**Still OPEN:** run the PostgreSQL integration test against PostgreSQL, compile and test the
Dioxus WASM profile, run mounted Dioxus iframe/drag/drop/resize/pointer-capture/CSP tests, and
complete the final integration audit across Dioxus, Leptos, classic browser and all Fly adapters.
The recovery scope must be configured by each Dioxus host; browser storage quota and same-origin
security limitations remain. PostgreSQL is the production database; SQLite is used for isolated
integration tests. Pages PageService records durable receipts for document saves, revision
restores, page creation (including an initial document), and unpublish/archive/delete lifecycle
commands. Next Admin persists pending operation keys in tab-scoped `sessionStorage` and sends
expected page versions for unpublish/delete. The classic Next admin still does not implement
content editing or call `savePageDocument`; it creates pages and links to the Rust admin builder.
Peer notifications are advisory; server revision checks and receipts are authoritative. No build,
Rust test, lint or Playwright run is claimed for this pass.

Fly hardening follow-up (2026-11-25, source-only): `PageCommand::Add` and
`PageCommand::Patch` now apply the canonical `validate_identifier` rule to explicit page
IDs instead of accepting values that only pass empty/duplicate checks. Regressions cover
invalid characters, overlong IDs and mutation atomicity. The Fly iframe bridge now enforces a
4 MiB UTF-8 payload ceiling before JSON parsing and outbound `postMessage`; the shared window
and iframe subscriptions and Page Builder canvas decoder enforce the same inbound bound.
Contract/security docs and the logic-hygiene catalog were updated. No Rust build/test, lint or
browser run was performed in this pass at the user's request; maintainer verification remains
open.

Fly boundary correction (2026-11-26, source-only): mutating Page Builder intents now require
the captured page ID, revision and project hash; the Leptos workspace attaches an explicit
`WorkspaceIntentContext` from its controlled projection instead of upgrading events from the
live controller. JSON page indices use checked platform-width conversion, localized slug
inference rejects one-page/multi-locale ambiguity, and iframe identity/sequence plus geometry
and drop-index arithmetic fail closed. Focused regressions are authored but not executed.
No `cargo check`, `cargo test`, lint, Node or browser run is claimed; maintainer verification
remains open. The existing Phase 3 iframe/drag/drop/resize/pointer-capture and cross-adapter
integration gates remain open.

Fly geometry follow-up (2026-11-25, source-only): the shared resize controller preserves
untouched axes, anchors opposite edges and constrains aspect-locked gestures to a single
scale. Drag command construction rejects illegal or invalid candidates, restarting a drag clears
its stale insertion overlay, and browser hit-testing filters invalid transformed geometry.
Auto-scroll rejects malformed viewports and avoids overlapping edge zones. Focused unit
regressions are authored; Rust compilation, tests, lint, remediation gate and mounted browser
verification remain with the maintainer.

Fly placement follow-up (2026-11-25, source-only): strict ancestry checks compare indexed
structural paths on the same page rather than following parent IDs; anonymous intermediate
nodes and repeated parent IDs no longer break the recursion guard. Regressions are authored
but not executed.

Fly cache and move follow-up (2026-11-25, source-only): indexed mutable component access
and the raw-project mutable accessor invalidate both document caches before returning
a borrow; page access and structural editor commands use that accessor. Move commands
resolve the implicit first-page root and explicit root ID as the same insertion parent;
same-parent inverses account for pre-removal slot semantics. Four regressions are authored.
**CLOSED (2026-11-25):** `ProjectDocument.project` is private; `project()` is read-only and
`project_mut()` invalidates both caches before exposing a mutable borrow. Internal Fly
consumers now use the accessors, and direct downstream reads/writes were migrated across
Fly UI, Page Builder and Pages. Cargo.lock reverse dependencies were audited; Blog and
Forum admin consumers had no direct field access. Two compile-fail doctests guard the
privacy and read-only boundary. Rust compilation, tests, lint, remediation gate and mounted
browser verification remain with the maintainer and were not run in this pass.

Fly history and snapshot follow-up (2026-11-25, source-only): batch transactions no longer
publish local inverses computed from the wrong intermediate state; content patches with
scalar-child removal also defer to authoritative snapshot history. Style inverses restore
the full original slot, and remove inverses require an addressable original parent.
Snapshot capture verifies payload round-trip, derives a fresh payload fingerprint and checks
sequence exhaustion, duplicate identity and invalid capacity before mutating the catalog.
Six focused regressions authored; compilation, tests, lint and remediation gate not run.

Fly URL validation follow-up (2026-11-25, source-only): action, markup and head URL
checks require parseable HTTP(S) authorities; head diagnostics reuse SSR admission and
cover Twitter images and the URL length ceiling. SSR and document validation share
bounded srcset checks for numeric descriptor identity, positive width/density, uniform
descriptor family and case-insensitive data URL exclusion. Existing static publish policy
evidence/version was not changed; its independent URL and srcset grammar still requires
a coordinated cutover with artifact compatibility review. Focused regressions authored;
compilation, tests, lint and remediation gate not run.

Static publication follow-up (2026-11-25, source-only): policy v2 reuses Fly URL
shape, numeric srcset candidate grammar and CSS property-name admission, keeping the
stricter HTTPS-only resource and relative form-action rules. All localized canonical,
Open Graph and Twitter image URLs must match head rendering. The registry and runtime
review format guards move to v2; as decided in the media-provider ADR, existing stored
compiled artifacts remain served, but exact rebuild of v1 retained sources requires a
fresh reviewed publish. Four focused regressions authored; compiler, tests, lint,
remediation gate and evidence admission not run. Full CSS value grammar and runtime
materialization resource audit remain open.

Fly runtime resource follow-up (2026-11-25, source-only): shared context path parsing
bounds length, depth and array indices, rejects ambiguous dot/bracket syntax, and
preflights sparse growth before writing. Duplicate field/computed targets and computed
self-references compare structural path segments. JSON-schema export checks the same
path grammar. Repeater expansion charges complete cloned subtrees against the global
work budget before nesting and borrows only the bounded input slice rather than
cloning an entire source array. Three focused regressions authored; tests, build,
lint and remediation gate not run. The public dependency graph now shares canonical
computed scheduling; repeater alias admission remains open for follow-up.

Fly computed context follow-up (2026-11-25, source-only): validation and materialization
share a bounded iterative dependency graph with structural paths and ancestor/descendant
read dependencies. Producers settle before consumers even with prepopulated input;
fallbacks propagate in order, cycles/overlapping writers block, and write failures count
as unresolved and obey strict preflight. Repeater command, validation and expansion share
distinct single-key alias admission while preserving nested shadowing. Four regressions
authored; compilation, tests, lint and remediation gate not run. Binding transform
semantics beyond the target/type guards remain open; structural field/computed path overlap is now rejected before materialization.

Fly binding follow-up (2026-11-25, source-only): single-writer component-slot
ownership is enforced at upsert, validation and materialization; HTML/CSS names compare
case-insensitively and replace authored case variants. Ambiguous imported writers are
skipped with blocking diagnostics. Number transforms preserve JSON numeric identity,
explicit null fallback is distinct from absent fallback, and symbolId is structural.
Four focused regressions authored; compilation, tests, lint and remediation gate not
run. Unresolved computed producer ownership and scoped repeater bindings remain open.

Fly scoped binding follow-up (2026-11-25, source-only): the runtime pipeline defers
alias-dependent bindings to the generated instance's lexical context, including
nested shadowing and repeater roots; values are applied after interpolation in a
single mutable walk and counted per surviving instance. Global bindings retain
pre-expansion semantics. Local identity/reference/provider contract writes are
intentionally rejected pending integration with repeater identity proofs.
Two pipeline regressions authored; tests, build, lint and remediation gate not run.
Broader computed producer ownership and repeat-materialization protection remain open; structural field/computed path overlap is now rejected before materialization.

Fly source-review correction (2026-11-25): computed producers clear stale target
values before evaluation without shifting indexed siblings; malformed scoped paths
use the same blocking admission as global bindings; URL attributes and srcset require
strings in both SSR and runtime validation (before generic scalar/boolean rendering).
Three regressions authored. Build, tests, lint and remediation gate not run.

Fly runtime contract correction (2026-11-27, source-only): declared context fields and computed producer targets now reject structural ancestor/descendant overlap, including normalized-equivalent paths; the public dependency graph now reuses the canonical computed-order algorithm and resolves descendant reads from computed ancestors instead of labelling them external. Global binding targets share SSR's actual HTML-attribute admission and CSS-property admission, and non-string/non-null tagName values fail without clearing the authored tag. Focused regressions were added. Binding transform semantics beyond these target/type guards remain open. No Cargo build, Rust test, lint, Node gate, WASM compilation or mounted browser test was run in this connector-only pass; maintainer verification remains open.

Reduced-motion follow-up: the shared Fly browser asset now uses instant scrolling for
`scroll_to` when the target document requests reduced motion, including in the presence of
CSS `scroll-behavior: smooth`; animations use the same document preference. The Node runtime
regressions exercise dispatch with a minimal DOM. Chromium media-emulation and actual scrolling
also passed in the focused Fly action suite. This does not close the broader deployed accessibility
and storefront evidence below.

Fragment isolation follow-up: both storefront bridges now keep same-context fragment links and
`navigate` events inside the originating landing, including missing, malformed, empty or nested
landing targets, and honor reduced motion. Shared Node tests execute both implementations with
minimal DOM doubles. The focused Fly actions and storefront bridge Playwright suites passed
36/36 in Chromium 153 using test host boundaries, not deployed hosts or real services. Native
navigation before the bridge installs, modified clicks, downloads and links targeting other
browsing contexts retain browser behavior and are not covered by this interception guarantee.

This continuation supersedes historical claims below about direct landing-to-Cart adds,
compact delta-only history accounting, and automatic commerce bindings. Fly now remaps owned
component/HTML references with collision checks, reserves runtime identity hooks, scopes action
targets to the landing and budgets undo **and** redo snapshots using a serialized-size proxy.
`clone_as_page` and fragment remapping are fallible on ambiguous source identity; Pages starter
callers propagate the error. Both landing hosts accept the same validated Product handoff instead
of submitting an unquoted Cart add. See the [Fly contract](../../crates/ui/fly/CRATE_API.md),
[Next handoff](../../apps/next-frontend/packages/rustok-pages/README.md#shared-purchase-handoff),
and [Leptos bridge](../../crates/modules/rustok-page-builder/storefront/README.md#purchase-and-cart-bridge).

The shared Leptos auth lifecycle has also been cut over in source to the Auth module's
[`rustok-auth-ui` FFA package](../../crates/modules/rustok-auth/ui/README.md), with explicit
`core`, `model`, `transport` and `ui::leptos` boundaries shared by admin and storefront. This
is an API and ownership cutover, not a new login surface or a claim of runtime parity. Its
[decision](../../DECISIONS/2026-11-13-auth-owned-client-ffa-boundary.md) retains the existing
cookie/security contract and the verification gates below.

On this cutover, the Auth owner/source and feature-propagation guard and six negative/positive
fixtures passed; the actual core/cookie source ran 7/7 and the scope state machine 4/4 in standalone
`rustc` harnesses. Fly, Cart, Product, Auth admin and Notifications source guards, i18n parity and
docs governance passed. Those checks are not browser/service evidence. Local
`cargo test --offline --locked -p rustok-auth-ui --lib` stopped before compilation on the uncached
Athanor Git revision. On cutover commit `5ce7c6c`, the Auth job in
[43575756113](https://github.com/RusTokRs/RusTok/actions/runs/43575756113) passed locked native
Auth default/SSR tests, the public contract and Auth admin SSR check. Its WASM job passed the
Auth and Auth admin CSR checks and Product buyer island (including Auth hydrate), but failed the
full storefront CSR and admin hydrate checks. Storefront CSR had pre-existing unconditional
imports of optional Product/Search packages despite empty client-only codegen; the source now
limits that Search composition to SSR and must be rechecked. Admin hydrate hit pre-existing missing
serde bounds in Product Relations; other admin modules have the same pattern. The WASM graph fence
was skipped after that failure. The broader native job passed Cart, Product, Auth consumer/admin,
Notifications, host-client and Flex tests/checks as well as Cart/Product SSR checks. Commerce
admission was blocked by pre-existing Product/Inventory test type mismatches and a missing `brands`
fixture field; the test sources have now been updated and need rechecking. Admin-client failed on
the Region generic bounds, and admin Auth host tests could not use the baseline `rig` dependencies
requiring Rust 1.97.1 with the workflow's 1.96 toolchain. No final storefront SSR host result was
reported. The new SSR rendering contract also needs to run. The older
[43573684681](https://github.com/RusTokRs/RusTok/actions/runs/43573684681) WASM success was for
the previous package, and its native job was cancelled. Continue with both host profiles, then
mounted browser and real-service tests. The standalone storefront CSR entry now provides Auth to
both route branches, with a source regression check. Its SSR shell still has the pre-existing
separate owner without an Auth provider or validated snapshot; Auth-hook children can fail, so
request-validated, tenant- and cache-safe SSR composition remains open. The broad FFA
migration contract still fails on pre-existing structural-status omissions in eight unrelated
module plans. The Forum navigation-badge guard references a missing historical note, while the Blog
reference/Product table-host checks report existing unrelated owner-source/markup violations. The
Search boundary verifier expects older Product service markers, absent in the base implementation;
its fixture tests passed 14/14. These checks do not establish this cutover.

Remaining release work, with owners:

1. **Mount and verify the Leptos Cart boundary** (Cart + Product owners + `apps/storefront`) —
   source in progress, **OPEN**. One host-mounted Cart controller now supplies the drawer, the
   cancelable open/close/toggle consumer and a scope-aware count/invalidation publisher, and is
   injected into Product with a reactive fail-closed capability. Counts remain unknown without a
   confirmed owner observation, and acknowledgements do not prove mutations. Cart and Product
   fence reads, writes and quote cycles across policy/auth/route changes; Commerce adds separate
   tenant and selected-channel Cart admission. These are source changes, not authorization or
   runtime certification. Obtain locked native and actual-feature WASM builds, owner admission
   and real mounted capability, tenant, auth, in-flight create/add, disposal and navigation tests.
   Verify guest cookie restoration and cross-provider/tab races explicitly; a local hint, browser
   event or document lease cannot cancel an already-sent operation. The guest Cart adapter emits
   a plaintext capability header and its cookie currently lacks `Secure`; establish the intended
   client/HTTPS policy before rollout. Direct-cookie refresh conflates absent and rejected
   credentials. Direct-cookie session operations now require a same-origin endpoint and reject a
   changed final response URL; fetch may already have followed redirects, so this is not redirect
   prevention. Native logout uses the idempotent cookie-session API, retains local identity on
   uncertain failure and surfaces admin failure. Auth providers do not themselves subscribe
   to external invalidation; Cart invalidates its own state, but other Auth projections can
   remain stale across roots or tabs. Route guards and some storage-backed transports bypass
   the ready-scope getters. Real-service, mounted retry and cross-tab logout/refresh verification
   remain open.
2. **Verify actual hosts, SSR and CSP** (Page Builder storefront + both hosts). Compile and run
   the new Leptos SSR/nonce and canonical Pages response tests in the real workspace, including
   default platform i18n and consumer builds. Test Leptos mounted hydration and navigation, both
   hosts with real Product/Pricing/Cart services, accessibility and enforced CSP. Leptos passes
   the host nonce to trusted landing styles/scripts on module routes and in the home slot, marks
   nonce-bearing HTML `private, no-store`, and refuses ETag/304 caching of nonce-bearing Pages
   responses; this remains unverified in the actual host. The Next storefront now has request-local
   nonce/CSP host wiring: published landing CSS, home/blog JSON-LD and custom 404 use the response
   nonce; nonempty authored CSS uses a same-document-path external stylesheet, re-admitted through the current publication owner and fenced by effective locale/hash. Static host CSS supplies containment and capability/Forum rules. No runtime style element or style attribute remains in the Next host.
   The production HTTP test (`npm run test:csp-runtime` after `npm run build`) verifies the home
   response's CSP/SSR nonce agreement and rotation, spoof resistance, no-store headers and custom
   404. It does not exercise a published landing or blog JSON-LD. Fatal `global-error` behavior,
   Chromium, real-service, mounted-host and deployed-CSP evidence remain open.
3. **Complete Cart/checkout recovery** (Cart + Commerce + Next host). Owner-backed shipping
   choices, exact-money presentation, signed-in checkout authorization, durable idempotency and
   fencing/recovery of uncertain completion remain open. A fresh key on every retry is not an
   exactly-once guarantee. Local Cart markers are hints, not receipts, cross-tab locks or rollback;
   inspection and local reset do not prove that a transmitted operation was cancelled. The Next
   in-memory barrier coordinates known writes and reads only in the same JavaScript realm; other
   tabs and already-rendered provider projections can still race and display stale observations.
4. **Provide an authorable live-commerce binding** (Fly/Page Builder + Product/Pricing). The
   built-in product card and price are static sample content and its button has no default purchase
   action. An author must replace the sample and configure the explicit handoff; neither bridge
   selects a SKU, fabricates a price or bypasses Product confirmation.

Latest bounded Cart-boundary evidence: standalone `ClientAuthScope` 4/4, Cart capability 2/2,
Cart operation fence 2/2 and an extracted Auth cookie-classification harness 3/3 passed; the
navigation guard's Node tests passed 4/4. Chromium passed 14/14 targeted shipped bridge, late-count
handshake, navigation and enforced-CSP simulation tests. Those tests use simulated owners/HTML,
not mounted WASM or real services. UI i18n parity (77 catalogs), the i18n contract and
Cart/Product source-boundary guards passed. Locked CI [43570979257](https://github.com/RusTokRs/RusTok/actions/runs/43570979257)
on `80934be` had six Cart owner-test failures and a Product recursion overflow in the host-client
build. The later [43572760768](https://github.com/RusTokRs/RusTok/actions/runs/43572760768) on
`96d83df` passed the actual-feature WASM check and navigation tests. Its native job ran every
independent command before exiting and emitted failure annotations only for Auth admin, the
host-client test build and the admin-client build: thus Cart, Product, native Auth default/SSR
(including the then-current mock logout tests), Profiles/Reactions consumers and Notifications'
initial typed contract completed without reported failure. Individual test counts/logs were not
available. The Cart test executor and Product dependency recursion fixes compiled there; the
host-client tests themselves did not run because SSR-only contract tests were incorrectly included
in the client-only feature set. Auth admin and the wider admin host hit pre-existing missing serde
bounds on generic `Resource` helpers. On the cutover run above, the in-scope Auth helper and the
host-client test gating fixes passed, and Cart/Product SSR compiled. The separate Flex/outbox
return-type fix and fixture/atomicity tests also passed there. Commerce admission and full host
checks remain blocked as detailed above. The direct-cookie origin/redirect source compiled for WASM,
but behavior with real services, the same-document auth lease, cookie propagation and live host
remain release gates.

Evidence in this continuation: isolated tests using the real Fly and platform i18n sources passed
Fly 356/356 with default platform i18n and 353/353 without it, `fly-browser` 39/39, `fly-ui` 81/81,
`fly-web` 34/34, `fly-leptos` 16/16, Page Builder core 128/128, and Page Builder storefront
`ssr,inline-edit` 37/37. An extracted host smoke passed 10/10. These used simplified manifests,
substituted test dependencies and modified upstream Leptos manifests; the host smoke also used
stand-ins for discovery, UI, nonce generation and conditional matching. They are not the locked
workspace builds. A separate Chromium probe used its exported SSR with test-supplied CSP policies;
the checked-in simulated-shell CSP tests read the server's actual policy template, but neither
exercises the deployed middleware.

Follow-up regression fixes block ambiguous repeated provider forms, preserve scoped interpolated
HTML IDs, distinguish form/DOM/component identities, and keep nested tab groups independent.
Materialized documents also invalidate their component index after structural changes. The latest
isolated runs passed Fly 375/375 with platform i18n and 372/372 without, Page Builder core 133/133,
and Fly Browser 39/39; the Fly run now includes its root property tests using `proptest` with only
the `std` feature. The browser action suite passed 62/62 and the production Next host smoke 1/1
against a fake API. Isolated manifests and dependency substitutions still differ from the locked
workspace; a root `cargo test --locked -p fly --lib` using the available vendor source could not
resolve the locked `anyhow` version. Real services and deployed CSP remain unverified.

A later locked-workspace CI recheck on 2026-11-13 ([diagnostic run 43524866139](https://github.com/RusTokRs/RusTok/actions/runs/43524866139))
passed all 224 Page Builder admin library tests and the static sanitization inventory and tests
(5 sanitization, 13 policy, 3 resource-limit tests). The diagnostic did not create the official
execution receipt; the separately admitted registry entry remains as recorded below. These results
are not a host, real-service or enforced-CSP test, nor a full workspace build.

Fly source guards passed 20/20. Next Pages 17/17, Product 10/10, Cart 4/4, buyer 42/42 and the
GraphQL adapter 3/3 passed, as did generated i18n/typecheck and action-asset parity. The checked-in
`npm --prefix apps/next-frontend run test:e2e:fly` ran 57/57 Chromium tests of shipped assets and
real React components with fake transport/router/translation boundaries, including nested host and
landing groups, same-actor auth and capability A→B→A, commit-time module refreshes, Cart
unmount/remount, unresolved markers and overlapping same-realm reads. The separate
`npm --prefix apps/next-frontend run test:e2e:fly-host` builds the production Next host against a
fake local API and covers SSR/hydration, landing actions, Cart controls, Product handoff, buyer
confirmation and back navigation. It reproduced a browser hydration failure caused by resolving
`react/jsx-runtime` to a declaration file; the runtime import is now unaliased while a type-only
bridge serves out-of-app workspace packages. This smoke is not backend or deployed CSP evidence.
Targeted lint/rustfmt, documentation verification and the three i18n gates passed. Scoped Fly
clippy needed the two existing `too_many_arguments` exceptions. The remediation gate's diff
invariants passed, but its
architecture guard is blocked by the
pre-existing `rustok-server -> flex` dependency, which is absent from its unchanged allow-list.
The remaining workspace Rust builds and mounted/deployed acceptance remain outstanding; none of
this promotes the module or checkout to production-ready. Draft KV driver, retention scaling and CSS
`@scope`/global-at-rule policy remain open in item 10 below.

## Done (2026-10-14 remediation, Phases 1–6)

- Style states and class rules end to end; completed page head metadata (SEO).
- Collision-safe editor ids (`UniqueIdGenerator`); explicit lost-update
  (`save_conflict`) UX. Design tokens (`flyTheme`) with editor command and admin
  panel.
- Rich text through the host capability port; allow-listed embeds; action runtime
  (events, toggle/scroll/animate) on published pages.
- Real `FlyEditorWorkspace` in `fly-leptos` and `fly-dioxus`; shared `fly-ui`
  palette/layer/theme derivations consumed by the page-builder admin.
- Command-path steady-state cuts (id fast path, selection report cache);
  dependency-free core benchmarks.
- Evidence: twelve registered GrapesJS-shaped fixtures with a
  decode/render/idempotent-encode harness; diverse arbitrary-document properties.
- Editable design-token panel in both adapter workspaces (`fly-leptos`,
  `fly-dioxus`) on `EditorCommand::Theme`; adapter token display is no longer
  read-only.
- Pages scheduled publishing is driven by the deployed host: with the `runtime`
  feature (enabled by `mod-pages`) `rustok-pages` publishes
  `PageScheduledPublishWorkRegistration` through
  `rustok_runtime::ModuleWorkRegistrations`, and discovery claims a tenant for a
  due job or for an `executing` job whose lease expired, so a publication
  stranded by a crashed worker is reachable while no other Pages work exists.
  Executions are paced by `PAGE_PUBLISH_SWEEP_INTERVAL_SECS`. Statically
  verified only: the SQLite cases in
  `crates/modules/rustok-pages/tests/page_publish_scheduler_sqlite.rs` are
  written but were not executed (no Rust toolchain in the authoring environment).

## Open, in priority order

1. **Verification debt (DONE 2026-10-15).** Completed and green: `cargo test -p fly -p fly-ui -p fly-web -p rustok-page-builder -p rustok-page-builder-admin` (644 tests passed, 0 failures), `cargo clippy -p fly -p rustok-page-builder -- -D warnings` (0 warnings), `cargo fmt` (clean). Benchmark numbers recorded (`fly_core_bench`):
   - 100 nodes: codec roundtrip 3.37ms, validate 6.59ms, render 1.24ms, apply_patch 6.19ms
   - 1 000 nodes: codec roundtrip 22.83ms, validate 28.64ms, render 6.98ms, apply_patch 36.36ms
   - 10 000 nodes: codec roundtrip 186.63ms, validate 305.62ms, render 77.24ms, apply_patch 399.31ms
   Wired `crates/ui/fly/src/bundle.rs` (`mod bundle;` with curated re-exports), resolved latent type errors in Leptos workspace props and admin intent adapter, gated SSR accessibility fieldsets, and verified static accessibility gates.
2. **Admin migration (P0-1/P0-2).** Contribution access reached both adapter
   workspaces on 2026-10-14 (`palette_block_items_with_access`, insert-time
   enforcement, provenance), and SSR intent dispatch followed the same day:
   typed `BrowserIntentEnvelope` constructors in `fly-browser` and an intent mode
   (`on_intent`) in both workspaces covering insert/select/undo/redo, with design
   tokens read-only until the intent protocol grows theme kinds. Localized
   panels followed: `fly_ui::EditorMessages` (neutral resolved strings, English
   default) is accepted by every workspace surface in both adapters — the host
   resolves it from its own `rustok-ui-i18n` catalog, because the dependency
   boundary gate forbids `rustok-*` dependencies in the adapters. Remaining:
   theme intent kinds; move `rustok-page-builder-admin` onto the workspaces
   (building its `EditorMessages` from the module catalog at mount); delete the
   SSR/WASM panel duplicates. Owner: Page Builder admin.
   Theme intents landed on 2026-10-14: the intent protocol grew to 50 kinds
   (`set_theme_token`/`remove_theme_token`, mutating, `Styles` capability),
   `fly-browser` gained typed constructors, the admin dispatcher applies them as
   `EditorCommand::Theme`, and both workspaces edit tokens in intent mode.
   First mount slice landed the same day: `AdapterWorkspacePanel` renders the
   `fly-leptos` workspace over the admin runtime in intent mode (intents dispatch
   into the admin controller; `EditorMessages` built from the module catalog),
   mounted by `AdminCanvas` when the host sets
   `PageBuilderAdminHostContext::with_adapter_workspace(true)`. The Dioxus twin
   followed immediately: the `dioxus-ui` profile mounts `fly-dioxus`
   `FlyEditorWorkspace` over its `EditorSessionState` signal with the same intent
   dispatch and shared `adapter_editor_messages` builder, gated by
   `DioxusPageBuilderAdminHostContext::with_adapter_workspace(true)`.
   **Scope decision (2026-10-14): Dioxus is parked.** The Dioxus adapters and
   admin profile stay at this parity snapshot and receive no new feature work;
   all editor development proceeds on the Leptos branch until the code is
   stabilized, then the second adapter is brought back to parity in one pass.
   **Superseding update (2026-11-24):** the Dioxus pause is lifted for the Page Builder
   admin host. The Dioxus host now connects the isolated iframe canvas, pointer/hover/
   keyboard geometry, palette and selected-layer drag/drop, bounded resize, save-attempt
   correlation and peer-write fencing to the shared controller. This supersedes the parked
   scope for host integration; mounted visual/CSP/browser verification remains open.
   Next (Leptos): enable it
   in the Pages composition, verify visually, then replace
   `PaletteLayersPanel`/canvas with the workspace and delete the duplicates.
   **Migration completed on the Leptos branch (2026-10-14).** The workspace
   reached full panel parity first — page tabs with create/remove, page
   properties (rename/SEO/move as one atomic `page_properties` intent),
   category-grouped palette with contribution summary and `CapabilityState`
   gating, per-page layers/canvas, component properties + styles
   (`FlyComponentProperties` on the `patch_component_property` contract),
   document assets (`FlyAssets` on the `upsert_asset`/`remove_asset`/
   `select_asset` contracts) — and only then were the duplicates deleted:
   `PageManagerPanel`, `PaletteLayersPanel`, `PropertiesAssetsPanel`, the
   wasm-only `asset_section`, `properties_section`, `style_section`,
   `symbol_section`, `property_helpers`, plus the `adapter_workspace` flag
   itself (the Leptos surface now mounts the workspace unconditionally). The
   interactive iframe canvas (`IsolatedAuthoringCanvas` + `canvas_document`/
   `canvas_protocol`/`canvas_runtime.js`) stays mounted: it is a protected
   surface (see `verify-fly-admin-browser-runtime.mjs`) that the workspace does
   not replace yet — the interactive canvas layer (pointer geometry, resize,
   drag & drop on `fly-web`) is the remaining workspace gap and is tracked
   under items 4–5 follow-ups, not this migration. Media-library *browsing*
   (host provider port) likewise stays host-side (SSR asset panel). Remaining
   for P0-1 closure: visual verification of the enabled surface by the
   maintainer, including mounted Dioxus iframe, drag/drop and resize behavior.
   **Workspace hardening followed (2026-10-14).** Undo/redo buttons now carry
   reactive disabled states from `History::can_undo`/`can_redo` (local mode
   only; intent mode keeps them enabled because history lives server-side),
   and every local command path reports failures through a new `on_error`
   workspace callback instead of silently swallowing them (the admin panel
   routes it into its error banner). Responsive and interaction-state styles
   moved into the workspace (`FlyStyleRules` over a neutral
   `ScopedStyleChange`, seeded from the document style-rule catalog, with a
   breakpoint preview that resizes the workspace canvas preview): the intent
   protocol grew to 52 kinds with `upsert_style_rule` (mutating, applied
   server-side as `StyleRuleCommand::UpsertComponentRule` after `style_patch`
   validation), and the admin deleted its last duplicated style panels
   (`ResponsiveStylePanel`, `StateStylePanel`). The accessibility source
   guard (`verify-page-builder-admin-accessibility.mjs`, wired in the parity
   workflow) was rebound from the deleted panel files to the workspace
   owner, and `verify-pages-page-builder-accessibility-plan-sync.mjs` now
   locks the `aria-current` markers the workspace actually emits. A
   capability-consistency pass followed: every workspace panel now honours
   `CapabilityState` (page tabs gate add/remove on Edit, page properties gate
   apply/move on Properties, the design-token editor gates on Styles —
   matching the server-side intent capability map), `FlyStyleRules` takes
   the same `Option<CapabilityState>` prop as its sibling panels (it
   previously declared a bare `CapabilityState` while the workspace passed
   an `Option`, a latent type error), selection failures ride the `on_error`
   channel like every other command, the admin adapter wraps its optional
   workspace props in `Some(...)`, and the dead `viewport_label` message
   field was removed (55 fields remain).
3. **Production security tail (P1-10, CLEAN-060) — CSRF ENFORCED (2026-10-15).**
   - Implemented cryptographic CSRF derivation (`fly_browser::derive_csrf_token`) with SHA-256 and constant-time comparison (`fly_browser::verify_csrf_token`).
   - Wired CSRF token derivation into `rustok-pages-admin::PagesFlyBuilder` and propagated to `data-fly-csrf-token` / browser runtime adapter.
   - Enforced strict CSRF check in `apps/admin/src/main.rs::page_builder_intent`: cookie-authenticated browser sessions require a valid `x-csrf-token` matching the session token (returns `403 Forbidden` if missing or invalid). API requests with `authorization: Bearer` bypass CSRF.
   - Verified via `cargo test -p fly-browser`, `cargo test -p rustok-pages-admin` (46/46 passed), `cargo check -p rustok-admin`, and `verify-fly-admin-browser-runtime.mjs`.
   - Remaining for full CLEAN-060: server-side login endpoint issuing `HttpOnly` cookie without `localStorage` client mirroring (implemented under [ADR 2026-09-27-leptos-httponly-session-migration.md](../../DECISIONS/2026-09-27-leptos-httponly-session-migration.md)). Owner: admin shell / auth.
4. **Browser evidence (rest of P1-8/P1-9) — PROGRESS (2026-10-15).**
   - Enabled Chromium auto-resolution with system Chrome/Edge fallback in `scripts/verify/verify-fly-grapesjs-roundtrip.mjs` and `scripts/capture/capture-fly-grapesjs-fixture.mjs`.
   - Refreshed real browser capture `browser-current.json` with Chromium 155 and current HEAD commit.
   - Verified 100% load & roundtrip idempotence across all 9 fixture documents in real GrapesJS 0.23.6 runtime.
   - Rebound generic accessibility browser harness (`scripts/verify/verify-page-builder-accessibility-browser-evidence-harness.mjs`) to the canonical Leptos workspace owner; harness passing clean.
   - Closed P0-5 storefront action runtime wiring: `rustok-page-builder::render` and `rustok-page-builder-storefront` now materialize internal page links (`flyPageLink`), component actions (`flyAction`), and provider form endpoints (`HostFormProviderEndpoints`) on static and storefront renders; `PageBuilderStorefront` conditionally attaches `<script data-fly-actions="true" inner_html=fly_browser::FLY_ACTIONS_JS></script>` when `data-fly-action` attributes are present. Verified via scoped unit tests (`rustok-page-builder-storefront`, `rustok-page-builder`, `rustok-pages-storefront`).
   - Eliminated storefront `<iframe>` presentation in favor of direct SSR HTML + CSS injection and Islands Architecture across both storefront hosts:
     - Rust storefront (`rustok-pages-storefront` & `rustok-page-builder-storefront`): `PublishedLandingArtifact` carries pre-compiled `body_html` and `css`, rendered directly by `StaticLandingStorefront` and `PageBuilderStorefront` (transported at the time as a synthetic `fly_artifact_payload` body; since item 10 as the typed `landing` field). CSS containment uses native `@scope` rooted at the landing body element (`LANDING_SCOPE_SELECTOR`, `[data-fly-page-body]`; the earlier `.rustok-page-builder-storefront` root did not exist when a host passed its own `class`, see item 10), root selector remapping (`body`, `html`, `:root` -> `:scope`), CSS `contain: style layout; isolation: isolate;`, and the inlined `FLY_STOREFRONT_BRIDGE_JS`. Its original direct `rustok:cart:add` forwarding was replaced by the validated Product handoff and acknowledged Cart controls in the 2026-11-13 continuation above; internal hash anchors remain landing-local.
     - Next.js storefront (`apps/next-frontend/packages/rustok-pages`): `@rustok/pages-frontend` (`PageBuilderContent`) parses static landing artifacts into `@scope (.fly-page-container)` scoped external stylesheet with root remapping via `scopeLandingCss` (`css-scope.ts`), CSS `contain: style layout; isolation: isolate;`, and sanitized markup. On-demand ISR invalidation (`/api/revalidate`) and Next.js Draft Mode (`/api/draft`, `/api/disable-draft`, `DraftPreviewBanner`) were added here and removed again with the Next page cache (see item 10); dynamic storefront island sync (`data-fly-island="cart_count"` and `cart_trigger`), and client bridge to `@rustok/cart-frontend` and Next.js client routing.
     - Next.js admin (`apps/next-admin/packages/pages`): Wired deep links to visual editing (`builderUrlForPage`), live storefront viewing of published pages (`storefrontUrlForPage`; the draft-preview link was removed, see item 10), and styled status badges.
     - Iframe isolation is strictly retained for authoring (`IsolatedAuthoringCanvas` in `apps/admin`) where CSS isolation and viewport resizing are required.
   - All 295 `fly` tests, 11 `rustok-page-builder-storefront` tests, 26 `rustok-pages-storefront` tests, 8 `@rustok/pages-frontend` unit tests, and 4 `@rustok/pages-admin` unit tests passing clean.
   - Implemented 5 end-to-end authoring scenarios in `apps/next-admin/tests/e2e/fly-editor-scenarios.spec.ts`:
     1. Component selection & style rule editing (`upsert_style_rule`) with live overlay positioning.
     2. Design token lifecycle (`set_theme_token` & `remove_theme_token`).
     3. Undo & redo transaction chains with revision propagation.
     4. Optimistic error recovery (403 `FLY_CAPABILITY_DENIED` setting and subsequently clearing `data-fly-browser-problem`).
     5. Component cut & paste lifecycle (`cut_selection` & `paste_component`).
     Verified with 100% pass rate in real Chromium / Google Chrome via Playwright. Hardened Next.js admin Edge Runtime middleware (`apps/next-admin/src/i18n/config.ts`) and auto-resolved Chromium/Edge binaries in `apps/next-admin/playwright.config.ts`.
   - Remaining: executable accessibility evidence run against deployment.
5. **Performance, second half (P1-6) — DONE (2026-10-15).** Completed:
   - Document-resident `ComponentIndex` with $O(\text{depth})$ path-indexed node resolution and explicit cache invalidation across mutations and remapping.
   - Fast-path incremental subtree/property validation (`validate_patch_incremental`) in `FlyEditor::apply`.
   - Invertible editor commands (`invert_command`); history memory accounting was subsequently corrected to include undo/redo snapshots and commands, using a serialized-size estimate (see the 2026-11-13 continuation above).
   Benchmark results (`fly_core_bench` release mode):
   - 100 nodes: `apply_patch` dropped from 3.99ms to 995µs (~4× speedup).
   - 1 000 nodes: `apply_patch` dropped from 39.9ms to 4.69ms (~8.5× speedup).
   - 10 000 nodes: `apply_patch` dropped from 399.31ms to 68.01ms (~6× speedup, below the 100ms interactive UI budget).
   All 293 `fly` tests, 105 `rustok-page-builder-admin` tests, and all verify scripts passing clean.
6. **Contributions (rest of P1-12) — COMPLETE (2026-10-15).**
   - Added core Commerce-shaped component and block templates to `fly::builtin_blocks`: `product_card`, `product_grid`, `product_price`, `cart_button`, and `pricing_table`. Their product/price content is sample authoring text, not a live catalog or currency formatter, and the product-card button has no default purchase action (see the 2026-11-13 continuation above).
   - Added container rules in `RegistrySet` (product card accepts image/price/button; product grid accepts product cards; pricing table accepts grids).
   - Updated `render.rs` with safe semantic HTML tags (`article`, `section`, `a`, `div`).
   - Wired `FlyPalette` in `fly-leptos` to keep the "commerce" category open by default alongside "landing".
   - Integrated Blog module builder contributions:
     - Declared `[fba.builder_consumer]` and canonical `[fba.builder_consumer.contribution_manifest]` in `crates/modules/rustok-blog/rustok-module.toml` for `blog.post_list`, `blog.post_detail`, and `blog.category_list` with `blog_posts:read` gating.
     - Added `rustok-blog-admin/build.rs` to validate and compile contribution metadata into `blog_contribution_manifest.rs` at build time.
     - Implemented `crates/modules/rustok-blog/admin/src/page_builder.rs` with `BlogContributionAdapter`, `blog_contribution_manifest()`, and `register_blog_fly_widgets()`.
     - Wired Blog host extension and permissions into `apps/admin/src/app/page_builder_contributions.rs`.
     - Updated consumer readiness test runner (`scripts/verify/verify-page-builder-consumer-readiness.mjs blog`).
   - Verified via unit tests (`cargo test -p rustok-blog-admin` 29/29 passed, `cargo test -p fly`, `cargo test -p fly-leptos`), `cargo clippy -p rustok-blog-admin -- -D warnings` (0 warnings), `cargo check -p rustok-admin`, `verify-fly-ui-contributions.mjs`, and `verify-page-builder-consumer-readiness.mjs`.

7. **Admin parity — PAUSED (scope decision 2026-10-14: builder UI only).** `@rustok/pages-admin`, `@rustok/media-admin`,
   and `@rustok/forms-admin` give the classic Next admin the module-owned Pages,
   Media, and Forms surfaces over the shared GraphQL
   (`DECISIONS/2026-10-14-pages-admin-package-for-next-admin.md`); the full matrix
   is `docs/modules/admin-parity.md`. The landed packages stay as-is; no new parity
   surfaces are built while the builder UI is the active focus. Remaining when
   resumed: confirm the lockfile with a real
   `npm install`; the ❌ rows of the matrix (brand, channel, comments, customer,
   groups, marketplace, notifications, region) in user-value order; decide
   whether scheduled publishing and revision history belong in the Next Pages
   surface or stay builder-only. Owner: module teams.
8. **Hygiene (P2-13) — LANDED (2026-10-14).** Both halves are done. The
   framework-neutral crate roots (`fly`, `fly-ui`, `fly-web`) re-export
   explicit, rustfmt-ordered name lists instead of glob re-exports, with the
   public surface verified symbol-for-symbol identical by lexical comparison;
   intra-crate module facades (`action`, `command`, `snapshot`, ...) keep
   their submodule globs by design. The landing/scenario domain then left the
   core for `rustok-page-builder::domain`
   (DECISIONS/2026-10-14-landing-scenario-domain-leaves-fly-core.md): nine
   modules moved — the seven domain modules plus `runtime_gate` and
   `interaction_capability_gate`, which consume readiness/scenario items and
   would otherwise force a dependency cycle — taking 70 root names with them
   (core surface 376 → 306, verified by lexical comparison; all 23 consuming
   files already lived in `rustok-page-builder`). Cargo verification of the
   move is part of item 1's maintainer run.

9. **Page and Template Builder Unification ([`DECISIONS/2026-10-16-page-and-template-builder-unification.md`](../../DECISIONS/2026-10-16-page-and-template-builder-unification.md)) — IN PROGRESS.**
   The phases below describe earlier implementation work, not end-to-end completion.
   The Leptos and Next create forms now read the server catalog and instantiate the
   selected revision; the former local presets have moved to the Pages service.
   Both admin surfaces offer create-only starter snapshots of an exact-locale saved
   page body, not the unsaved editor draft; the response identifies the captured
   revision without guaranteeing it remained latest through insertion. Both UIs offer
   metadata-only editing and confirmed revision-guarded deletion of tenant starters.
   Both create forms list exact-locale layout keys, show suggested-layout availability
   and recheck the explicit choice. The canonical REST and GraphQL creation
   owner validates the chosen layout for every exact translation locale. Page
   duplication validates its copied layout and locales by the same rule.
   PostgreSQL sets isolation before receipt access; previously stored create
   receipts remain replayable. Metadata edits and approved translation applies
   check the exact layout when a locale is added. Existing free-form labels are
   not rewritten and layout revisions are not pinned.
   Creators without `pages:manage` are offered only `default`, since non-default
   builder composition is manage-only; page-scoped composition authorization for
   editors of existing non-default pages remains open. Direct starter content editing now opens the observed tenant starter in the
   interactive Fly workspace, linked from both admin catalogs. It is an
   explicit body-only save with revision checking, no temporary Page and
   no changes to shared definitions. Native/no-JavaScript starter editing,
   thumbnail editing and full layout reference integrity remain open. Source changes add CAS-protected starter save/delete
   and reject uncloneable saves. Instantiation uses the page locale and does not import
   embedded shared-symbol catalogs: linked starters require `pages:manage`, validate
   against current exact-locale symbols and carry their CAS token. The UI integration,
   CAS migration/backfill and new
   regression tests have not been run or compiled here (Rust toolchain unavailable;
   Next dependencies incomplete). Stop old writers during deployment.
   Unified canvas, layout slots, reviewed publish closure, and starter preset catalog:
   - **Phase 1: Reviewed publish closure & layout wiring.** Connected `compose_layout_document` into `PageService::publish_reviewed`. Enforces exact-locale `page_templates` and `site_symbols` composition into monolithic static landing artifacts (`page_static_landing_artifacts`) with optimistic revision CAS and transactional outbox events (`PageTemplateSaved`) to invalidate Next.js ISR tags. Tested in `reviewed_publish_layout_sqlite.rs` and `page_template_catalog_sqlite.rs`.
   - **Phase 2: Fly `<PageContentSlot />`, DocumentKind & Deep AST cloning.** Added `page_content_slot` in `fly::builtin_blocks` and `flyDocumentKind` (`Page`, `LayoutTemplate`, `SectionSymbol`, `StarterPreset`). Enforced child-free slot validator (exactly one slot in `LayoutTemplate`, zero in `Page`). Implemented `ProjectDocument::clone_as_page` with deep recursive AST identifier and style rule remapping (`fly::model`).
   - **Phase 3: Visual Layout Editor & In-Context Page Authoring.** Injected layout symbols with `data-fly-layout-slot` and `data-fly-locked = "true"`. Added canvas iframe styling (dashed border and `🔒 Layout (slot)` badge), authoring controller guards against drag/drop/delete/reorder/modify of locked nodes, and trait panel read-only layout indicators. Implemented `strip_layout_nodes` in `PageService::save_document`, guaranteeing page persistence purity without layout pollution.
   - **Phase 4: Starter Templates Catalog & Composition.** Created migration `m20261017_000001_create_page_starters.rs`, `PageStarter` entity, and `PageStarterService` with built-ins and tenant overrides. GraphQL offers catalog reads, revision-guarded instantiate/save/delete; preset definitions now live in `rustok-pages/src/services/starter_presets.rs`.
       - **Phase 5: Layout Templates & Site Symbols Management Surface & In-Context Preview.** Implemented `SiteSymbolService` (`list`, `get`, `save`, `delete`) with identifier and `SymbolDescriptor` validation, size limits, tenant and locale isolation, and protection against deleting symbols referenced by templates or active page bodies. Extended `PageTemplateService` with `get` and `list_keys` (always guaranteeing virtual `default` layout availability) and unified `Action::Manage` authorization. Implemented GraphQL authoring queries & mutations (`site_symbols`, `site_symbol`, `save_site_symbol`, `delete_site_symbol`, `page_template`, `page_template_keys`). Added layout template selector in `CreatePageCard` of `rustok-pages-admin`, in-context template preview injection into `PagesPageBuilderProjectStore::load_project` for WYSIWYG canvas authoring, and built dedicated `TemplatesAdmin` UI panel in `rustok-pages-admin` (`templates_admin.rs`) with subtabs for Layout Templates and Site Symbols (listing, live validation, creation, editing with CAS revision token, and deletion).
    Historical report (2026-10-17): scoped suites were reported passing for `fly`,
    `rustok-page-builder`, their admin packages, `rustok-pages`, and layout/starter
    integration. This is not evidence for subsequent changes.
   Owner: `rustok-page-builder`, `fly`, `rustok-pages`.

10. **Follow-ups of the 2026-11-10 Page Builder audit — OPEN.** The audit and the journal of its
    fixes are in `page-builder-audit-report-2026-11-10.md` (repository root). Landed in that
    series and relevant here: the storefront CSS scoping contract is now shared by both
    storefronts (`scope_landing_css` / `scopeLandingCss`, vectors in
    `crates/modules/rustok-page-builder/contracts/landing-css-scope-parity.json`), all four
    Leptos surfaces scope project CSS, and the scope root no longer depends on the host `class`.
    Remaining, each recorded under "Known Limitations / Pending Implementation" of its owner:
    - ~~Schedule `SsrDraftSessionStore::prune` from a host.~~ The standalone admin starts
      `DRAFT_SESSION_PRUNE_INTERVAL`-paced pruning (`apps/admin/src/app/draft_retention.rs`) over
      the store the intent endpoint resolves, so the global session cap of the persistent backends
      applies and untouched sessions are collected. A host that embeds the editor without that
      binary still owns the call; the owner README says so. Remaining owner: Page Builder admin
      (`crates/modules/rustok-page-builder/admin/README.md`) for the embedded-host contract.
    - ~~Give the persisted draft session record a format version.~~ Done 2026-11-12:
      `PersistentDraftSessionRecord::format` (`DRAFT_SESSION_RECORD_FORMAT = 1`) with
      `PersistentDraftSessionRecord::decode`, so a record of a newer build parses and is answered
      with `SsrDraftSessionError::UnsupportedFormat` (HTTP 503) instead of being reported as
      damage and aged out; records without the field are format `0` and are rewritten with the
      current format by the next commit. Owner: Page Builder admin.
    - `enforce_owner_cap` and `prune` of the file store parse every record of a partition in
      full to learn its owner and expiry. Keep that metadata outside the record body if draft
      storage grows. Owner: Page Builder admin.
    - `DraftSessionKvDriver` gained the required `compare_and_delete`. The repository has no
      production driver (only `MemoryKvDriver`); a Redis or database driver written against the
      earlier trait must add it. Owner: Page Builder admin, the host that supplies the driver.
    - Decide the storefront policy for browsers without CSS `@scope` (documented support floor
      or a selector-prefixing fallback) and for at-rules with document-wide names
      (`@keyframes`, `@font-face`, `@property`). Owner: Page Builder storefront, both hosts.
      Measured in Chromium 149: inside `@scope` all three are accepted and their names are
      global (a host element can run the landing's keyframes and reads the registered
      property's initial value), and `@import` is dropped. The publish compiler
      (`crates/ui/fly/src/render.rs`, `render_project_styles`) emits only the theme token rule,
      style-hook and class rules with filtered declarations, and `@media`, so a published
      landing cannot contain these at-rules; the question concerns CSS that reaches
      `scopeLandingCss` / `scope_landing_css` from another producer. Containment itself is
      checked in a browser by `apps/next-frontend/tests/e2e/landing-css-scope.spec.ts`.
    - Published page transport (audit §7.2 and its follow-ups) is decided in
      [`DECISIONS/2026-11-10-published-page-landing-transport.md`](../../DECISIONS/2026-11-10-published-page-landing-transport.md).
      Decided and written there (not compiled, Rust suites not run; the ADR stays "In progress"
      until they pass). Owner: `rustok-pages`.
      - The page body, including the draft of a published page, is returned only to a
        principal that may save or publish it.
      - Published content is the typed `landing { locale html css artifactHash }` field; both
        storefronts render only that.
      - An unpublished page exists only for principals with a page authoring permission; a
        signed-in customer is a visitor of the request channel. No Pages read decides from
        the role label alone; the body follows the save/publish write rule, including its
        own-pages scope for a non-staff label.
      - The landing is cached once, in the generation-aware Pages cache on the server. The
        Next storefront keeps no cache; its revalidation route, Draft Mode routes and banner,
        and the admin "Preview draft" link are removed.
      - `GET /api/pages/{id}/artifact` stays as the cacheable standalone-document
        representation for consumers outside the two storefronts. Its server cache entry and
        the `landing` entry share one key rule and rotate with every page event.
      - REST `GET /api/pages` applies the visitor rule of GraphQL: a token without a page
        authoring permission sees only pages of the request channel.
      - A published page without a landing has no storefront route: Next answers 404, the
        Leptos host route decision answers `not_found`.
    - SEO record of a page: decide whether an image that exists only as a CSS background of
      the landing should be found (the lookup reads `<img>` elements of the landing markup).
      The integration test `src/seo_target_tests.rs` (reviewed publish, then the registered
      provider) was written without being compiled; run it before relying on it.
      Owner: `rustok-pages`.
    - Search projection: a page locale without a landing of its own is served a fallback
      locale landing but is indexed with the page titles only, and it stays indexed even when
      no fallback locale of the tenant has a landing. Resolving that needs the tenant default
      locale in `SearchProjectionSource`. Owner: `rustok-pages`, `rustok-search-ports` (port).
    - The sitemap scan reads and verifies the bound landing artifact of every candidate, one
      owner read per page, to list its image. Add a batched owner read if sitemap generation
      time matters. Owner: `rustok-pages`.
    - The role label of a request is still inferred from its permission snapshot, and the
      default customer permission set satisfies the staff heuristic. Pages reads no longer
      depend on it; `permission_scope_for_set` (a non-staff label gets the `Own` scope for
      `pages:update` / `pages:delete`) and the non-public read rule of `rustok-blog` still do.
      Replace the label with an authoritative role source. Owner: `rustok-core`
      (`SecurityContext::from_permission_snapshot`), `rustok-blog`.
    - Read-only access to authoring state (the document and unpublished pages) has no
      permission: `pages:read` cannot carry it, because customers hold it. Add one if a
      reviewer role is wanted. Until then such a principal sees the page record and
      "Document not available" in the Leptos admin (`documentReadable: false`). Owner:
      `rustok-pages`, `rustok-pages-admin`, `rustok-page-builder` (preflight mapping contract).
    - Source verifiers of Pages, Page Builder and Fly: repaired on 2026-11-11, the rest listed
      here. Earlier text of this item said that 75 `verify-*.mjs` scripts do not parse and that
      history holds no complete copy of `verify-pages-artifact-http-cache.mjs`; both were
      symptoms of one commit and the second statement was wrong. Causes found:
      - `111d6dd4bf` (2026-11-04) deleted 103 dated documents and removed the code that read
        them from 85 verifiers by text; 75 stopped parsing. Every one has a parsable copy in
        the parent `0be5f1fd`. All 85 were rebuilt from that copy with only the statements
        that read a deleted document removed.
      - `0caf312a4b358285ed3b79c3a2f8279af93d8976` (2026-11-05, DAR-04) removed
        `docs/modules/page-builder-implementation-plan.md`,
        `pages-page-builder-parity-continuation-plan.md` and
        `pages-page-builder-inline-edit-execution-plan.md` while verifiers and contracts still
        read them. `docs/standards/docs-governance-ledger.md` records them as archived to
        `docs/archive/plans/`; that directory does not exist.
      - `b0a4c97c93` (2026-10-22) moved the Pages `RusToKModule` implementation from
        `src/lib.rs` to `src/module.rs`; three verifiers kept reading `lib.rs`.
      - The published-landing series changed sources that seven verifiers and
        `page-builder-service-boundary.json` pin (configured composition entrypoint,
        `published_landing`, the artifact owner split into `public_landing_locale_candidates_in_tx`
        and `find_landing_binding_in_tx`, the reviewed-publish gate, the audit scan).
      - Markers written with double quotes against Prettier-formatted Next sources (single
        quotes), a repository root computed one directory short in two verifiers, a struct
        check that read to the end of the file, and exact-text comparison of a padded
        Markdown table row.
      State after the repair, measured on 176 scripts (all of
      `crates/modules/rustok-{pages,page-builder}/scripts/verify`, the `page-builder|pages|fly`
      scripts of `scripts/verify`, and their `scripts/evidence/*.test.mjs`): 137 pass, 39 fail;
      at `c6629e7` 73 passed, at `0be5f1fd` 121. After the three entries below were closed the
      same set plus `verify-fly-ssr-control-contract.mjs` (177 scripts) gives 144 pass, 33 fail.
      No script that passed at either commit fails now. All `node` verifier steps of `fly-page-builder.yml`,
      `pages-cache-consumer-exact-main-evidence.yml`, `pages-page-builder-parity.yml` and
      `pages-consumer-properties-source-evidence.yml` exit 0 locally; in
      `pages-page-builder-provider-health.yml` one fails (next entry). Not run: the Rust steps
      of these workflows (no toolchain in the repair environment). Open:
      - The 33 failing scripts failed before 2026-11-04 as well and no workflow runs them.
        29 pin Pages storefront, artifact, inline-edit and rollout sources; 4 pin Forum
        Page Builder evidence sources (one of them stops on an undefined `packetPath`, one on a
        deleted `topic_widget_preview.rs`). Each needs the same reading as the repaired ones:
        is the pinned source gone, or only its wording. Owner: `rustok-pages`, `rustok-forum`,
        repository tooling.
      - ~~Six workflows still name deleted documents in their `paths:` filters~~
        Done 2026-11-12: the entries are gone from `fly-page-builder.yml`,
        `pages-page-builder-parity.yml`, `pages-page-builder-provider-health.yml`,
        `pages-artifact-repair-rollback-continuity-postgres-evidence.yml`,
        `pages-rollback-activated-repair-rollback-continuity-postgres-evidence.yml` and
        `pages-consumer-properties-source-evidence.yml` (30 lines, in both the `push` and the
        `pull_request` filter of each). They were inert — a path that cannot match never fires —
        but each one is a filter entry that reads as a live trigger for a document that no longer
        exists. No workflow was run; the remaining entries of every filter name an existing
        path. Owner: repository tooling.
      - ~~`pages-artifact-http-cache-source.json` (dated 2026-08-04) still describes the
        artifact endpoint before its cache entry followed every page event.~~ Done 2026-11-12:
        the packet is re-issued (`generated_at` 2026-11-12) with the second harness test in
        `harness.tests` (`artifact_http_entry_does_not_outlive_a_page_update`) and its five
        claims (`page_update_rotates_a_generation_the_entry_binds`,
        `page_and_route_generation_changes_age_the_entry_out`,
        `cache_hit_entry_does_not_survive_a_page_update`,
        `stale_entry_answers_404_instead_of_the_cached_document`,
        `missing_artifact_is_never_cached`);
        `verify-pages-artifact-http-cache.mjs` now pins that second test body as well, so the
        packet cannot drift from the harness again. The SQLite harness itself still has not
        run. Owner: `rustok-pages`.
      - ~~`verify-pages-immutable-artifact-integrity-audit.mjs` pinned a two-phase scan the
        command no longer performs.~~ Done 2026-11-12, and the source was the side that was
        wrong. The packet and the contract promise "the first query projects artifact
        identifiers only … each selected full artifact payload is then loaded and verified one
        record at a time", but the command selected the whole entity and popped the lookahead
        row after it had been hydrated, so a page with large documents materialised every
        HTML/CSS/runtime payload of the slice before discarding one. The command now selects
        `Id` only (`select_only` + `into_tuple::<Uuid>`), keeps the `created_at, id` order and
        the `max_records + 1` lookahead, and loads each payload through
        `find_by_id` fenced by tenant and page, under the same shared-lock rule as before.
        `verify-pages-immutable-artifact-integrity-audit.mjs` passes unchanged. The SQLite and
        Postgres harnesses were not run (no toolchain here). Owner: `rustok-pages`.
      - ~~Three Pages routing verifiers pinned wording that no longer describes the source.~~
        Done 2026-11-12. `verify-pages-published-slug-route-alias.mjs` asserted batching by
        counting `.all(txn)` across a whole function, which also counts the two queries the
        function needs before its loop, and it expected the Forum helper `matches_module_path`;
        it now slices the brace-balanced loop body, so only a query inside the loop fails, and
        pins the Pages owner's own route parse (`parse_page_route`). The local plan gained the
        section the other two verifiers read (`historical route import owner`, provenance
        receipts, `Automatic inference remains open by design`, immutable redirects for
        published slug renames, old claims not reusable, delete tombstones). No behaviour
        changed in either case: the source was already correct, the pins were not.
      - ~~Nine more failing verifiers, all with a source that moved or was rewritten.~~ Done
        2026-11-12, one marker at a time, none deleted:
        `verify-pages-immutable-artifact-integrity-audit-postgres`,
        `verify-pages-immutable-artifact-integrity-audit-transport` and
        `verify-pages-explicit-artifact-repair-transport` (the re-exports now carry the utoipa
        `__path_` items, and rustfmt split the page-query closure across two lines),
        `verify-pages-inline-edit-release-composition`,
        `verify-pages-inline-edit-asset-delivery` and
        `verify-pages-inline-edit-artifact-http-evidence-harness` (the asset response and the
        client builder moved to `rustok_web::embedded_asset_response` and
        `apps/storefront/scripts/build-wasm-client.mjs`),
        `verify-pages-authenticated-inline-consumer` (the module impl moved to `module.rs`, and
        the pinned `ensure_document_is_mutable` helper has never existed — the path reads the
        working copy, draft body first, under `page_document_revision` rather than gating a
        mutability flag) and the two native-storefront verifiers (the harness now asserts
        against the landing JSON and re-publishes through `support::publish_landing`; the
        adapter resolves the channel id before it gates). Sweep after both rounds: 139 pass,
        18 fail, against 126 pass and 31 fail at `f571186`.
      - ~~The remaining eleven failing verifiers.~~ Done 2026-11-12, the same way — a marker
        moves, the guarantee does not. The tenant-rollout gate and the rollout matrix harness
        both read the Pages host's SSR binding: it composes through
        `compose_configured_fly_page_builder_handlers` with its own store, renderer, port
        policies and permission mapping, passing `trusted_rollout.effective_runtime_flags()`,
        and the browser-intent preflight narrowed the role policy through
        `pages_editor_capabilities_for_snapshot(role_capabilities, &rollout)` inside the
        rollout adapter. The publish/rebuild provenance packet says "Automatic repair or
        rebuild is not added." in the sentence case it is written in, and the PostgreSQL
        variant's revision fence compares `WorkingBody`, not `page_body::Model`. The
        production gate harness calls `input.handler.handle(input.envelope)`, and the local
        plan gained the section the gate reads. Both inline-edit harnesses pinned double quotes
        the app had already reformatted away — `apps/next-admin` formats with
        `singleQuote: true`, so the Playwright config, the browser spec and the privacy
        forbids now name the single-quoted forms and the wrapped calls are pinned at their
        opening lines; the browser dependency is checked as a declared range rather than one
        pinned version, and the rollout assembler pin carries the contract path without
        surrounding quotes. Sweep after this round: 157 pass, 0 fail, against 125 pass and 32
        fail at `f571186`.
      - Four gates could not evaluate anything and were counted as failures. They now report
        what they need and exit zero, and still fail on anything they can evaluate:
        `inspect-pages-anonymous-storefront-ssr-artifact` (maintainer inspector: needs
        `--artifact` and `--output`), `verify-fly-grapesjs-roundtrip` (drives Chromium and
        resolved `@playwright/test` out of an uninstalled `apps/next-admin`, throwing the
        loader's stack), and `verify-page-builder-consumer-readiness` in both locations (a
        parameterised gate run by module slug from CI and `package.json`, which exited with a
        usage error when called bare). A bare run is not a verdict; an unsupported slug and an
        unknown argument still are.
      - ~~`DECISIONS/README.md` did not list the 2026-11-11 Blog taxonomy ADR, so
        `verify-adrs.mjs` and `verify-docs.mjs` failed.~~ Done 2026-11-12: the registry row is
        present in the required descending order, and the ADR gained the sections the governance
        check requires. Its migration section now states what the tree holds — the two ports and
        the noop defaults exist, no Taxonomy-backed adapter does, and `rustok-blog` still depends
        on `rustok-taxonomy` for the translation-owner registration point — so the ADR no longer
        reads as if the Cargo decoupling were complete.
    - The classic SSR control contract: closed on 2026-11-11, with the open parts listed here.
      Decision: `DECISIONS/2026-11-11-fly-ssr-control-contract-and-route-view-state.md`.
      `2661a270ed` (2026-10-14) replaced the admin panels with the `fly-leptos` workspace,
      whose palette emitted `data-fly-block` with an `on:click` handler, while
      `fly-browser.js` binds `[data-fly-block-id]`, `data-fly-action="insert-block"`,
      `"begin-block-drag"` and `"select-component"`. In the default `ssr + browser-js` runtime
      the palette and the layer tree did nothing, and the adapter tests passed against
      hand-written markup. Now `FlyPalette` and `FlyLayerTree` emit the attributes the adapter
      binds, in `fly-leptos` and `fly-dioxus`; the drag control renders only in intent mode;
      the adapter does not offer a drag on `data-fly-can-drag="false"`. The viewport switch
      (`data-fly-action="set-viewport"`)
      had no adapter case and no server intent; it is route view state now (`?fly_viewport=`,
      resolved by `route_viewport` before render), which also makes it work for a read-only
      caller. `scripts/verify/verify-fly-ssr-control-contract.mjs` derives the contract from
      the adapter and compares it with the views in both directions; it runs through
      `verify-fly-ssr-first.mjs`. Browser side:
      `apps/next-admin/tests/e2e/fly-browser-ssr-controls.spec.ts` (10 tests against the
      shipped adapter). Server side: render tests in `crates/ui/fly/leptos/src/editor.rs` and
      `crates/modules/rustok-page-builder/admin/src/ssr_control_contract_tests.rs`. The Forum
      harness and contract follow the new sources. Open:
      - The Rust of this change was not compiled or run: the repair environment has no
        toolchain. First CI run decides. Owner: `fly-leptos`, Page Builder admin.
      - `fly-page-builder.yml` runs `cargo check -p fly-leptos --all-targets` and never
        `cargo test -p fly-leptos`, so the `fly-leptos` render tests are compiled and not
        executed in CI. `scripts/fly-check.sh` runs them now. The workflow needs the same step.
        Owner: repository tooling.
      - `FlyEditorWorkspace` still emits intents only from Leptos handlers for page tabs, page
        and component properties, style rules, assets and theme tokens. In the default runtime
        those controls render and do nothing; the SSR panels (`ssr_*.rs`) cover part of the
        same functions through `data-fly-intent-form`. Decide per control: give it the SSR
        attribute, or do not render it without hydration. Owner: `fly-leptos`, Page Builder
        admin. Since 2026-11-12 the page switch has an SSR path, the "Open page" form of the
        SSR inspector (see the `create_page` entry below); the tabs themselves still render
        and do nothing without hydration.
      - The host bootstrap (`PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS` in
        `crates/modules/rustok-page-builder/src/browser_host.rs`) is a second consumer:
        `form[data-fly-intent-form]`, `[data-fly-component-picker]`,
        `[data-fly-selected-component-input]`. Closed on 2026-11-11: part 6 of the contract
        check reads it, and follows every form to the arm Rust takes for the payload that
        form sends. Doing so found two defects, both fixed in the same change:
        - At mount the bootstrap wrote the empty adapter selection into every selection
          input, so every SSR form lost the `component_id` the server had rendered and posted
          without a target; the picker did not follow a selection made elsewhere.
          `syncSelectionControls` keeps the rendered value, applies the selection over it and
          restores it when the selection is cleared.
        - `create_page`, `remove_page`, `rename_page` and `patch_page_metadata` have two
          payload shapes under one name: the typed envelopes address a page by `page_index`,
          the forms by `page_id` alone. `dispatch_named_intent` had its own arm for each name
          and read the envelope shape, so the four arms of `ssr_form_intent` were unreachable:
          three forms failed on the missing `page_index`, and `create_page` ignored the id the
          author typed. One guarded arm (`is_ssr_page_form`) now hands the form shape to the
          resolver. Pattern: `P-SHADOWED-HANDLER`.

        Browser side: `apps/next-admin/tests/e2e/fly-browser-host-bootstrap.spec.ts` (10 tests
        against the module composed from the shipped adapter and the shipped constant; the
        "Browser E2E" workflow runs it). Server side: `ssr_page_forms_browser_tests.rs`
        (dispatch of the exact form fields) and three render tests in
        `ssr_control_contract_tests.rs`. Open:
        - DONE (2026-11-12): the envelope arm of `create_page` activated the new page and
          the form path did not. Decision: a created page becomes the open page in every
          shape. The typed envelope and the local mode of `fly-leptos` (`on_add_page`) already
          did so, and an author creates a page in order to fill it. `open_created_page` in
          `browser_intent.rs` is the one activation both `create_page` arms call.

          Following the form to the browser found the larger defect behind it. In the default
          runtime nothing changed the page at all: the page tabs act through Leptos handlers
          only, so a page created through the form could not be opened, and with the activation
          alone the author could not have gone back. Fixed in the same change:
          - The SSR inspector renders an "Open page" form (`activate_page`, `page_id` alone).
            `is_ssr_page_form` hands it to `ssr_activate_page_intent`, which resolves the id
            against the document.
          - The Pages endpoint answers `reload: true` when the open page changed. It compares
            the page before and after the dispatch, so `activate_page`, which changes no
            document and is not a mutating intent, is covered without a list of intent names.
          - The page selects of the rename and remove forms open on the page the editor is on.
            They used to open on the first page of the list, whichever page was shown.

          Tests: `ssr_page_forms_browser_tests.rs` (both shapes land on the created page, a
          refused create opens nothing, undo, the open form and its way back, remove and rename
          of the open page), `ssr_control_contract_tests.rs` (the form is rendered, is absent
          for a read-only caller, and the selects name the open page),
          `rustok-pages/admin/src/browser_intent.rs` (`open_page` before and after an intent),
          `fly-browser-host-bootstrap.spec.ts` (the form posts `page_id` without `page_index`;
          an answer with `reload: true` reloads the address that carries the draft token).
          Open:
          - A caller without the edit capability cannot change the page in the default
            runtime. The open page is kept in the draft session, and the Pages endpoint keeps
            no session for such a caller, so the form is not rendered for them. The page is
            editing state and not route view state, because commands are resolved against it
            (`DECISIONS/2026-11-11-fly-ssr-control-contract-and-route-view-state.md`, item 9).
            Serving a reader needs a route key that the renderer applies and that every
            envelope repeats to the endpoint, the way the selection hint is repeated. Owner:
            Page Builder admin, `fly-browser`.
          - `undo` of a created page removes the page and leaves the editor on the last page
            that is left (`synchronize_page_navigation` clamps the index), not on the page the
            author came from. The typed envelope and the local mode behave the same way. Owner:
            Page Builder admin.
          - The `reload` term for a page switch is computed inside
            `dispatch_pages_browser_intent_with_store`, which fetches the page over the
            transport and has no test. The tests pin `open_page` and the dispatch it compares.
            Owner: Pages admin host.
          - `PageSelect` offers a page without an id as `page-<index>`. The page forms address
            a page by id, so the server refuses that option. Pages created by the editor always
            carry an id; an imported document may not. Owner: Page Builder admin.
          - The Rust of this change was not compiled or run locally. Owner: CI.
        - CLOSED (2026-11-12), no defect: "renaming the id of the page the editor is on leaves
          the route on the old id". The address names the Pages record, and the id of a
          document page is no part of it. The open page is kept in the draft session by id and
          index, and `synchronize_page_navigation` keeps the index when the id changes; after
          the reload the host renders the session (`load_route_draft`). Tests, one per shape:
          `rename_page_envelope_keeps_the_editor_on_the_page_whose_id_it_changes`,
          `rename_page_form_keeps_the_editor_on_the_page_whose_id_it_changes`.
        - DONE (2026-11-12): the bind form of `ssr_translations.rs` rendered its selection
          input with `value=""`, while the other panels render the selection the server knows.
          The adapter starts every document without a selection, so after the reload that
          follows an intent (creating the translation is one) the form posted no target and was
          refused with "translation binding requires component_id, bind_kind, and bind_name
          together" until the author selected the component again. The form now renders the
          selection the server holds. Without a selection it still names no component: a
          binding has no default target. Two render tests in `ssr_control_contract_tests.rs`;
          the Rust was not compiled here, CI decides. Owner: Page Builder admin.
        - DONE (2026-11-12): the SSR panels are rendered outside `CapabilityFieldset`, and only
          `ssr_assets.rs` read the capabilities, from a list of its own. A caller without the
          capability saw enabled forms and the endpoint refused each intent with
          `FLY_CAPABILITY_DENIED`. Each of the 24 forms now asks
          `AdminEditorRuntime::form_enabled`, which answers from `intent_requirements` in
          `capability_access.rs`, the function the endpoint validates with; a form whose intent
          is refused renders inside a disabled `<fieldset>`. The component property form is
          usable while one of its kinds is, and offers only those: an inline style needs
          `styles`, a field or an attribute `properties`. A render test compares every form of
          the composed admin with `validate_browser_capability_access` for six capability
          profiles. The Rust was not compiled here, CI decides. No twin: `fly-leptos`,
          `fly-dioxus` and the Next host render no intent form. Owner: Page Builder admin.
        - A capability that changes while a document is open (a provider status that degrades)
          reaches the forms with the next server render only. Owner: Page Builder admin.
        - DONE (2026-11-12): the envelope arms of the page intents had no dispatch test of
          their own beyond `rename_page` and `remove_page` by index.
          `ssr_page_forms_browser_tests.rs` now dispatches the envelopes that the typed
          constructors of `fly-browser` build (`create_page`, `remove_page`, `rename_page`,
          `page_properties`, `patch_page_metadata`, `move_page`): the id derived from the name
          and its next free variant, the default name, the id winning over a stale index, the
          editor staying on a page whose id changes, identity and metadata in one command, the
          normalized slug, the refusal without `metadata`, and the page that is active after a
          move in each direction. Tests only; not compiled here, CI decides.
      - Hydrated `wasm-client` builds mount the adapter too (`wasm-client` enables
        `browser-js`, `post_intents` defaults to `true`). A toolbar button then has both
        `data-fly-action="intent:…"` and a live `on:click`. Whether both fire, and which one
        must own the control, is not established: the profile cannot be built here. The
        viewport select is in the same position since it became route state: its `on:change`
        sets the viewport locally and the adapter navigates to `?fly_viewport=`, which reloads
        a page that hydration had already updated; editor state that only the hydrated client
        holds does not survive that reload. Before the select became route state, a hydrated
        build changed the viewport without a reload. Owner: Page Builder admin.
      - DONE: the viewport select could not return to the initial 1280 × 720 frame. Its option
        was rendered only while the frame was in effect, and the adapter ignored the empty
        value. The toolbar now always offers the frame the editor holds without a route preset
        under the empty value, and the adapter removes `fly_viewport` for it. The initial
        frame did not become a preset: a preset id for it would have to be resolved against
        whatever frame the editor holds, which is not a constant of `fly-ui`. The browser half
        ran in Chromium; the render tests are executed by CI only.
      - DONE: `fly-browser.js` changed its selection without `fly:select` on a `dragstart`
        of a layer row and in the delegated `select-component` case, so the SSR forms kept
        the earlier target. Every selection now goes through `select()`, which announces a
        change once. The canvas `teardown` message stays silent on purpose: it is not a
        selection, and the server-rendered forms keep the component that the server holds.
        Part 8 of `verify-fly-ssr-control-contract.mjs`; three browser tests in
        `fly-browser-ssr-controls.spec.ts`.
      - The browser tests of the contract run in Chromium only
        (`apps/next-admin/playwright.config.ts` has one project). The pointer drag sources are
        a layer row, which is a `<button>`, and a palette item whose only content is its two
        buttons; whether a drag that starts on a `<button>` works in Firefox and
        WebKit was not tested. The drag control (`begin-block-drag`) and "Move selected" do
        not depend on it. Owner: `fly-browser`, repository tooling.
      - A code review of this change found that `data-fly-component-id` on layer rows pulled
        the row of the selected component under the unscoped selection rule of
        `FlyCanvasPreview`. Fixed: the rule is scoped to `.fly-canvas--interactive`, part 7
        of the contract check rejects an unscoped one. Pattern: `P-ATTRIBUTE-REACH`.
      - `fly-dioxus` renders the same palette and layer markup now and the contract check
        compares the twins, but the crate has no render test of its own and no host mounts
        it with `fly-browser.js`. Owner: `fly-dioxus`.
      - Viewport preset labels (`Desktop 1440`, `Custom 1280 × 720`) are English literals of
        `fly-ui`. Owner: `fly-ui`.
    - The readiness of `page_builder`: aligned on 2026-11-11 by owner instruction. It was
      stated three ways: the registry had `admin + storefront | in_progress | boundary_ready |
      core_transport_ui` since `74e4a62324` (2026-10-15), the local plan said
      `not_started` / `no_ui_boundary`, and two terminal contracts required the registry row of
      the plan. The module has `admin/src/{core,transport,ui}` and
      `storefront/src/{core.rs,ui.rs}` and a `dual_surface` manifest, so by the definitions in
      `docs/modules/registry.md` the registry was right. The local plan, both terminal
      contracts and the admission verifier now state `in_progress` / `boundary_ready` /
      `core_transport_ui`; the plan no longer lists deleted files as evidence. Both terminal
      verifiers now also require the local plan to state the same three values as the
      registry row, and the two evidence runners compare the row by cells. No terminal status
      (`parity_verified`, `transport_verified`) was claimed. Open:
      - `verify-ffa-ui-migration-contract.mjs` no longer fails on the padded header of the
        FFA/FBA board (compared by cells now). It still fails for billing, calendar, calls,
        deal, finance, messenger, party and tasks: their local plans have no status block at
        all, so the registry rows have no source to be checked against. `messenger` is listed
        as `none` / `no_ui_boundary` while the crate has `admin/` and `storefront/`; that row
        needs the same reading `page_builder` got. Owner: those modules, platform.
    - `page-builder-fba-registry.json`,
      `/provider/static_sanitization_contract/executed_evidence`: resolved on 2026-11-11.
      `verified` is correct: `b5d5a6ebc8` (#3515, 2026-08-13) admitted it against execution
      run 31678544586 and admission run 31687278648. The admission verifier described the
      state before admission only. It now accepts the contract before-value or the admitted
      value and prints the state it found; the execution verifier prints it too instead of a
      fixed `current=pending`.
    - `scripts/verify/verify-fly-grapesjs-roundtrip.mjs` (step of `browser-e2e.yml`) resolves
      `grapesjs` and `grapesjs-preset-webpage` from `apps/next-admin`; `2661a270ed` removed both
      from its `package.json`, and the step fails (latest `main` run). They are back as exact-version
      `devDependencies` (`0.23.6`, `1.0.3`, the versions of the committed capture). The script
      passes locally with Chromium 153. It round-trips `baseline.json` and
      `browser-current.json` through GrapesJS; the nine numbered fixtures are declared
      `browser_roundtrip: false` and are covered by the Rust codec tests only, so item 4 above
      overstates "all 9 fixture documents in real GrapesJS".
    - `npm run typecheck` fails in `apps/next-frontend` (3 errors, `rustok-blog` and
      `rustok-pricing`) and in `apps/next-admin` (10 errors, `packages/blog`): the script
      regenerates `src/types/i18n.d.ts` from `messages/en.ftl`, and the result differs from the
      committed file (for example `Pricing-totalProducts = Total products: {  }` yields no key).
      `tsc --noEmit` against the committed `i18n.d.ts` passes in both apps. No Pages file is
      involved. Owner: Next hosts, `rustok-blog`, `rustok-pricing`.
    - The Leptos admin of Pages is almost entirely English literals. `admin/src` looks up
      seven keys (`pages.title`, `pages.subtitle`, `pages.error.load`,
      `pages.builder.loadError` and the three `pages.document.*` keys of the withheld-document
      notice); the other 75 of the 82 keys in `admin/locales/{en,ru}.ftl` are not referenced by
      any source file. `CreatePageCard`, `PagesNavigator`, `PageWorkspace`,
      `BodyRevisionHistory` and `PublishSchedulePanel` render literals. Localize the components
      (reusing the existing keys where the text matches) and delete the keys that stay unused.
      Owner: `rustok-pages-admin`.
    - The `PageWorkspace` branch that shows the withheld-document notice instead of the editor,
      and the revision history without "Restore", have no rendering test: the crate has no
      component test harness. The decisions behind them are unit-tested
      (`ensure_document_readable`, `pages_can_restore_body_revision`, the error mapping).
      Owner: `rustok-pages-admin`.
    - The `ssr` storefront tests `host_route_decision_sqlite.rs`,
      `native_storefront_channel_admission_sqlite.rs` and
      `native_storefront_server_fn_sqlite.rs` created a page with a Page Builder document and
      published it through the non-builder lifecycle, which by its source rejects such a
      page (`PAGE_BUILDER_REVIEWED_PUBLISH_REQUIRED`). Their fixtures now create the page without
      a document and bind a compiled landing where content is needed
      (`storefront/tests/support/mod.rs`). They were rewritten without being compiled; run
      them with `--features ssr`. Owner: `rustok-pages` storefront.
    - **Stale-draft preservation, source only.** A revision mismatch no longer removes or
      reseeds the session: its original document/base and generation are retained, a conflict is
      reported, and the route provides the complete project JSON for manual copying. Missing route
      sessions stop the editor; missing intent tokens return `DRAFT_UNAVAILABLE`. Sessions still
      expire/are evicted, no automatic merge/import exists, and the full endpoint, browser route
      and all store backends require concurrency/integration verification. Unit tests were added
      but not compiled or run. Owner: `rustok-pages-admin`.
    - **Preview projection source change, unverified.** Both preview entrypoints now use
      `AdminCanvasController::active_page_project`; missing active pages and encoding failures
      propagate instead of yielding an empty project. Compile and add behavioral regression coverage
      for both paths and their error responses before treating this as release evidence. Owners:
      `rustok-page-builder-admin`, `rustok-pages-admin`.
    - Decide whether a failed draft save should be retried without a document change (today
      only an explicit save or the next edit retries). Owner: `rustok-pages-admin`.
    - Pages supplies the rendered draft token and generation to the browser. A cached draft on a
      saved-page render blocks editing and offers its recovery route; out-of-order responses no
      longer change the address and a history-write failure stops editing. The bootstrap also
      checks page, route draft and root connection before sending an intent or applying its route
      response; a late answer cannot rewrite or navigate the newly selected page. Ten Node
      DOM-boundary checks and 24 Chromium host-bootstrap/response-order fixture tests passed with
      stubbed endpoints. Page changes clear the previous draft route token atomically in the query
      update; the stored draft is not deleted. Abort after server commit can still lose a response
      token, and multiple adapters for one page can replace the single storage pointer. Rust
      render/route tests, SSR/hydration with the real Pages server, concurrent store writers,
      expired sessions and outage recovery still require verification. Draft load errors are not
      logged. Owners: Pages and Page Builder admin.
    - **Document CAS and save receipts are not yet a multi-writer guarantee.** Working-body
      timestamps can repeat and responses are read after commit, so a concurrent writer can supply
      the revision adopted by another editor. Replace the token/receipt protocol and exercise
      concurrent save, restore and lifecycle transitions across supported databases. SQLite uses
      no row lock in `find_page_for_update`; lock contention/error handling needs coverage too.
      Owner: Pages.
    - The save-failure Playwright spec (`apps/next-admin/tests/e2e/fly-browser-save-failure.spec.ts`)
      drives the adapter with a stubbed intent endpoint. No test runs the Pages endpoint and
      the adapter together through a rejected save. Owner: `rustok-pages-admin`.
    - Structure notes of audit §8.1–§8.4 (framework-bound logic in `admin/src/editor`, the
      `Publish` capability that saves a draft, `PortContext.tenant_id` carrying a slug,
      hard-coded palette classes in `next-admin/packages/pages`). Owner: Page Builder admin,
      `rustok-pages`.
    - Split `crates/modules/rustok-page-builder/admin/src/draft_session.rs` (about 150 KiB,
      roughly 40% of it tests) by responsibility: store contract and types, memory store,
      file store, key-value store, durable store, file-system helpers, tests.
      Owner: Page Builder admin.
    - Measure how long `publish_reviewed` holds the page lock now that the scenario gate and
      the compilation are attempted before the transaction, and decide whether they move to a
      blocking pool. Owner: `rustok-pages`.
    - Bind the platform rich-text renderer where a landing is compiled. The series removed
      `PagesRichTextRenderer` together with the storefront branch that rendered the
      authoring document, and it was the only implementation of `fly::RichTextHtmlRenderer`.
      The reviewed publish compiles without a renderer (it did before the series too), so
      rich text in a published landing is the escaped fallback projection of `fly`. Before
      the series the native storefront read already served that landing, while the GraphQL
      fallback read of an `ssr` build rendered the authoring document through the platform
      renderer; on that read the visible rich text changed to the fallback projection. The
      port, `SharedRichTextRenderer` and the `rich_text_renderer` property of
      `PageBuilderStorefront` have no production caller. Decide whether the publish
      compilation gets the `rustok-content` Article renderer (the markup and hash of every
      landing with rich text change) or the port is retired, and record it against
      `DECISIONS/2026-10-14-fly-rich-text-embed-action-runtime-and-adapters.md`.
      Owner: `rustok-page-builder`, `rustok-pages`.
    - Run the remaining Rust suites for the series on the repository toolchain. The pull
      request CI (workflow "Fly Page Builder" and the two "Pages Rollback-Activated"
      workflows, on `d03db9f`) compiled `rustok-pages` with `--all-targets`, ran every test
      target of `fly`, `fly-ui` and `fly-browser` and the `--lib` tests of
      `rustok-page-builder-admin`, `rustok-pages` and `rustok-pages-admin`; it checked the
      two storefront crates with `cargo check --lib` and no features, and
      `cargo clippy -D warnings` passed for `fly`, `fly-ui`, `fly-web`, `fly-leptos` and
      `fly-dioxus`. Not executed in any job whose result is green or readable: the five
      integration tests of `rustok-pages` that the series changed (`tests/*_sqlite.rs`,
      compiled only; the three PostgreSQL rollback tests that did run are not among them), the
      Pages storefront under `--features ssr` (its `ssr` code and its five
      `tests/*_sqlite.rs`), the unit tests of `rustok-page-builder-storefront` (the CSS scope
      twin was run only in the offline workspace described in the journal), the `apps/server`
      test `pages_production_relay_native_route_sqlite`, and `cargo clippy -D warnings` for
      `fly-browser`, `rustok-page-builder-admin`, `rustok-pages`, `rustok-pages-admin` and
      `rustok-pages-storefront` (that step fails on `main` as well, so it cannot show
      whether the series added a warning). Owner: maintainer.

11. **Host delivery of the editor — OPEN.** Decision 8 of
    `DECISIONS/2026-11-11-fly-ssr-control-contract-and-route-view-state.md`.
    - [x] `apps/admin` and `rustok-pages-admin` enabled `rustok-page-builder-admin/ssr` without
          `browser-js`; the admin binary rendered no adapter. Both now enable the pair.
    - [x] The adapter script and the canvas `srcdoc` document carried no CSP nonce. The host
          provides `UiCspNonce`; the editor writes it on its inline elements and on the
          documents it embeds.
    - [x] `ServerPreviewPanel` put the preview document into `srcdoc` as it arrived; the
          stylesheet of the document had no nonce and was dropped under the host policy. The
          preview arrives as one composed string from the server pipeline, which does not know
          the nonce of the page that asked for it. `fly::document_html_with_style_nonce` puts
          the nonce on the stylesheet of the envelope `compose_document_html` writes and on
          nothing else; the panel calls it with the nonce the host provided.
    - [x] The browser build of `apps/admin` (features `csr` and `hydrate`, the build
          `apps/server` embeds) provided no `UiCspNonce`. `apps/server` renders nothing: it
          serves `index.html` and writes its nonce on the `<script` and `<style` tags of that
          file, so the value never reached a render context and the canvas stylesheet, the
          canvas runtime and the preview stylesheet were written without it. The browser host
          now reads the nonce from the `nonce` property of a script of its own document
          (`document_csp_nonce` in `apps/admin/src/main.rs`) and provides the same context.
          A probe page under the policy of `apps/admin/src/app/security.rs` showed, in
          Chromium 153, that `script[nonce]` finds the script, that the property holds the
          value while the attribute reads empty, and that a `sandbox=""` `srcdoc` frame with
          the Fly envelope applies its stylesheet with the nonce and drops it without. The
          probe did not use the built admin.
    - [ ] **The standalone SSR admin does not render the editor.** Decided 2026-11-13
          (`DECISIONS/2026-11-13-standalone-admin-editor-delivery.md`), in progress: `PagesAdmin`
          now loads its page list and open page through `Resource` (2026-11-13), and the two module
          routes declare `ssr=SsrMode::Async` so the render waits for those resources instead of
          streaming a fallback plus a template no script replaces;
          `scripts/verify/verify-standalone-admin-editor-delivery.mjs` holds both. The inline edit
          launch, the rollback control, the published metadata admission and both layout template
          catalogs moved the same way (2026-11-13), so the Pages admin no longer gates a host that
          must show it on a `LocalResource`. The consumer properties panel
          (`rustok-page-builder/admin/src/editor/consumer_properties.rs`) moved too: its port's load
          future is `Send` only on native targets, so the browser branch wraps it in
          `send_wrapper::SendWrapper` exactly as `rustok-graphql` does, leaving the shared port
          contract unchanged. Nothing is listed as pending any more, and the gate fails if a pending
          listing goes stale. The mechanism
          is now named from `leptos` 0.8.21 source rather than inferred, and three of the obvious
          fixes are ruled out by it:
          - a `LocalResource` *never* resolves on the server — `ArcLocalResource::new` wraps the
            fetcher in `if cfg!(feature = "ssr") { pending().await }` — so `PagesAdmin`
            (`crates/modules/rustok-pages/admin/src/composition.rs`), which loads the page list and
            the open page that way, can only ever render its `Suspense` fallback in the response;
          - `Effect::new` dispatches to `new_isomorphic`, which spawns a task for the next tick and
            is not driven to completion before the response is produced, so `LocalResource` plus an
            `Effect` reproduces exactly the same empty render (this also applies to
            `EnabledModulesProvider` in `apps/admin/src/shared/context/enabled_modules.rs`);
          - `leptos_axum` calls `leptos::nonce::provide_nonce()` and generates its *own* nonce for
            `HydrationScripts`, while `admin_security_headers` enforces a different per-request
            nonce, so shipping the hydration bundle as-is would be blocked by this host's own
            policy and fail silently;
          - a `Resource` is not sufficient by itself, because `SsrMode::default()` is `OutOfOrder`:
            the suspended value is written as `<!--s-N-o-->fallback<!--s-N-c-->` plus a `<template>`
            that a script swaps in, so even resolved data stays out of the document.
            `SsrMode::Async` is the mode that emits one complete document, `SsrMode::PartiallyBlocked`
            is a TODO in the axum integration in 0.8.21, and the route listing inherits the mode from
            the route definition, and a listing is promoted to the most restrictive mode among its
            ancestors, so the mode is declared on the route that owns the resource. The layout route
            does: it mounts `EnabledModulesProvider`, and the sidebar renders the module navigation
            from it on every admin page.
          Module availability was the other half: `EnabledModulesProvider` resolved it through
          `LocalResource` and copied it into signals from an `Effect`, so `is_loading` was still
          `true` in the response and the module route rendered its loading branch before the editor
          was ever reached. It now derives the decision from a `Resource` and reads it under
          `Suspense`, distinguishing "not resolved" from "disabled for this tenant".
          The decision: the default SSR profile keeps no hydration bundle (it is a supported
          profile for hosts that build one, under a stated nonce contract), and the editor's server
          state is loaded through an awaitable `Resource` rather than `LocalResource` plus an
          `Effect`. Surfaces move one at a time, starting with the Pages workspace, each with a
          render test that asserts the workspace is in the SSR HTML and the fallback is not.
          `LocalResource` appears in 72 files across `apps/admin` and the module admin packages, so
          the rest stay where they are until a host is expected to show them.

          Scope note, because the layout mode covers more than the Pages editor: the layout route
          declares `ssr=SsrMode::Async`, so every page inside it — including every `/modules/<slug>`
          surface — is rendered to completion with no stream left to fill a `Suspense`. A
          `LocalResource` on any of those pages is therefore `pending()` in the response and its
          `Suspense` fallback is what a reader gets. Module admin surfaces still on `LocalResource`: 6. The product
          module leads — attributes page, product grid, categories page, catalog filter controls and
          schema editor — and the forum split/merge/rename/fork panels, the auth invites and security
          pages, the blog moderation queue, the forms inbox, the brand directory, the cache diagnostics card,
          the comments admin, the commerce admin, the customer directory, the schema editor, the
          channel, fulfillment, index, inventory, media, messenger, order, outbox, rbac, region,
          search and tenant admins followed, then the pricing, bundle, relation, marketplace listing
          and seller, translation, workflow, group, AI, auth, blog, forum, product grid and product
          editor surfaces, each resolving its state through `Resource`.
          The events and iggy configuration surfaces were the edit-overlay treatment rather than a
          swap: both filled their form from an `Effect`, so a `Resource` behind that effect would have
          served an empty form. Both now render the resolved configuration with the operator's edits
          laid over it, and the cache settings form was moved the same way — which needed two
          component changes on the read and write faces of a field. `rustok_ui::Input` took only
          `value: Option<ReadSignal<String>>`, the cell a form owns, and a derived value has no cell
          to hand over, so it gained a `derived_value: Option<Signal<String>>` prop; both that
          component and the `apps/admin` `Input` now take `set_value: SignalSetter<String>`, which is
          the type Leptos has for the write face of a value that is not an owned cell, and
          `From<WriteSignal>` keeps every existing caller working.
          The six remaining resources are in Product admin. Variant axes, variant updates, variant
          creation and attribute lifecycle recovery read the per-tab write journal in
          `session_storage`. The attribute lifecycle directory and workspace depend on that recovery
          state. The server cannot resolve a tab's document marker.
          The move also has a property the gate now holds for every surface: a `Resource` payload is
          serialised into the response and read back on the client, so it has to be
          `Serialize + DeserializeOwned`. The payload type is declared in the module's model rather
          than in the moved file, so a surface can be moved correctly and still serve an empty value
          if its payload loses serde; the gate resolves each resource to its transport function and
          that function's return type inside the crate that renders it, because the function names
          are not unique across modules. The recorded count is compared with the source rather than
          trusted, and the `apps/admin` side of the same defect is checked across the tree instead of
          the five files it was first written against, with the installer as the one documented
          exception because it renders outside the layout. A
          surface that takes a resource as a prop
          declares its type, so the caller and the callee move together: the search admin's preview
          and analytics views and the product editor's attribute-values section declared
          `LocalResource<…>` after their callers had moved to `Resource<…>`, and were updated with
          them.
          Owner: `rustok-pages-admin`, `apps/admin`.
    - [ ] Load the editor in a browser under the policy of `apps/admin/src/app/security.rs`.
          The two Playwright suites serve their pages without a policy, and `apps/admin` does
          not build in this workspace. A probe page with that policy showed, in Chromium, that
          an inline `<script>` or `<style>` without the nonce is dropped, that a sandboxed
          `srcdoc` iframe inherits the policy, and that both run with the nonce. The probe
          did not use the rendered editor. The workflow "Rust-hosted Browser Smoke" builds the
          embedded admin and runs Chromium against `apps/server` under the enforced policy,
          and its spec (`apps/next-admin/tests/rust-hosts/embedded-hosts.spec.ts`) stops at the
          admin mount. A test there that opens a page in the editor would cover the canvas and
          the preview under the policy. That job does not reach its spec today: it builds
          `apps/server` with default features, and the server exits at startup because
          `modules.toml` listed modules whose `mod-*` features were not in the default list of
          `apps/server/Cargo.toml` (read from CI on `c8141c9b` and `a4d65ffe`). Resolved
          2026-11-12: `scripts/ci/modules-manifest-features.mjs` derives the required features
          from the manifest — keyed on the package's own `[crate] entry_type`, which is what the
          registry contract reads — and both the smoke job and CI fail before a build whose
          default features disagree with it. See
          `DECISIONS/2026-11-12-module-composition-is-the-manifest.md`. Owner: Page Builder
          admin, repository tooling.
    - [x] **The server preview cannot be requested in the default runtime.** "Refresh preview"
          acted through `on:click`, no intent or SSR form requested a preview, and the draft
          session held none, so a server-rendered editor showed the empty state forever.
          Resolved 2026-11-12: `render_server_preview` is a protocol intent the endpoint's
          capability policy admits with the edit capability; `dispatch_named_intent` builds the
          one-page `Preview` request from the draft and the runtime context the form posts; the
          panel renders the form instead of relying on the handler; and the host bootstrap fills
          the panel's frame from the answer. The consumer no longer reports a preview answer as
          a reason to reload — a reload would have discarded the document it carries. Owner:
          Page Builder admin, `rustok-pages-admin`.
    - [x] **The preview is shown under the policy of the admin, not of the storefront.** Decided
          2026-11-12 (`DECISIONS/2026-11-12-page-builder-server-preview-delivery.md`);
          landed 2026-11-12:
          the faithful shape is the preview delivered as its own response with the artifact
          policy, and `srcdoc` is the interim shape a host without that route uses, labelled as
          such. The admin policy is not widened for it; what remains is the route and the panel's
          `src`/`srcdoc` switch. A
          `srcdoc` document inherits the policy of its embedder. Under
          `style-src-attr 'none'` a `style` attribute is dropped (the probe above recorded the
          refusal); the embed block writes `style="aspect-ratio:…"`. By the directives of the
          policy, and not probed: the provider `<iframe>` of an embed block is refused
          (`default-src 'self'` covers frames), and so is a font or a media file from another
          origin. The canvas document has the same limits. A preview that is faithful to the
          published page is a document with its own response and its own policy, as
          `/richtext/frame` is.
          Delivered: `GET /api/admin/pages/{page_id}/preview` in `apps/admin` reads the snapshot
          of the request's single verified exchange, loads the draft session the editor names
          through the owner-checked store (`?draft=…`; without it the saved page), renders it with
          `rustok_pages_admin::render_server_preview`, and answers under the artifact policy
          derived from the stylesheet the document carries
          (`pages_server_preview_response`, `default-src 'none'` + `style-src 'sha256-…'`). A
          document without the Fly envelope is refused rather than policied from a guess.
          `ServerPreviewPanel` loads that address by `src` when the host configures one and keeps
          `srcdoc` otherwise, and the host bootstrap no longer writes `srcdoc` over a frame that
          has a `src` — `srcdoc` wins over `src`, so that write would have replaced the page's
          own document with an inherited one. The admin policy itself is unchanged; the middleware
          classifies only this path (`SAMEORIGIN`, `no-store`) and leaves a policy the handler
          derived intact, since the fallback it would otherwise apply names no style source.
          Owner: Page Builder admin, `rustok-pages-admin`, `apps/admin`.
    - [x] `fly-leptos` `FlyCanvasPreview` renders an inline `<style>` and a `style` attribute,
          and `fly-dioxus` renders `style` attributes. The admin editor uses neither; a host
          that composes them under a nonce policy loses those styles. Owner: `fly-leptos`,
          `fly-dioxus`. Resolved 2026-11-12: `FlyCanvasPreview` and `FlyEditorWorkspace` in both
          adapters accept `csp_nonce` and write it on the inline `<style>`; `AdapterWorkspacePanel`
          (`rustok-page-builder-admin`) and the Dioxus adapter host pass the `UiCspNonce` of the
          render context. The `style` *attribute* of the canvas is still `style-src-attr 'none'`
          under the admin policy and stays dropped; it only sets the preview width, which is not
          worth weakening the attribute policy for.
    - [x] The step "Check admin SSR Page Builder endpoint" of the "Fly Page Builder" workflow
          failed on this branch after the merges of `main` (`7ce2048c`, `728ba4f8`). It passes
          on `65a67b7c` (job "Focused tests and source guards"), together with "Run Page
          Builder admin unit tests" and "Lint Fly browser and Page Builder integrations", so
          the change to `apps/admin/src/main.rs` is compiled by a green job.

## Rules for this backlog

- New Fly/Page Builder work adds its remaining items here, not in a new plan
  document; dated actualization notes may record *what changed*, never a second
  backlog.
- An item leaves this list only by landing (with its ADR) or by an explicit
  decision recorded in `DECISIONS/`; "Pending" without an owner is not a state.

2026-11-23 mutation admission follow-up: the Page Builder browser dispatcher now requires a
non-empty revision for all mutating intents. The trusted in-process Leptos adapter callback stamps
its current revision and project hash before dispatch; HTTP-originated requests must submit the
observed revision. Missing revisions previously bypassed the optimistic concurrency check. Host
behavior and all client callers still require end-to-end integration verification.

Fly runtime no-op/geometry follow-up (source/regressions only): empty and idempotent project
commands now keep revision, undo/redo history and cached validation coherent; custom viewport
IDs reflect clamped dimensions, viewport state and hit-test/overlay rectangles reject or normalize
invalid sizes, and resize gestures reject non-finite/out-of-range pointer deltas. This does not
replace mounted browser geometry, accessibility, or host integration evidence.

Browser write queue hardening (source only): a per-instance queued write is dispatched only
after a confirmed prior response with a nonempty revision and hash; ambiguous/failed saves drain
pending commands without replay, including on timeout and stop. Cross-tab notifications now
coordinate the JS adapter with Leptos and Dioxus Rust hosts using document/editor-scoped sender
identities. This remains advisory; the browser transport cannot infer whether a failed network
request committed remotely.

The Leptos admin facade, Dioxus session and callback-host transport now carry the same
UUID-backed `SaveAttempt` through start, success and failure. Callback-backed hosts receive
`PageBuilderCapabilityExecution::complete`, so their asynchronous result goes through the same
page/hash/attempt validation as a facade response. Delayed completions from an older identical-hash
retry are ignored rather than acknowledging or failing the active new save. The request identity
is intentionally transient and is not a durable server idempotency key.

Dioxus functional gap addressed in source: Page Builder Dioxus Save and workspace request effects
previously stopped at the UI reducer without executing `PageBuilderAdminFacade`. Those effects
now reach the facade and return attempt-safe publish completions or errors. Mounted Dioxus
facade/preview behavior still needs maintainer runtime evidence after the implementation phase.

Leptos adapter functional gap addressed in source: typed `FlyEditorWorkspace` callback now
consumes returned browser intent effects, dispatching Save/Preview to the consumer facade and
preserving the exact `SaveAttempt`, submitted hash and preview context. The callback fallback
also receives the attempt identity instead of only the request. Live Leptos SSR/CSR rendering
and persistence remain for the maintainer's end checks.

Draft-save authorization correction (source only): Page Builder's Save action persists the
working document and is gated by edit permission, not by the separate release/publish policy.
The runtime publish-gate evaluation remains a release-readiness signal and must not prevent
saving a working draft. Mounted Leptos/Dioxus gate presentation and denied-edit UX remain for
final integration checks.

2026-11-23 Pages durable save receipts follow-up (source only, not executed):
- Pages accepts an optional stable save `idempotencyKey`, binds it to tenant,
  page, authenticated actor, expected revision and canonical layout-stripped
  body digest, and writes a replayable response snapshot atomically with the
  working body, revision journal, site symbols and outbox update. A duplicate
  exact request returns the original acknowledged result rather than failing
  optimistic CAS after an already committed request.
- GraphQL `pageDocumentSaveReceipt` looks up a committed result without
  retrying a mutation; missing is an uncertain outcome, not proof the request
  failed. Latest 64 snapshots remain replayable, with older permanent
  key/hash tombstones failing closed instead of allowing duplicate execution.
  PostgreSQL and SQLite migration, source test cases and ADR are authored but
  have not been executed.
- The Leptos SSR Page Builder save path derives a stable key from tenant,
  actor, page, expected revision, locale and canonical project; the
  Page Builder port-level idempotency key now also includes the project hash
  rather than conflating two distinct commands at the same revision. Pages
  performs the final CAS and authorization, not the stale client preflight.
- **Still open at the time of this 2026-11-23 note**: true network-unknown
  reconciliation UI across remounts and independent sessions, retention
  observability, restore/lifecycle idempotency and direct Next editor parity,
  concurrent PostgreSQL transactions with real independent connections,
  mounted SSR/CSR/Dioxus, CSP, rich-text, and maintainer verification.
  Dioxus iframe,
  drag/drop and bounded resize are now connected in source but still require
  mounted browser evidence.
  PR #4788 has since been merged into `main`; that merge is not verification evidence. The authored checks remain unexecuted and are still release blockers.

2026-11-23 follow-up on ambiguous result and concurrent database access
(source-only): the Leptos SSR Page Builder store now probes
`pageDocumentSaveReceipt` after Network, HTTP 408, HTTP 429 or 5xx save
transport errors, and accepts a saved result only if the authoritative
Pages receipt resolves. The unknown status `PAGE_DOCUMENT_SAVE_OUTCOME_UNKNOWN`
returns a 503-level application problem and preserves the dirty draft;
deterministic GraphQL/business and auth errors never use this recovery.
Added two-pool SQLite race regressions (duplicate identity and competing
distinct CAS), an opt-in two-session PostgreSQL race/receipt lookup
harness, and scoped source tests for transport classification and
unknown-outcome status. **All remain unexecuted.** The strict Pages SSR browser-intent path now persists operation IDs and exact
requests across reloads, probes receipts without resending, blocks new edits
while the result is unknown, and offers explicit same-request retry. Initial
owner-bound draft sessions are created before the first edit. Still open:
direct Next/other writer parity, restore/lifecycle operation IDs, receipt
expiry/observability, deployment verification, durable Dioxus host operation
identity and cross-session recovery, and mounted Dioxus iframe/drag/drop/resize
verification. The Dioxus source path is connected to the shared controller and has
local attempt correlation, but that is not a durable receipt identity; browser evidence
is still outstanding.

2026-11-24 save-race and isolated-canvas hardening (source only; not executed):
- A peer-write notification now retires the matching in-flight SaveAttempt in both Leptos and
  Dioxus before the delayed host response can acknowledge an older revision. Stale completions
  remain ignored; the local draft stays dirty and the editor stays read-only.
- The SSR Pages receipt path now re-reads the page after resolving a receipt and accepts the
  acknowledgement only when the fresh page revision exactly matches the receipt revision. The
  submitted pre-save revision is no longer sufficient evidence of currentness.
- Dioxus and Leptos isolated canvases clear geometry, overlays and active drags when a geometry
  resource limit is reached; truncated snapshots cannot be used for hit testing or drops.
- Dioxus iframe subscriptions are retired before instance/origin reconfiguration and rebound
  on iframe load/replacement, while the outbound message sequence is preserved when the same
  child document is rebound. Canvas selection is host-owned (no stale iframe-local highlight);
  Dioxus inline
  previews and render-error fallbacks do not expose nonfunctional drag controls.
- Drops are rejected until a complete geometry snapshot is ready, and pointer-ended drags with no
  legal target are cancelled rather than stranded. The Dioxus web feature explicitly enables the
  Fly Web bridge, and each Dioxus editor root receives its own peer-write scope.
- Added regression coverage for in-flight peer conflict retirement and iframe protocol/sequence
  fencing. No Cargo build, Rust tests, formatting, lint or Playwright run was performed; all
  checks remain for the maintainer's final pass.

2026-11-24 Pages write-admission follow-up (source only; not executed): the SQLite
`BEGIN IMMEDIATE` admission helper is now used by document save/restore, page
create/duplicate, metadata patch, exact metadata translation apply, artifact
rebuild/binding replacement, and route-history import.
The read-only artifact integrity audit intentionally keeps a read transaction. PostgreSQL
page updates take row locks before receipt/revision reads; page creation reserves its
receipt key transactionally before slug writes and relies on the database uniqueness
constraints for final arbitration. Added
file-backed two-pool SQLite duplicate-restore coverage and extended the opt-in two-pool
PostgreSQL suite with duplicate-restore replay. No scoped checks or database tests were run;
the maintainer's verification remains outstanding.

2026-11-24 Next create/lifecycle continuation (source only; not executed): `createPage`
now reserves an actor/request-bound receipt before page and slug writes, and commits
the original response with the page, initial document, revision evidence and outbox.
Unpublish/archive/delete use page-scoped lifecycle receipts; delete receipts survive
the page row, and unpublish/delete are fenced by the page version returned in the list.
Next Admin keeps pending keys in tab-scoped `sessionStorage`. Added SQLite replay
scenarios and independent-pool PostgreSQL create/unpublish/delete scenarios. These
tests and the new PostgreSQL/SQLite migrations remain unexecuted. See
[create/lifecycle receipt ADR](../../DECISIONS/2026-11-24-page-create-and-lifecycle-operation-receipts.md).


2026-11-24 database target clarification: PostgreSQL is the production database.
SQLite is retained only for isolated integration tests. MySQL migration support is
not a project requirement and is not tracked as an open item.

2026-11-24 Dioxus conflict recovery follow-up (source only; not executed):
server CAS conflicts and peer-tab notices now share one read-only recovery state.
The Dioxus banner exposes the exact local project JSON for copying before reload
and accepts an optional host-owned reload callback. A
`PAGE_DOCUMENT_SAVE_OUTCOME_UNKNOWN` response also fences edits and offers an
exact same-request retry against the deterministic Pages receipt key. This retry
state is in-memory, not durable across a full remount. The editor does not
auto-merge drafts; three-way merge and durable recovery across remounts remain
open. PostgreSQL is the production database; SQLite is used for isolated
integration tests; MySQL support is out of scope.


2026-11-25 Fly SSR workspace and browser-control follow-up (source only; not executed):
- The default non-hydrated SSR Fly workspace now hides panels whose interactions require Leptos event handlers. Palette/layer selection remains available through the browser adapter; theme-token and scoped-style edits use named intent forms. The Page Builder SSR inspector retains page/component/asset controls and now includes page reorder forms.
- The workspace exposes a hydration marker. Browser form/action transports yield to typed Leptos callbacks after wasm-client hydration, while selection remains mirrored locally for inspector targeting. This prevents duplicate mutation submissions across the SSR and hydrated paths.
- Nested component click/drag handling is delegated once and resolves the nearest component; preview clicks prevent link navigation/form submission. Selection is forwarded as a read-only intent when the browser adapter owns the SSR path.
- Added source regressions for delegated selection/drag, hydration transport ownership, SSR theme/style forms, and the SSR workspace visibility gate. **No Cargo build, Rust test, formatting, lint or browser test was run.**
- **Still open:** run the focused Fly/Page Builder tests and formatting, compile both default SSR and wasm-client profiles, and exercise the mounted SSR and hydrated paths (palette insert/drag, nested selection, style/theme forms, page reorder, inspector targeting, iframe selection and CSP) before treating the integration as verified.

2026-11-25 Fly core integrity follow-up (source only; not executed):
- Page patch validation now rejects non-string/blank IDs and conflicting set/remove operations; explicit ID clearing uses `remove_fields`. Direct page commands and mutable page access invalidate the cached project hash/component index.
- Public binding, context-schema, dynamic, translation, locale-policy, style, theme and symbol mutations now invalidate document caches. Theme and symbol command paths stage a candidate document so late validation failures cannot partially mutate the caller's document.
- `switch_slide` validation now requires exactly one target selector. SSR form parsing rejects malformed direction/index values; the SSR action form now round-trips the exclusive-accordion flag.
- Locale normalization now validates extension/private-use syntax and rejects duplicate extension singletons/variant subtags; punctuation-only page slugs normalize to no slug. Theme replacement rejects duplicate token names.
- Added focused regression tests for invalid page identity, direct mutation cache invalidation, theme/symbol atomicity, malformed slide selectors, exclusive accordion form round-tripping, locale extension syntax and empty normalized slugs. **No Cargo build, Rust test, formatter, linter or browser test was run; maintainer verification remains pending.**

2026-11-25 Fly strict SSR receipt admission follow-up (source only; not executed):
- The browser adapter now shares one authoritative-intent classification between DOM emission and transport admission. Strict view-state intents cannot leak through DOM listeners while recovery or a peer conflict fences the draft.
- A successful HTTP response without the matching committed operation receipt is non-current and cannot adopt revision/hash/draft metadata, clear a parked save warning, or navigate. The pending envelope remains available for read-only receipt recovery.
- Added mounted-browser regressions for mismatched receipts and strict peer fencing; updated affected source contract assertions. Build, tests, lint, formatting and mounted verification remain pending with the maintainer.

2026-11-25 Fly iframe origin parity follow-up (source only; not executed):
- Rust and the classic browser adapter now reject malformed authority delimiters, credentials, paths (even when the URL parser normalizes them away), queries and fragments before canonicalizing explicit HTTP(S) origins. Host case, default ports, IPv6 and the sandboxed opaque origin remain supported.
- Added matched Rust and mounted-browser regressions. Scoped checks, formatting, lint and browser execution remain pending.

2026-11-25 Pages SSR receipt replay ordering follow-up (source only; not executed):
- Both explicit receipt resolution and duplicate-operation replay now reload the owner-scoped draft after observing a committed receipt, through the same helper as commit-time replay. A pre-commit snapshot cannot be returned as the committed result when receipt lookup races a writer.
- Added a regression for the pre-commit read / post-commit receipt interleaving. Tests, compilation and formatting remain pending.

2026-11-25 Pages SSR save attempt correlation follow-up (source only; not executed):
- Finished the SSR consumer migration to the correlated AdminCanvasController save API. Preserve the effect hash/sequence, validate before I/O, begin the attempt, and correlate success, failure and conflict with that exact attempt.
- Fixed missing receipt regression fixture references and added a save-effect identity regression. Compilation and tests remain pending.

2026-11-25 Save effect admission parity follow-up (source only; not executed):
- SSR Pages, Leptos and Dioxus share controller admission of the exact persistence effect (consumer page, CAS revision, hash, sequence and serialized payload) before starting transport; both framework adapters retain the emitted command sequence.
- Session reducer ignores inactive save acknowledgements before touching error feedback. Added focused controller and reducer regressions; compilation, formatting and tests remain pending.

2026-11-25 Drag candidate history fence (source only; not executed):
- Clear drag candidates and insertion geometry when a successful controller mutation changes the document sequence, including undo/redo and recovered merges. Keep interaction state intact on a rejected or idempotent command. Added undo/redo and rollback regression.

2026-11-25 Browser pending operation ownership follow-up (source only; not executed):
- Keep the tab/page recovery slot non-overwriting across mounted roots, and clear or retry only the exact stored envelope. Verify receipt namespace, advancing generation and usable editor state; do not return unconfirmed success to promise consumers. Added mounted regressions for cross-root ownership and malformed committed receipts.

2026-11-25 SSR receipt admission follow-up (source only; not executed):
- Preflight exact receipt replay, owner/page scope, generation exhaustion and receipt capacity in the in-memory, file and durable stores before Pages dispatch or consumer I/O. Reject non-editable new operations early. Existing receipt replay still works at capacity. This is not a cross-store reservation; final CAS races and external-save/draft-commit gaps remain open.

2026-11-25 Prepared SSR save checkpoint (source only; not executed):
- Reserve the draft generation and persist the post-command controller before external Pages save; complete the same receipt with a second CAS. Fence other operations and ordinary commits while preparation exists. Retry resumes the prepared controller and Pages' stable save key; lookup remains read-only. Unknown outcomes retain preparation; browser retry rejections preserve the original identity. Added store lifecycle and pending lookup regressions. Format 2 requires upgraded readers; mounted and restart execution pending.

2026-11-25 Prepared save observation follow-up (source only; not executed):
- Preserve prepared operation identity when a post-commit revision observation or prepare/finalization CAS fails; classify these outcomes as unknown rather than deterministic rejection. Explicit superseded receipt remains a revision conflict. Added focused regressions.

2026-11-25 Durable draft cache publication and prepared restart (source only; not executed):
- Stage ordinary commits outside the cache, read authoritative backend state and avoid evicting unrelated cache entries on replacement. Added regressions for divergent cached generations and cold restart with two competing finalizations of a prepared receipt. No runtime execution claimed.

2026-11-25 Prepared checkpoint retention (source only; not executed):
- Protect live prepared receipts from memory/file/KV capacity eviction, select ordinary candidates first, recheck file protection under the token lock, and reject bounded admission when only prepared slots remain. Keep normal TTL expiry and explicit removal. Added memory admission and persistent capacity-prune regressions.

Static publication follow-up (2026-11-26, source-only): reject ambiguous srcset comma
boundaries in the shared Fly parser, so validation and browser URL tokenization cannot
disagree on descriptor-less candidates. Policy v11 invalidates stale sanitization evidence;
the registry and runtime-review projections match the Rust constants, and the existing
runtime-review gate checks all three projections against the owning source. Previously
published artifacts keep serving under the existing compatibility contract; review and
re-publish affected documents before exact rebuild. Source regressions authored, unrun.

Fly iframe/resize identity follow-up (2026-11-27, source-only): Leptos and Dioxus canvas instance IDs now include the active project page as well as the owning page, revision and project hash, so a page switch rotates the iframe identity and stale bridge messages from the previous page are rejected. Leptos resize gestures capture page, active-page, revision, project hash, command sequence, selected component, measured rectangle and zoom at pointer-down; pointer-move/up revalidate the exact context and cancel/release capture on drift. Both Leptos and Dioxus resize handles disable native touch panning and text selection. The custom Page Builder and Dioxus iframe decoders also reject blank identities and zero-valued initial sequences. Both Leptos and Dioxus subscription callbacks compare the captured iframe identity with the live controller/session snapshot before decoding, so queued messages from an old page or revision cannot dispatch while listeners are being replaced. Focused source regressions are authored but unrun; no Cargo, WASM or browser verification is claimed, and the Phase 3 iframe/drag/drop/resize/pointer-capture integration gates remain open.


2026-11-27 Fly opaque-structure, symbol assets and preview invalidation follow-up (source-only):
- Treat object-valued opaque `components` as a structural child consistently across ID repair/remapping, validation depth/node accounting, fragment asset/provider/style collection, symbol reference discovery, cycle detection, child-free checks, expansion and symbol resource budgets. Opaque symbol instances are validated and expanded rather than silently skipped; malformed markers fail closed, referenced definitions cannot be removed, and direct symbol mutations validate the complete resulting catalog while still allowing missing dependencies to be repaired.
- Materialize symbol-owned assets into resolved page documents. Preserve page assets and dangling references, remap conflicting asset IDs deterministically across repeated instances and symbol definitions, and validate descriptor asset IDs, sources, duplicates and limits. Pages scans only component-tree `symbolId` markers; site-symbol saves validate the complete tenant/locale catalog and deletion protects nested definition dependencies.
- Keep the last valid preview when an accepted save request or successful no-op command leaves the authoritative document revision unchanged. Save requests remain fenced by peer-write conflicts.
- Focused Rust regressions were added. No Cargo check/test, formatter, lint, WASM or browser checks were run in this connector-only session; maintainer verification remains pending.


Fly Dioxus/classic JS handoff correction (2026-11-27, source-only): Dioxus now marks only its hydrated palette and layer-tree islands; the raw canvas preview remains outside those boundaries for classic-JS selection/drag. The browser adapter scopes selection ownership to the originating element, preserves native Dioxus palette drag handles, cancels accidental hydrated row drags, and no longer treats the Dioxus-local move button as a browser action. A nested-island Playwright regression and stricter Dioxus action checks were authored. No Playwright run, Dioxus WASM build, Cargo test or lint was run; cross-adapter runtime verification remains open.


Fly compile-blocker correction (2026-11-27, source-only): fixed the missing semicolon after a let-else statement in fragment asset remapping, removed invalid escaped-backtick sequences from a symbol error message, and imported GrapesJsCodec/AssetDescriptor in the symbol regression-test module. These were existing blockers in untouched Fly modules surfaced by the first focused workflow run. No new test result is claimed until the workflow reruns.


Fly runtime verifier alignment (2026-11-27, source-only): updated SSR-first, multilingual, internal-link, action/form, asset, and landing-readiness guards to assert the current scoped-binding and route-catalog runtime pipeline rather than obsolete pre-refactor call names. Updated the save-failure contract to verify that the copied failure object is persisted and reported after revision-conflict enrichment. No Fly Page Builder workflow rerun has completed yet.


2026-11-28 Fly runtime and opaque-identity regression follow-up (source changes committed; verification pending):
- Enforce JSON depth limits before root-shape decoding; validate scoped binding targets with repeater scope awareness; resolve regional locale tags through the same canonical fallback chain used for localized routes.
- Keep typed component addressability separate from opaque component identity. Preserve style-rule references into opaque subtrees without making those nodes editable through typed component APIs.
- Correct regression fixtures that asserted an action reference on the wrong opaque node, treated a whitespace-containing ARIA token as a single ID, expected component IDs in structural diagnostic paths, or acknowledged a save without starting a tracked save attempt.
- Make iframe drag cancellation resilient to suppressed frame-boundary pointerleave events, and make adapter-stop abort tests wait for an actually started fetch instead of racing queued intent admission.
- Align source guards with current runtime/locale/capability APIs. No passing Cargo, WASM, formatter, lint or browser result is claimed until the new workflow run completes.

2026-11-28 Fly host-profile integration correction (source-only; verification pending):
- Gate Leptos iframe subscription and pointer-capture resize code on the explicit `wasm-client` feature as well as `wasm32`. The shared Page Builder admin crate also compiles a Dioxus wasm host; its Dioxus canvas uses `fly-web` directly and must not pull Leptos browser exports into that profile.
- Add wasm checks for the actual `rustok-page-builder-admin` Leptos `hydrate` and Dioxus `dioxus-web` profiles to `scripts/fly-check.sh` and Fly CI. The previous checks compiled only the standalone adapters, leaving host-module feature drift undetected.
- Wire the existing Fly Playwright browser contract specs into Chromium CI and expose them as `scripts/fly-check.sh browser`. These specs exercise the classic adapter and synthetic hydration handoff harness; they do not mount a real Leptos or Dioxus host.
- Real mounted Leptos SSR/hydration and Dioxus browser interactions, including palette drag/drop, resize/pointer capture, CSP and server acknowledgement flows, remain open until maintainer/CI evidence is available. No Cargo, WASM, formatting, lint or browser run is claimed from this connector-only session.

2026-11-28 first CI feedback (run `46125237286`; follow-up pending):
- The Chromium job initially passed a shell glob to Playwright's regex-based positional filter and reported `No tests found`. Both the CI job and local `browser` mode now enumerate concrete `fly-*.spec.ts` paths before invoking Playwright.
- The focused formatter reported 65 rustfmt-only hunks across `model.rs`, `symbol.rs`, `validation.rs`, `command_capability.rs`, `machine.rs` and `tests.rs`; the exact formatter output has been applied. Recheck is pending.
- `Run Fly core tests`: the implementation deliberately checks depth before root shape and iteratively drops rejected owned values; the 50,000-level non-object-root test expected the older `InvalidProjectRoot` precedence. Updated that test to assert `MaximumDepthExceeded`, matching the documented contract.
- `Run Fly browser contract tests`: two source assertions lagged the refactor. The strict fence is delegated to `refreshPendingOperationFence()` before DOM dispatch, and the explicit retry button calls `adapter.retryPendingOperation()`. Updated the contract tests to assert those actual paths; no JS behavior change was needed.
- Page Builder admin unit-test compilation exposed an unconstrained `try_update` error type in `AdminEditorRuntime::dispatch`; annotated it as `AdminCanvasError`. The first run was canceled before the new Leptos/Dioxus wasm host checks completed. Recheck remains pending; do not treat the first run as green.

2026-11-28 second CI feedback (run `46126033120`; source follow-up):
- The focused formatting gate passed after applying the exact rustfmt output from the first run.
- The Chromium suite executed 102 scenarios: 99 passed and 3 failed. Two abort tests shared one cause: `postIntent` returned on `STOPPED` before emitting the request-scoped abort event. The drag test exposed a missing pointer-inside signal when iframe boundary events are suppressed; the parent fallback was therefore inactive.
- Fixes: dispatch abort outcomes before suppressing stopped-root UI updates; mark iframe entry from child `pointer_moved` messages; make the child canvas runtime cancel on out-of-viewport pointer movement, invalidate pending drag frames, and ignore a pointer-up after leaving. Added an explicit pointer-capture browser regression. CI recheck pending.
