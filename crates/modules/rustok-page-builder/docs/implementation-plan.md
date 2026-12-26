# Implementation Plan for `rustok-page-builder`

## 2026-08-12 parity/accessibility reconciliation

This local plan is reconciled through PR #3444 together with
`docs/modules/pages-page-builder-parity-accessibility-actualization-2026-08-12.md`.
The provider-health, Pages gate and Forum Wave source architecture remains unchanged and execution-owned.
Generic editor asset/control accessibility semantics are now source-ready and guarded by
`scripts/verify/verify-page-builder-admin-accessibility.mjs`; keyboard/focus/accessibility-tree/browser/
screen-reader evidence remains pending and no WCAG conformance is inferred from static source.

Markers: `generic-editor-accessibility-source-ready` / `browser-accessibility-evidence-pending`.

Tenant control-plane packet schemas and verification scripts are source-ready;
their dry-run contracts remain distinct from maintainer-executed rollout evidence.
The transport bridge keeps GraphQL and Leptos server-function envelopes on the
same authorized handler path, with mobile reserved as a future transport adapter.
The endpoint adapter seam exposes the same service through typed GraphQL and
Leptos boundary entrypoints rather than consumer-local provider calls.
The server preview surface uses the shared `PageBuilderAdmin` host context and
the Pages-owned renderer port; it remains subject to the evaluated provider
capability profile.

## Current state

- FFA transport profile: in-progress transport parity gap tracked for admin (GraphQL-only adapter in progress) and storefront (owner-module UI fragments).

`rustok-page-builder` exposes one Fly-backed capability service for preview, tree, properties and
publish. `FlyAdapterBackedPageBuilderService` owns capability sequencing; consumer composition roots
supply `PageBuilderProjectStore` and `PageBuilderPreviewRenderingPort` implementations.

The capability service:

1. decodes imported project data through `FlyProjectInspection`;
2. validates the Fly document before preview or provider publish;
3. validates the canonical preview runtime context/scenario contract;
4. evaluates the optional runtime-scenario release gate;
5. invokes the selected preview or persistence port;
6. validates returned page identity and revision;
7. records runtime call evidence only after the selected port result is valid;
8. returns the canonical typed capability response.

`PreviewPageBuilderInput` owns `PageBuilderPreviewRuntime`, which carries a JSON object context and
an optional normalized scenario id. Runtime context is limited to 256 KiB and scenario identity to
128 bytes. Preview returns the selected scenario identity so hosts can reject stale responses.

`PageBuilderReviewedPublishRuntime` is the explicit publish-side review contract. It requires a
normalized scenario id and binds `format + scenario_id + transient context` through SHA-256. The
same validator and resource limits are reused when it becomes `PageBuilderPreviewRuntime`. Any
change after review invalidates the hash. Raw context is deliberately absent from durable artifact
and publish-receipt evidence.

`sanitize_static_landing_project` is the authoritative pre-materialization publish boundary. It calls
`StaticLandingCompiler::prepare_document`, decodes and validates the current Fly document, assigns
deterministic stable component ids and applies `PageBuilderStaticPublishPolicy`. The fail-closed
policy rejects renderer-fallback tags/component types, markup-bearing or non-renderable opaque
content, dropped/unsafe attributes, unsafe URL schemes, unsupported or orphaned CSS rules, CSS
`url()`/`@import`/`expression`/legacy behavior tokens, invalid assets and unsafe localized page
metadata URLs. Fly's built-in `link` component remains valid because it renders as `<a>`. The
`PageBuilderSanitizedStaticLandingProject` v2 envelope binds `policy_format + policy_hash + exact
sanitized project` through SHA-256; integrity verification re-decodes and revalidates the project.

The reviewed path also owns `PageBuilderStaticPublishResourceLimits`. It rejects projects above
16 MiB serialized bytes, 128 pages, 50,000 current component nodes, depth 128, 4,096 assets or
20,000 style rules. The project-byte counter is bounded and component count/depth are observed by an
iterative current-tree scan before recursive policy work. These limits are rechecked during
sanitization integrity and exact materialized compilation. This source is ready; accepted real-project
and runtime execution evidence remains open.

`compile_materialized_static_landing` provides deterministic runtime-bound compilation. It captures
one Fly `RuntimeScenarioRenderSnapshot` per page, materializes through
`materialize_project_with_runtime_context`, compiles the exact resulting document and rechecks the
complete static publish policy on that exact materialized document. Runtime-injected attributes,
URLs or CSS therefore cannot bypass the reviewed pre-materialization policy.
`PageBuilderMaterializedStaticLandingArtifact` contains SHA-256 context, snapshot, build/artifact and
final materialization hashes. Snapshot `document_hash` remains Fly's compact `ProjectHash`, while
static page content keeps its independent SHA-256 identity.

The capability contract is `1.1`; `consumer_min_version` remains `1.0`. Pages adopts `1.1` because it
consumes runtime context/scenario fields. Deferred consumers may remain on compatible `1.0` until
they adopt that surface.

The module-owned `compose_fly_page_builder_handlers` entrypoint fixes server composition order:
rollout flags, guarded service, authorization and contextual ports. GraphQL and Leptos capability
endpoints delegate through that composition root.

`ConsumerPropertyEditorSchema`, `ConsumerPropertyEditorPort` and
`ConsumerPropertyEditorRuntime` form the framework-neutral consumer-properties boundary. Page Builder
resolves the exact registered property schema from `ContributionAssemblyResult`, requires byte-for-byte
schema equality with the runtime, loads an optimistic-revision snapshot through the consumer port and
returns only a typed save receipt. The current Leptos panel is an adapter; persistence, transport,
revision semantics and field values remain consumer-owned. A facade may supply the runtime directly,
or an owner composition root may provide it through Leptos context. The exported
`ConsumerPropertiesPanel` can render in a canvas or standalone host without transferring persistence
ownership. The same contract is intended for a future Dioxus adapter without changing consumer
persistence.

Marker: `admin-provider-status-source-ready`.

The admin FFA now has a typed provider-status seam. `PageBuilderAdminProviderStatus` carries the
exact `BuilderCapabilityFlags` used by a consumer composition plus an optional
`ProviderHealthSnapshot`. Missing health is represented as `unobserved`, never as healthy. Provider
status can only narrow the host's already evaluated tenant/RBAC capabilities: invalid flags,
`builder_off` or observed unavailable health force read-only; degraded health or `publish_off`
disable publish; `properties_off` disables properties; and `preview_off` disables the server-preview
control and its click path. The capability panel shows provider control state, observed health, host
provider policy, rollout flags and observed degradation reasons separately. No fallback editor is
mounted.

`rustok-pages` is the first production contextual consumer. Preview projects the active Fly page,
passes selected runtime context/scenario and rejects late responses when project hash, active page,
context or scenario changed. Pages registers `rustok.pages.metadata` with six typed fields and
provides a port that loads through `fetch_page`, saves through `patch_page_metadata`, binds the command
to `pages:{page_id}:metadata:v{version}`, rejects stale versions and never writes the Fly document.
The canonical panel is mounted in the Fly properties column for draft workspaces and in the
Pages-owned standalone published surface without mounting an editable Fly canvas. The bespoke
`PageMetadataEditor` and its direct workspace persistence path are removed.

Pages exposes the same `pages_builder_capability_flags()` through `PagesBuilderFacade::provider_status`
and through `compose_fly_page_builder_handlers`. The provider-health observation/evaluation/binding
source is now complete: Page Builder records bounded Preview/Publish observations and deployment-
aggregatable metrics/freshness, the exact-target evaluator applies the canonical provider SLO policy,
owner acceptance preserves the remaining `health_valid_until`, and Pages has a fail-closed server
binding plus typed transport into workspace, authoritative SSR, standalone browser-intent and
non-mutating capability preflight. A missing, invalid, expired or uninstalled accepted packet remains
`unobserved`; source inspection never fabricates current deployment health. Configured rollout flags
and observed provider health remain separate inputs, and `effective_provider_runtime_flags` can only
narrow the already-authorized result.

The metadata owner port also exposes a private source-test transport seam. Production still delegates
to the same Pages fetch and patch transports. Focused regressions require the current metadata version
to be rechecked before patch transport, require exact `REVISION_CONFLICT` on stale input with zero
patch calls, and record a metadata-only request while an external dirty Fly sentinel remains unchanged.
These regressions and the corresponding static evidence are source-ready and unvalidated; no executed
packet is claimed.

For durable page publication, Pages owns one atomic service boundary:

```text
PublishPageInput
  -> exact metadata/body revision checks
  -> reviewed runtime and promoted scenario/context check
  -> sanitize_static_landing_project
  -> compile_materialized_static_landing
  -> immutable artifact persistence and bindings
  -> published page state
  -> transactional NodeUpdated/NodePublished outbox
  -> page_publish_operations receipt + exact immutable artifact manifest
  -> commit
```

The durable receipt is unique by `(tenant_id, page_id, idempotency_key)` and stores SHA-256 request,
sanitization-set and artifact-set hashes, the review hash and result version. The sanitization-set hash
therefore transitively binds the versioned static policy hash for every locale. Exact replay returns the
stored receipt without rebuilding artifacts or emitting duplicate events. Reusing the key for a
different version/body-revision/runtime review fails closed. The selected reviewed scenario/context
must also match the promoted runtime baseline when one exists. Every new receipt snapshots the exact
locale-to-artifact membership in `page_publish_operation_artifacts`; its canonical hash must equal the
receipt artifact-set hash in the same transaction.

Immutable landing records retain nullable `materialization_hash`, `materialization_identity` and
`runtime_snapshots`. New records require all three and use a five-part key ending in
`materialization_hash`. Legacy records remain readable only with all evidence columns `NULL` and a
valid Fly artifact; partial evidence is rejected. Storefront reads reconstruct and verify the full
materialization envelope before returning HTML.

Pages public publication crosses the reviewed boundary:

- GraphQL requires `PublishGqlPageInput` and returns `GqlPublishPageResult`;
- HTTP exposes `POST /api/admin/pages/{id}/publish` with
  `PublishPageInput -> PublishPageResult`;
- the Leptos admin GraphQL adapter gathers all localized body revisions, prepares a reviewed runtime,
  generates a deterministic snapshot idempotency key and consumes `PublishPageReceipt`;
- `PublishScenarioSelectorPanel` renders the promoted baseline scenarios next to the regression
  baseline panel and tracks baseline capture/import/clear through one shared reactive signal;
- selection is scoped by `page_id + baseline_hash` and stores only the selected scenario id in browser
  session storage; raw runtime context is never stored;
- a one-scenario baseline is selected automatically; multiple scenarios require an explicit exact
  selection, and a missing, stale or foreign selection fails closed in the Pages transport;
- `PageService::create` cannot publish or compile through a default runtime.

The correlation path is `builder write -> Pages publish -> storefront read`.
Pages applies the reviewed runtime only after the builder write is persisted,
and storefront read loads the bound immutable artifact through the native
server adapter; it never requires a builder capability at render time.

Pages also owns an immutable rollback boundary. `PageService::rollback_to_previous` locks the
published page, verifies the active artifact set, resolves the latest activation receipt by page result
version and follows rollback receipts to their referenced publish operation. It then selects only an
older distinct publish receipt, verifies its immutable manifest, replaces every locale binding,
advances the page version, emits `NodeUpdated` and `NodePublished`, and stores a separate idempotent
rollback receipt in one transaction. Repair-aware current cursor reconstruction and explicit repeated
physical-loss recovery are source-ready; historical rollback targets still require original manifests
and live immutable artifacts. Rollback reuses immutable artifacts only: it does not call the Page
Builder sanitizer, runtime materializer or compiler. GraphQL, HTTP, OpenAPI, browser retry identity and
the Pages admin prepare/confirm control are connected.

The mixed legacy lifecycle has been removed. Non-builder pages use explicitly named
`publish_non_builder` / `publish_non_builder_if_current`; both check before and inside the transaction
that no GrapesJS/Fly body exists. A builder document receives
`PAGE_BUILDER_REVIEWED_PUBLISH_REQUIRED` and cannot reach artifact compilation or a raw lifecycle
transition.

Pages owns the post-commit cache boundary. `PageCacheInvalidationEventHandler` consumes page
`NodeUpdated`, `NodePublished`, `NodeUnpublished` and `NodeDeleted` events, rotates bounded tenant-wide
`route`, `page` and `artifact` generations and validates an event/correlation-bound receipt before
acknowledging success. `PagesCacheReadRuntime` supplies generation-aware bounded JSON reads. The
composite storefront response binds all three generations; artifact HTTP delivery binds the artifact
generation. Module/channel authorization precedes lookup, and cache fill follows owner source and
artifact-integrity checks. Publish, rollback and explicit repaired-binding activation reuse the same
post-commit `NodePublished` generation rotation. Cache failures fail open to source reads. Accepted
execution evidence remains open.

Authenticated real-DOM authoring, dedicated authoring JS/WASM delivery, same-origin Pages admin launch,
deterministic release composition and anonymous-authoring exclusion are source-ready. They remain
execution/rollout work rather than open source architecture gaps.

Generic editor control semantics are also source-ready after PR #3444. The merged asset, property,
style, responsive-style, trait, page and palette/layer surfaces carry programmatic control names,
scoped repeated-action names and selected-state semantics, with a static anti-drift guard. Remaining
accessibility work is executable evidence on the built surface rather than another generic-control
source slice.

Forum is the second production consumer and its Page Builder source path is complete through canonical
module metadata, Fly component/block registration, `ContributionAdapter`, owner preview and owner-backed
property editing. Provider-neutral Page Builder host ports compose Forum only when tenant/module/RBAC
admission succeeds; Forum persistence, visibility, widget schemas, validation and authorization remain
Forum-owned. Exact-source browser, runtime authorization/visibility and deployed server-function
attestation harnesses are retained source. Forum Wave admission is also source-ready and requires those
future execution packets plus `pages_reference_consumer_gate_acceptance_v1` on the same exact source
commit, with deployment-bound packets correlated to the same immutable RepoDigest. The admission step
still does not execute or accept the observed control-plane Wave.

The explicit `pages_reference_consumer_gate` source contract remains fail-closed with `accepted = false`,
`execution_gate = pending` and rollout-candidate provider health `unobserved`. That `unobserved` value
belongs to the rollout-only candidate branch; observed health is a separate exact-source input.
`pages-reference-consumer-gate-acceptance-source.json` is source-ready and requires the rollout candidate
plus `pages_builder_provider_health_observed_acceptance_v1`, explicit owner decision and explicit
rollback disposition. The next Page Builder/Pages/Forum work is maintainer execution of those evidence
and decision packets, not another production-consumer or provider-health architecture slice.

## Machine-readable contracts

- `contracts/page-builder-service-boundary.json` records capability/preview ports and composition.
- `contracts/page-builder-consumer-properties.json` records the framework-neutral property schema,
  port/runtime, Pages owner adapter, independent metadata revision, complete registered UI cutover and
  the source-ready metadata revision/isolation evidence registration.
- `contracts/page-builder-fba-registry.json` records provider/consumer versions, executable consumer
  properties, policy-bound sanitization/materialization persistence, exact publish manifests,
  immutable rollback, repair continuity and the Pages cache consumer boundary.
- `contracts/page-builder-publish-runtime-review.json` records reviewed runtime, the static publish
  policy and sanitizer v2 evidence, Pages atomic publish/rollback services, body revision identity,
  receipt schemas, replay semantics, public transport cutover, explicit ephemeral scenario selection,
  isolated non-builder lifecycle and cache invalidation/read state.
- `contracts/evidence/page-builder-admin-provider-status-source.json` records the admin provider-status
  and degraded-control source boundary without claiming current observed health or execution.
- `contracts/evidence/page-builder-provider-health-runtime-observation-source.json` plus the deployment
  metrics, identity and evaluator source contracts record the bounded observation-to-deployment-health
  architecture without making process-local samples deployment authority.
- `crates/modules/rustok-pages/contracts/evidence/pages-builder-provider-health-server-binding-source.json`,
  consumer-binding source, runtime harness source and observed-health acceptance source record the
  fail-closed Pages binding and historical observed-health evidence/owner-decision boundary.
- `crates/modules/rustok-pages/contracts/evidence/pages-reference-consumer-gate-source.json` records the exact
  rollout-only Pages reference-consumer blocker; committed source remains `accepted = false`.
- `crates/modules/rustok-pages/contracts/evidence/pages-reference-consumer-gate-acceptance-source.json` records
  the explicit dual-input gate owner/rollback decision source over the rollout candidate and accepted
  observed-health evidence.
- `crates/modules/rustok-forum/contracts/evidence/forum-page-builder-wave-admission-source.json` records the
  exact-source/deployment correlation required before an observed Forum control-plane Wave may start.
- `scripts/verify/verify-page-builder-admin-accessibility.mjs` source-locks generic editor programmatic
  names, scoped repeated actions and selected-state semantics without claiming browser conformance.
- `docs/modules/pages-page-builder-parity-accessibility-actualization-2026-08-12.md` records the current
  accessibility/parity source cursor and keeps executable accessibility evidence separate.
- `scripts/verify/verify-page-builder-admin-provider-status.mjs` source-locks the provider status seam,
  fail-closed capability narrowing, server-preview control and Pages server/UI rollout-flag identity.
- `scripts/verify/verify-page-builder-publish-runtime-review.mjs` source-locks reviewed runtime,
  policy-bound sanitization, exact materialized rechecks and core atomic invariants.
- `scripts/verify/verify-page-builder-publish-transport-cutover.mjs` forbids public legacy/default
  publication and source-locks GraphQL, HTTP, admin reviewed DTO/receipt, scenario-selection and
  non-builder lifecycle boundaries.
- `crates/modules/rustok-pages/scripts/verify/verify-pages-reference-consumer-gate.mjs` source-locks the Pages
  gate identity, profile requirements, owner-read availability, Forum source state and no-live-claim
  boundary.
- `crates/modules/rustok-pages/scripts/verify/verify-pages-reference-consumer-gate-acceptance.mjs` source-locks
  exact candidate + observed-health lineage, owner/rollback decisions and non-promotion boundaries.
- `scripts/verify/verify-forum-page-builder-wave-admission.mjs` source-locks accepted-gate consumption,
  Forum evidence lineage and continued observed-Wave pending state.
- `crates/modules/rustok-pages/scripts/verify/verify-pages-metadata-properties.mjs` source-locks exact
  contribution-schema binding, Pages ownership, optimistic metadata revision, registered draft and
  published surfaces, legacy-form absence and the absence of production Fly document writes.
- `crates/modules/rustok-pages/scripts/verify/verify-pages-metadata-revision-isolation.mjs` source-locks
  conflict-before-patch ordering, exact stale conflict, metadata-only transport shape, dirty Fly
  isolation regressions and the unvalidated machine evidence boundary.
- `crates/modules/rustok-pages/scripts/verify/verify-pages-cache-invalidation.mjs` source-locks Pages ownership
  of cache scopes/keys, event-driven invalidation, neutral server capabilities and authorization/cache/
  owner-source ordering in storefront and artifact readers.
- `crates/modules/rustok-pages/scripts/verify/verify-pages-artifact-rollback.mjs` source-locks exact publish
  manifests, activation-cursor rollback ordering, immutable-only reuse, typed receipts and public
  transports.

## FFA/FBA status

- **FFA:** `core_transport_ui` for the browser-host slice. Explicit promoted-scenario selection,
  typed rollback control, generation-aware Pages storefront/artifact readers, registered draft and
  published Pages metadata properties, typed admin provider-status/degraded-control seams, generic
  editor source-level accessibility semantics and the Forum second-consumer host composition are
  source-connected. Provider-health observation/evaluator/binding/consumer source, observed-health
  runtime harness/owner acceptance, Pages gate acceptance and Forum Wave admission are source-ready;
  their maintainer execution and accepted observed evidence, inline edit, anonymous bundle,
  accessibility browser evidence and Forum browser evidence remain open.
- **FBA:** `boundary_ready` for preview, consumer-property contracts and policy-bound
  sanitization/materialization, and `service_and_public_transport_integrated` for Pages reviewed
  publication, immutable rollback/repair continuity and Forum owner-preserving contribution runtime
  source. The default-runtime lifecycle is removed and source-level cache invalidation/read boundaries
  are connected; executed Pages gate/sanitizer/rollback/repair/cache proof, accepted observed-health
  evidence, Forum runtime evidence/admission execution, observed Wave and rollout evidence remain open.
- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`
- **Evidence:**
  - `admin/src/provider_status.rs`;
  - `admin/src/transport/mod.rs`;
  - `admin/src/editor/capability_controls.rs`;
  - `admin/src/editor/server_preview.rs`;
  - `admin/src/editor/modular_canvas.rs`;
  - `admin/src/editor/consumer_properties.rs`;
  - `admin/src/editor/adapter_workspace.rs`;
  - `admin/src/editor/toolbar.rs`;
  - `admin/src/editor/trait_panel.rs`;
  - `admin/src/ui/leptos.rs`;
  - `admin/src/ui/browser_adapter.rs`;
  - `admin/src/core/mod.rs`;
  - `crates/ui/fly/leptos/src/editor.rs`;
  - `crates/ui/fly/browser/assets/fly-browser.js`;
  - `scripts/verify/verify-fly-ssr-control-contract.mjs`;
  - `scripts/verify/verify-page-builder-admin-accessibility.mjs`;
  - `contracts/page-builder-consumer-properties.json`;
  - `ports/src/publish_runtime.rs`;
  - `src/static_publish_policy.rs`;
  - `src/static_publish_resource_limits.rs`;
  - `src/publish_sanitization.rs`;
  - `src/static_landing.rs`;
  - `src/static_landing_materialization.rs`;
  - `contracts/page-builder-publish-runtime-review.json`;
  - `contracts/page-builder-fba-registry.json`;
  - `admin/src/publish_scenario_selection.rs`;
  - `admin/src/editor/publish_scenario_selector.rs`;
  - `crates/modules/rustok-pages/admin/src/builder.rs`;
  - `crates/modules/rustok-pages/admin/src/contributions.rs`;
  - `crates/modules/rustok-pages/admin/src/metadata_properties.rs`;
  - `crates/modules/rustok-pages/admin/src/standalone_metadata.rs`;
  - `crates/modules/rustok-pages/admin/src/lib.rs`;
  - `crates/modules/rustok-pages/contracts/evidence/pages-builder-provider-health-server-binding-source.json`;
  - `crates/modules/rustok-pages/contracts/evidence/pages-builder-provider-health-runtime-harness-source.json`;
  - `crates/modules/rustok-pages/contracts/evidence/pages-builder-provider-health-observed-acceptance-source.json`;
  - `crates/modules/rustok-pages/contracts/evidence/pages-reference-consumer-gate-source.json`;
  - `crates/modules/rustok-pages/contracts/evidence/pages-reference-consumer-gate-acceptance-source.json`;
  - `crates/modules/rustok-forum/contracts/evidence/forum-page-builder-wave-admission-source.json`;
  - `crates/modules/rustok-pages/contracts/evidence/pages-metadata-revision-isolation-source.json`;
  - `crates/modules/rustok-pages/scripts/verify/verify-pages-reference-consumer-gate.mjs`;
  - `crates/modules/rustok-pages/scripts/verify/verify-pages-reference-consumer-gate-acceptance.mjs`;
  - `scripts/verify/verify-forum-page-builder-wave-admission.mjs`;
  - `crates/modules/rustok-pages/scripts/verify/verify-pages-metadata-properties.mjs`;
  - `crates/modules/rustok-pages/scripts/verify/verify-pages-metadata-revision-isolation.mjs`;
  - `crates/modules/rustok-pages/src/dto/page.rs`;
  - `crates/modules/rustok-pages/src/services/page/reviewed_publish.rs`;
  - `crates/modules/rustok-pages/src/services/page/rollback.rs`;
  - `crates/modules/rustok-pages/src/services/page/artifact_set.rs`;
  - `crates/modules/rustok-pages/src/services/page/publish_manifest.rs`;
  - `crates/modules/rustok-pages/src/services/page/lifecycle.rs`;
  - `crates/modules/rustok-pages/src/cache_invalidation.rs`;
  - `crates/modules/rustok-pages/storefront/src/transport/native_server_adapter.rs`;
  - `crates/modules/rustok-pages/src/controllers/mod.rs`;
  - `apps/server/src/services/pages_cache_invalidation.rs`;
  - `apps/server/src/services/module_event_dispatcher.rs`;
  - `crates/modules/rustok-pages/src/graphql/mutation.rs`;
  - `crates/modules/rustok-pages/src/http.rs`;
  - `crates/modules/rustok-pages/admin/src/transport/graphql_adapter.rs`;
  - `crates/modules/rustok-pages/src/entities/page_publish_operation.rs`;
  - `crates/modules/rustok-pages/src/entities/page_publish_operation_artifact.rs`;
  - `crates/modules/rustok-pages/src/entities/page_rollback_operation.rs`;
  - `crates/modules/rustok-pages/src/migrations/m20260722_000009_create_page_rollback_operations.rs`;
  - `scripts/verify/verify-page-builder-publish-runtime-review.mjs`;
  - `scripts/verify/verify-page-builder-publish-transport-cutover.mjs`;
  - `crates/modules/rustok-pages/scripts/verify/verify-pages-cache-invalidation.mjs`;
  - `crates/modules/rustok-pages/scripts/verify/verify-pages-artifact-rollback.mjs`.

## Open results

1. Run and retain the focused stale metadata revision and dirty Fly isolation packets.
2. Retain a published metadata browser packet proving the registered save advances only metadata
   version while the editable Fly canvas remains unmounted.
3. Retain an accepted sanitizer/resource-limit packet covering unsafe authoring input, global budgets
   and runtime-injected URL/CSS rejection with policy hash, reviewed publish receipt and zero persisted
   artifact/event side effects.
4. Retain accepted publish, rollback and repair cache packets correlating receipt, `NodePublished`,
   handler receipt, generation rotation and storefront/artifact cache miss/refill.
5. Execute the exact provider-health maintainer chain for one deployment: capture exact target identity,
   evaluate deployment metrics/freshness, take the binding-owner decision, install the accepted binding
   packet while its lease is live, run the observed-health consumer harness and take the retrospective
   observed-evidence owner decision. Do not infer current Ready/Degraded/Unavailable state from source.
6. Execute the rollout-only reference candidate, combine it with owner-accepted observed-health evidence,
   and take the explicit Pages gate owner + rollback decision. Committed source remains
   `pages_reference_consumer_gate.accepted = false` until that maintainer-owned packet exists.
7. Execute Forum browser/runtime/server-function evidence on the same exact source/deployment boundary,
   run `forum_page_builder_wave_admission_v1`, then perform the separate observed control-plane Wave with
   audit trail, fallback profiles, metrics/traces, rollback decision, approvals and waivers before owner
   review.
8. Retain generic editor keyboard/focus/accessible-name/state/browser/screen-reader evidence on the built
   admin surface. Source semantics and the static guard are already ready.
9. The Dioxus Page Builder host renderer is now source-integrated under
   `admin/src/ui/dioxus.rs` and `dioxus_canvas.rs`. It reuses the canonical
   Page Builder capability/runtime DTOs and the `fly-dioxus` / `fly-web`
   iframe bridge. It deliberately does not render `PageBuilderBrowserModuleDescriptor`,
   which belongs to the classic SSR JavaScript adapter path. Remaining evidence:
   Dioxus WASM compilation, mounted iframe/drag/resize behavior, save/recovery
   interaction, and the complete adapter audit.
10. Promote FFA/FBA only after observed Pages/Forum evidence and provider-health requirements are met.

## Verification

- `node scripts/verify/verify-page-builder-admin-accessibility.mjs`;
- `node scripts/verify/verify-pages-page-builder-accessibility-plan-sync.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-pages-page-builder-plan-parity.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-admin-provider-status.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-provider-health-runtime-observation.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-provider-health-deployment-metrics.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-provider-health-deployment-identity.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-provider-health-deployment-evaluator.mjs`;
- `node crates/modules/rustok-pages/scripts/verify/verify-pages-builder-provider-health-server-binding.mjs`;
- `node crates/modules/rustok-pages/scripts/verify/verify-pages-builder-provider-health-consumer-binding.mjs`;
- `node crates/modules/rustok-pages/scripts/verify/verify-pages-builder-provider-health-runtime-harness.mjs`;
- `node crates/modules/rustok-pages/scripts/verify/verify-pages-builder-provider-health-observed-acceptance.mjs`;
- `node crates/modules/rustok-pages/scripts/verify/verify-pages-reference-consumer-gate-acceptance.mjs`;
- `node scripts/verify/verify-forum-page-builder-wave-admission.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-static-publish-resource-limits.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-preview-runtime-contract.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-publish-runtime-review.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-publish-transport-cutover.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-transport-bridge.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-endpoint-adapters.mjs`;
- `node crates/modules/rustok-pages/scripts/verify/verify-pages-reference-consumer-gate.mjs`;
- `node scripts/verify/verify-forum-page-builder-contribution-metadata.mjs`;
- `node scripts/verify/verify-forum-page-builder-browser-evidence-harness.mjs`;
- `node scripts/verify/verify-forum-page-builder-runtime-authorization-evidence.mjs`;
- `node scripts/verify/verify-forum-page-builder-serverfn-deployment-attestation.mjs`;
- `node crates/modules/rustok-pages/scripts/verify/verify-pages-metadata-properties.mjs`;
- `node crates/modules/rustok-pages/scripts/verify/verify-pages-metadata-revision-isolation.mjs`;
- `cargo test -p rustok-pages-admin stale_metadata_revision_short_circuits_before_patch_transport`;
- `cargo test -p rustok-pages-admin metadata_save_is_document_free_and_preserves_dirty_fly_state`;
- `node crates/modules/rustok-pages/scripts/verify/verify-pages-cache-invalidation.mjs`;
- `node crates/modules/rustok-pages/scripts/verify/verify-pages-artifact-rollback.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-adapter-seams.mjs`;
- `node crates/modules/rustok-page-builder/scripts/verify/verify-page-builder-fba-baseline.mjs`;
- `cargo test -p rustok-page-builder --all-targets --all-features`;
- `cargo test -p rustok-pages --lib`;
- `cargo xtask module validate page_builder`.

The focused source verifiers are executed by `.github/workflows/pages-page-builder-parity.yml`.
Environment-bound browser, provider-health, rollout and database evidence remains maintainer execution.

## Boundaries

- Fly owns the project domain, runtime materialization and validation/rendering semantics.
- Page Builder owns capability delivery, framework-neutral consumer-property and admin-provider-status
  contracts and adapters, preview/review/sanitization/materialization contracts, canonical health policy,
  process-local observation/metrics source, deployment evaluator contract, authorization, transport
  envelopes, feature profiles and server composition order.
- Pages owns property values, optimistic revisions, persistence, publication lifecycle, exact artifact
  manifests, rollback/repair, receipts, cache scope/key policy and the fail-closed binding of a
  maintainer-accepted deployment-health packet into its consumer surfaces. Missing/expired binding remains
  `unobserved`; Pages does not invent deployment health from process-local samples.
- Forum remains owner of Forum widget configuration/schema/validation, owner data reads, visibility and
  authorization even when Page Builder hosts its contribution surfaces. Forum Wave admission only
  correlates accepted Pages/Forum evidence and does not own the observed Wave result.
- Cache/server infrastructure owns shared connection, byte storage and generation primitives only.
- Host frameworks render or bind module surfaces and do not define provider-local contracts.

### Public capability contract packaging pass

The canonical FBA owner package is now `rustok-page-builder-ports`, without a
separate module identity. The capability request/result and typed error catalog,
contextual service/consumer persistence and renderer ports, and reviewed
publication runtime identity move there without changes to wire keys, operation
ordering or hash formats. Pages consumes the review contract in the domain API,
reviewed publish and retained-source rebuild; Pages admin and Page Builder admin
use the same request/result types. The base package depends on the pure Fly
depth validator, not Page Builder runtime, database, server or transport
implementations. The existing guarded native pipeline remains responsible for
authorization, rollout, policy checks and Fly validation before invoking the
consumer renderer/storage port. Static layout/starter preview, deterministic
materialization, immutable artifact verification and Pages transaction/receipt
ownership remain distinct. There is no claim of a new remote provider, standalone
service, or remote publication atomicity. The remaining native engine dependency
must be classified/extracted separately rather than relabeled as a port.

The locked local owner/consumer packet on base `918ce55e27` passed 419 tests:
195 native Builder unit, 14 Builder preview/release integration, five contract
(unit and standalone-consumer fixture in the combined profile), 157 Pages unit,
25 Pages SQLite (explicit rebuild, public landing GraphQL, reviewed layout and
selected immutable artifact), and 23 SSR Storefront unit/integration. The locked
isolated package tree contains Fly but no Page Builder root, ORM, SQLx, Axum or
native runtime dependency. Architecture guard, table checker, remediation gate
and scoped contract/source parity gates passed; those source gates do not
constitute browser or remote-profile execution evidence. The separate locked isolated ports run also passed all five contract tests;
`cargo xtask module lint page_builder --fba` passed. Both actual Leptos SSR admin
packages passed 523 unit tests (340 Builder admin + 183 Pages admin) after
placing the six existing editor runtime test fixtures inside a real Leptos
Owner scope. No production editor transition changed. Total distinct tests:
942, plus the five repeated in an isolated no-server profile; zero final
failures. The Pages admin hydrate profile (including Builder admin) also passed
`cargo check --locked --offline -p rustok-pages-admin --no-default-features
--features hydrate --target wasm32-unknown-unknown`. No PostgreSQL restart,
remote-provider deployment or mounted browser acceptance is claimed.


### Portable rollout and scenario evidence cut

The same nested ports package now owns provider SLO evaluation, configured rollout
normalization, narrowing policy and errors, and the common observation sample floor.
The runtime-owned bounded window/telemetry remains process-local; Pages still
verifies the exact deployment binding and never substitutes that window for
maintainer-accepted evidence. No provider-selection or admission behavior changes.

Scenario context and matrix/snapshot projections, baseline envelope and hash
validation, comparison and release policy, API DTOs, and contextual baseline
storage trait are portable. Actual candidate capture, document decoding and host
form-provider rendering stay in the native module; the shared pure release
evaluation does not capture for disabled/missing/invalid baselines. The native
owner supplies its renderer, not a caller's approval result. Snapshot fingerprints,
baseline SHA-256/retired FNV acceptance and upgrade, JSON keys, marker-only baseline
capture versus host-resolved artifact snapshots, Pages CAS/journal, publication
locks and retained-artifact serving remain unchanged. No remote binding is claimed.

The next remaining root dependency work is to separate deterministic native engine
composition from portable artifact-envelope verification, classifying each caller
by operation before changing declarations.


Locked local verification on `8b1b4b49fd`: the backend/SSR packet passed
424 distinct cases after updating the pre-existing journal fixture to assert
the retained predecessor on delete (the production behavior was already
established by `90865e73a57`). This includes 192 Builder unit, 14 Builder
preview/release integration, 10 portable unit/independent consumer, 157 Pages
unit, 28 Pages SQLite integration and 23 Storefront SSR unit/integration.
Both admin packages passed 523 unit tests (340 + 183), bringing the distinct
total to 947; the 10 portable cases also passed in the isolated default
contract-only profile. Pages admin WASM hydrate typecheck passed, with Builder
admin transitively compiled. FBA layout, architecture dependency guard, locked
table, remediation gate and affected source checks passed. CodeGraph resolves
the moved contracts to the nested package. PostgreSQL restart, deployed provider
health, remote execution and mounted browser acceptance remain separate.


### Portable retained artifact integrity cut

On base `9369ab056d`, the nested `rustok-page-builder-ports` package owns the
static artifact/build/page/registry/section envelopes and their SHA-256
construction and integrity validation, and the runtime materialization
identity/envelope, contextual digest and exact snapshot-to-document checks.
The native compiler still captures the source, registry, render policy and
actual rendered bytes, constructs the envelope through the shared hash
implementation, and enforces existing source and lowered-document policy.
The separate retained artifact reader and operator audit in Pages now import
the portable type and verifier directly, as do reviewed publish/rebuild
callers for the corresponding results. This does not change any persisted JSON
keys, hashes, selection, SSR serving permission, transaction/receipt boundaries,
or Pages' existing distinction between all-absent legacy evidence and partial
evidence. The native compiler and sanitized-source full validation are not
replaced with serialized assertions or a live provider requirement.

The remaining native engine calls require operation-level classification.
First extract the shared document-format marker and shallow wire validation
(currently in native `document.rs`) used even by Pages' immutable selection,
then classify the Blog/Shop/Forum slot schema and portable static render policy.
Keep real draft/starter preview, reviewed publication, exact-source rebuild,
full source sanitization and forum-layout analysis on the deterministic native
execution path until their ownership and provider composition are explicit.
Neither published reads nor rollback should depend on runtime availability.
No claim of remote deployment.


Locked/offline local verification on `9369ab056d`: 421 distinct scoped tests
passed, zero final failures (192 native Builder unit, 17 Builder integration,
12 portable unit and independent fixtures, 157 Pages unit, 20 Pages
artifact/cache/rollback/repair/SQLite integration, and 23 SSR Storefront cases).
The pre-existing empty-audit test had attempted to delete an FK-protected
published artifact; it now audits an actual unpublished page, and all six
audit cases pass. The isolated ports package repeated all 12 tests without
owner runtime; its normal/build dependency tree contains pure Fly and
rustok-api, not the Builder root, ORM, SQLx or Axum. CodeGraph resolves
retained materialization and artifact consumers to the portable package.
Architecture dependency guard, locked FBA declaration table, remediation gate,
formatting and the focused artifact source/evidence verifiers passed. The
cold target was rebuilt after disk cleanup. Browser deployment, PostgreSQL
restart, remote provider acceptance, and unrelated admin/WASM checks were
not run for this backend-only cut; no new strict layout binary run is claimed.


### Portable document and authored slot contracts

On base `9369ab056d` the existing ports package now owns the original
`grapesjs` marker and shallow document-wire validation, the exact inert
Blog/Shop/Forum slot attributes, closed options, bounded label/category
parsers, and authoring/starter Fly node builders. Existing versioned wire
markers and defaults are preserved; no legacy root aliases remain.
The native compiler and all Pages previews use one portable
`static_publish_render_policy` value. Full source validation, actual runtime
rendering, HTML DOM discovery (including empty-slot and route placement
checks), selected owner admission and domain reads remain where they were.
Pages and both admin surfaces import the portable schema directly; Builder
storefront consumes it directly and preserves the host-facing composition
API. No new module identity, independently deployed authority, raw provider
credentials, or change to publication receipts, stored bytes or UI/wire shape.

Pages backend's literal owner-root references now number 14 across 10 source
files (including the native starter test). Immutable artifact service and
read/selection paths no longer import the root marker. Next classify the
actual remaining source sanitization, native deterministic compilation,
scenario candidate evaluation and Forum artifact-layout analysis; mark
pure value/policy helpers separately from execution, and preserve historical
artifact verification and Pages transaction ownership.


Locked/offline local verification: 508 backend/SSR cases passed after fixing
two pre-existing fixture discrepancies (the storefront expected CSS omitted
the existing Forum heading-fallback rule; the old SQLite migration fixture
inserted string UUIDs rather than the normal bound UUID representation).
Both Leptos SSR admin packages passed 523 cases (340 Builder + 183 Pages);
total 1031 distinct Rust tests, zero final scoped failures. All 22 portable
cases repeated successfully in the isolated ports-only profile, including
document and slot inventory/authoring, UUID bounds, policy and retained
artifact cases. Combined Pages admin/storefront WASM hydrate typecheck
passed. Next storefront ran 68 cases and targeted Next admin ran 24
starter/route/schema/authority cases, all passing. The broader Next admin
file has a separate stale navigation assertion (one child expected, two
existing children: All Pages and Homepages); no navigation behavior was
changed in this cut. Architecture and locked declaration-table guards,
CodeGraph, formatting, Fly admin/browser-runtime source gate, artifact and
inline-consumer source gates passed. No mounted browser or PostgreSQL
deployment execution or new strict layout-binary run is claimed.


### Portable static policy, resource and sanitization evidence cut

The existing nested ports now owns the canonical static-publication policy
manifest, resource budgets and typed evidence/errors; native implementations
retain every actual symbol-expanded policy check, bounded resource traversal
and byte counter. The envelope's format and policy identity, canonical JSON
hash tuple and accessor methods are portable. The new
`verify_envelope_integrity` checks object/decode bounds and digest only; it is
not full source validation or permission to publish. Native
`verify_sanitized_static_landing_project` explicitly recomputes the evidence,
prepares the document, checks the full current policy and global resource
limits. Every existing full-integrity caller uses that function, including
reviewed publish, retained provenance, exact rebuild, layout freshness and
layout preview. Native workflow test filters and execution source gates stay
attached to actual validators; no workflow change, new format, relaxed rule,
registry promotion, altered retained SHA payload, or cross-database atomicity
claim is introduced. Evidence source lists include the portable declarations.
The remaining native execution work is to separate renderer, sanitizer,
scenario evaluator and Forum artifact analysis by actual call operation
without making immutable reads require a live provider.


Locked/offline local verification on `9369ab056d`: 411 distinct scoped
backend/SSR tests passed, zero final failures (186 native Builder unit,
3 static policy integration, 25 portable, 157 Pages unit, 17 Pages
reviewed-publish/rebuild/repair/audit/selected-artifact SQLite, 23 SSR
Storefront cases). All 25 portable cases repeated successfully in the
isolated ports-only profile; the dependency tree has pure Fly and
rustok-api, not the owner root, ORM, SQLx or Axum. The tests pin the existing
canonical JSON hash tuple, current policy and resource evidence, depth bound
and demonstrate that a hash-consistent malformed source is rejected by
native full revalidation. The compiler originally reported an incremental
fingerprint ICE; rebuilding only the affected Pages incremental cache
resolved it. CodeGraph identifies the five Pages revalidation callers.
Architecture dependency guard, locked table, formatting, remediation gate
and focused source/evidence verifiers passed. The existing CI workflow
and exact native test filters are unchanged; no new workflow, PostgreSQL,
browser, or remote execution evidence was generated. No UI code changed.


### Trusted native computation contracts

On `9369ab056d`, three actual computation operations now expose owner-defined
contracts with concrete build-selected native implementations:
`PageBuilderDocumentRenderingPort` / `PageBuilderRenderer`,
`PageBuilderStaticLandingPort` / `PageBuilderStaticLandingEngine`, and
`PageBuilderRuntimeScenarioReleasePort` /
`PageBuilderRuntimeScenarioReleaseInspector`. Existing free root rendering,
sanitization, compilation and scenario entry points are replaced by the
contract calls at all repository-owned consumer sites. Native static methods
delegate only to the one fixed implementation; full source revalidation and
exact candidate capture still execute. No runtime provider selection or
contextual authorization is added: these computations receive document
data, not owner records. Preview authorization remains in the contextual
preview capability. Pages remains responsible for all grants, locks,
receipt/CAS, exact retained-source provenance, artifact binding, and rollback.
No live provider call is introduced into immutable artifact reads.

The portable render DTOs and locale context preserve the prior wire shape
and defaults. The context uses the same platform normalization even without
Fly default features; native request negotiation remains separate. The
Forum plan, surface, issue and placement check now live in ports. The
native parser still must reject malformed, occupied, duplicate and
wrong-surface markers at assignment and public layout read; tolerant
discovery is not an admission result. Both Leptos surfaces use the portable
types directly. Registry metadata explicitly labels the three interfaces
as trusted embedded-only and denies remote selection. The remaining root
pair is a real native implementation dependency, not an unconverted DTO.
Next qualify composition and independent host binding before moving that
dependency out of Pages; do not introduce a silent fallback or make
historical reads invoke Builder. No deployment/remote acceptance claim.

Locked/offline local verification on `9369ab056d`: 1040 distinct scoped
Rust tests passed (186 native Builder unit, 6 Builder integrations, 27
portable, 56 Builder Storefront, 157 Pages unit, 60 Pages SQLite, 25 Pages
Storefront/SSR and 523 paired admin cases), zero failures. The 27 portable
cases also passed in isolation with no Builder root/ORM/runtime dependency.
The same native preview/static parity test now runs full sanitization,
authoritative verification and materialized compilation through the actual
static port; render and reviewed scenario fixtures call the real trait
objects. The optional WASM inline editor check initially exposed an existing
missing gated `fly-leptos` real-DOM subscription re-export; the canonical
browser facade now re-exports the existing `fly-web` operation only for
wasm-client and wasm32. Both Pages admin and storefront hydrate/inline-edit
profiles typecheck. No authorization, grant, browser event or DOM behavior
is changed by that facade correction. Architecture/table, CodeGraph,
remediation, formatting and native runtime, sanitization, scenario,
multilingual, interaction, SSR-first and rebuild/provenance source guards
passed. PostgreSQL runtime, mounted browser and independently deployed
provider acceptance remain separate; no new strict layout-binary run is
claimed.
The changed PostgreSQL JSONB roundtrip fixture typechecked without connecting
to a database. The optional separate `rustok-starter` fixture test was
queued but cancelled before execution to avoid competing with concurrent
independent builds; Pages starter/catalog tests already passed in the
combined packet.

### Selected native scenario evaluator and independent artifact validation

The Page Builder module publishes its actual trusted
`PageBuilderRuntimeScenarioReleasePort` through the neutral runtime
extension registration. Both reviewed Pages publication (GraphQL, HTTP
and scheduled worker ingress) and the operator scenario status query
resolve the same host-selected evaluator. An explicit withdrawn slot
takes precedence over the registered native default. The Pages owner
checks baseline identity, scenario and exact reviewed context first,
then calls the fixed block-broken policy; missing evaluation capability
is a typed service-unavailable error only when a promoted baseline needs
evaluation. It never becomes an allowed evaluation or a fallback.
No baseline means no evaluator call. Owner-local baseline storage and
journal/CAS remain independent. Exact durable publication receipt replay
does not depend on the evaluator. Precompile and locked revalidation use
the same selection captured from the host for this request, not a new
remote authority. Registration is trusted embedded only.

Strict released Forum HTML inspection and the shared empty-slot DOM
predicate are pure artifact validation, now in the opt-in
`rustok-page-builder-ports/forum-layout-analysis` feature. Pages and
Builder SSR storefront directly consume the same validator; tolerant
discovery is not strict admission. The base ports package does not pull
HTML parsers; opting in adds the existing pinned pure parser/DOM
dependencies only, not Builder runtime, ORM or provider. The native
workflow feature still runs the existing full Forum regression suite
against the actual public validator; no CI workflow change. No new
permission or data read is conferred by a valid marker.

The remaining direct root dependency is the static landing and native
render computation implementation (10 literal source references across
8 Pages files, down from 13 across 10). The locked declaration totals
stay 70 owners / 41 ports / 90 public / 19 owner-root. Next migrate
static landing engine and renderer composition through explicit host
bindings, including importers, exact rebuild, layout freshness/preview,
and starter paths; keep immutable reads provider-free.

Locked/offline local verification on `9369ab056d`: **493** distinct
scoped tests passed, zero final failures (186 Builder unit including the
original Forum HTML suite, 23 portable including the direct strict HTML
fixture, 48 Builder SSR Storefront, 159 Pages unit with runtime scheduler
feature, 54 Pages SQLite/GraphQL integrations, and 23 Pages SSR
Storefront cases). The new SQLite test uses the actual registered
`PageBuilderModule` and `ModuleRuntimeExtensions::apply_to_host_runtime`,
not a fake evaluator: no binding and explicit withdrawal both reject
a new publication with no artifact or receipt write, selected evaluation
allows publication, and exact receipt replay succeeds after withdrawal.
All 23 scoped portable tests repeated in isolation; base tree contains
no HTML parser, the optional tree contains only the existing pure DOM
parser dependencies, neither contains Builder root/ORM/server runtime.
Pages storefront hydrate/inline-edit WASM typecheck passed. CodeGraph
resolves strict Forum validation to ports and selected scenario binding
to both owner services. Architecture guard, declaration table,
formatting/remediation and focused source/evidence gates passed.
Actual deployed host, PostgreSQL, browser and remote-provider acceptance
remain separate; no new strict layout-binary run is claimed.

### Static and renderer selection for preview, layout freshness and rebuild

On `9369ab056d` PageBuilderModule publishes the trusted native static
landing engine and document renderer as independent typed runtime extension
slots alongside the scenario evaluator. Pages captures selected bindings
from the host at the real GraphQL and HTTP ingress. An explicit withheld
slot takes precedence over a native default; no implicit fallback remains
for the migrated operations. Authorized saved/assigned layout projection,
draft layout rendering, layout assignment preview, starter and recovery
preview, and the operator's composition-freshness report use the same
selected computation and the existing fixed static policy. Real preview
uses full canonical source sanitization/verification; stale layout report
is Unverified rather than a fabricated difference when the engine is absent.
Original access checks, read snapshots, bounded preview/context and CSP
rendering remain intact. No source or catalog is changed by preview.

Exact immutable artifact rebuild selects the trusted static engine only
after retained source/provenance/review checks and existing receipt lookup,
with the same sanitizer, materialization and exact reproduction checks as
before. Missing engine is a stable unavailable error, GraphQL and REST
share the code, and REST uses 503. It never appends an artifact or writes a
receipt without the required engine. Activation, rollback, historical
artifact verification and exact rebuild receipt replay do not invoke it.
These are still native computations with no new preview/publication
authority, remote transport or provider availability dependency on
ordinary immutable reads.

The remaining production Pages root calls are only the reviewed publish
compiler and `page_publish_operation::ActiveModelBehavior::after_save`
provenance sanitizer. The latter must be moved with the owner transaction,
not replaced by an unchecked envelope or an implicit fallback. Next
introduce the explicit native transaction participant for receipt and
manifest/source verification, preserving exact aggregate revalidation and
failure rollback (including raw/forged receipt rejection), thread the same
selected static engine into reviewed publish and starter-import preflight,
propagate the binding through actual installer/worker/transport callers,
and move the remaining Pages root dependency to dev-only. This cut retains
the owner-root declaration and does not claim it has been removed.

Locked/offline local verification on `9369ab056d`: 506 distinct scoped
Rust tests passed, zero failures (186 native Builder unit, 20 portable,
48 Builder SSR Storefront, 159 Pages unit with runtime feature, 70 Pages
SQLite/GraphQL/HTTP contract integrations, and 23 Pages SSR Storefront).
A targeted repeat of the GraphQL layout usage fixture also passed after
adding explicit static-and-renderer withdrawal: existing published
composition reports Unverified, and the public page/landing response
is byte-for-byte identical in the selected and withdrawn hosts. The
starter recovery fixture independently withholds the static engine and
renderer; exact rebuild denies missing selected engine without writing
a new operation and subsequently replays a completed receipt even with
that engine withdrawn. The fixture uses the actual registered module
and neutral host transfer. CodeGraph, architecture/table, remediation,
formatting, focused rebuild/provenance, transport and source/evidence
guards passed. No new PostgreSQL, WASM, browser, deployed-profile or
remote-provider execution is claimed for this backend composition cut.

### Pages selected publication/provenance and removal of the production root edge

The reviewed publish consumer and its exact retained-source manifest no
longer construct the native static engine. GraphQL, HTTP, scheduled
publishing and starter-import composition all propagate the trusted host
selection to Pages. Advisory compile and full locked source revalidation
use the same selected static port. The explicit owner transaction participant
prepares and validates the exact artifact and sanitized-source aggregate
hashes before inserting receipt, manifest and rebuild-source rows atomically.
The raw ORM insert guard prevents unaffiliated receipt writes. No live
computation is required to replay a completed exact receipt or to serve
already bound immutable artifacts. Native computation remains in the root
module behind its registered bindings. Pages normal/build dependency
declaration targets Builder ports only; the root remains in dev fixtures
and the intentional native UI composition separately. Current inventory:
70 owners, 41 ports, 90 public and 18 owner-root pairs. No deployment,
PostgreSQL execution or remote authorization claim.

Verified on `9369ab056d`: 524 distinct scoped Rust tests passed after
correcting two old fixture-only unbound publisher compositions (186
Builder unit, 20 portable, 48 Builder SSR, 159 Pages unit with runtime,
88 Pages SQLite/GraphQL owner/repair cases, 23 Pages SSR Storefront).
The augmented actual owner transaction test passed again: withheld
static computation rejects new publication before writes, both
artifact-set and sanitized-source-set mismatches roll back artifact,
binding, page state, receipt, manifest, provenance and outbox, raw ORM
receipt insertion is rejected, and completed exact replay works
without the engine. The selected immutable SSR/public fixtures pass
with write-side provider selection and provider-free read paths.
Locked Pages normal/build tree contains `rustok-page-builder-ports`
and no `rustok-page-builder` runtime root. The updated PostgreSQL
provenance fixture compiled without a database connection. Production
`rustok-starter --features mod-pages --lib` typechecked; the added
disconnected-database starter preflight test was stopped during its
cold, broad dev-dependency build and has not executed. Installer
HTTP-host and CLI source composition were updated but their full
selected binary checks were not run here. No actual PostgreSQL,
browser, deployed host or remote-provider acceptance claimed.
Architecture declaration guard, table, focused source checks, CodeGraph,
remediation and formatting passed.
