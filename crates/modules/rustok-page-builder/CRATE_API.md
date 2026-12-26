# rustok-page-builder / CRATE_API

## Public surface

- Modules: `adapters`, `browser_host`, `composition`, `domain`, `health`, `interaction_providers`, `landing`, `landing_service`, `locale`, `module`, `publish_sanitization`, `render`, `runtime_context`, `runtime_context_compatibility`, `runtime_context_dependency`, `runtime_context_migration`, `runtime_scenario_release`, `runtime_scenario_render`, `runtime_scenario_snapshot`, `runtime_telemetry`, `service`, `static_landing`, `static_landing_materialization`, `static_publish_policy`, `transport`.
- Core Types: `PageBuilderModule`, `FlyAdapterBackedPageBuilderService`, `FlyHtmlLandingRenderer`.
- Contracts (from [`rustok-page-builder-ports`](ports/README.md), not runtime exports): `PublishPageBuilderInput`, `PreviewPageBuilderInput`, `BuilderNodePropertiesInput`, `PageBuilderCapabilityRequest`, `PageBuilderCapabilityResponse`, `PageBuilderCapabilityService`, `PageBuilderProjectStore`, `PageBuilderPreviewRenderingPort`, `PageBuilderReviewedPublishRuntime`, `ProviderHealthSnapshot`, `BuilderCapabilityFlags`, `RuntimeScenarioReleaseBaseline`, `RuntimeScenarioRenderSnapshot`, `RuntimeScenarioReleasePolicy`, `PageBuilderScenarioBaselineStore`, `StaticLandingArtifact`, `StaticLandingBuildIdentity`, `StaticLandingPage`, `PageBuilderMaterializedStaticLandingArtifact`, `PageBuilderStaticLandingMaterializationIdentity`, `PageBuilderStaticPublishPolicy`, `PageBuilderStaticPublishPolicyEvidence`, `PageBuilderStaticPublishResourceLimits`, and `PageBuilderSanitizedStaticLandingProject`. The same ports package also owns `document` (exact format and shallow JSON validation), `blog_editorial_slot`, `shop_catalog_slot`, `forum_workspace_slot` and the shared static render policy. Native capture, evaluation, actual policy/resource validation and full source revalidation remain in the root; pure scenario comparison and retained evidence verification live in ports.

- Embedded computations: `render::PageBuilderRenderer` implements
  `ports::render::PageBuilderDocumentRenderingPort`;
  `static_landing::PageBuilderStaticLandingEngine` implements
  `ports::static_landing::PageBuilderStaticLandingPort`;
  `runtime_scenario_release::PageBuilderRuntimeScenarioReleaseInspector`
  implements `ports::scenario::PageBuilderRuntimeScenarioReleasePort`.
  These fixed, trusted native adapters do not confer preview/publish authority.
  The render DTOs, locale context and Forum layout plan/surface/issues are
  direct ports imports. Native request locale negotiation uses
  `locale::locale_context_from_request`. With the opt-in
  `rustok-page-builder-ports/forum-layout-analysis` feature the portable
  artifact validator parses exact released markup, without the runtime root.
  `PageBuilderModule::register_runtime_extensions` publishes the trusted native
  scenario inspector, static landing engine and document renderer separately;
  Pages selects the relevant host binding for preview/rebuild/freshness and
  reviewed publication, including explicit transactional provenance revalidation,
  without an implicit fallback. Its production dependency is ports-only.

## Platform Capability Bindings
- `PageBuilderModule` implements `rustok_core::module::RusToKModule` and `MigrationSource`.
- Declared as `ModuleKind::Optional`.
- Self-check returns `HealthStatus::Healthy`.
- Slug: `page_builder`.
- Permissions: `Resource::Pages` with `Action::Create`, `Read`, `Update`, `Delete`, `Publish`, `Manage`.

## Domain Collaborations
- FBA-first visual authoring capability and compatibility module for RusToK.
- Integrates framework-neutral `fly` engine with backend page-builder adapters.
- Consumed by `rustok-pages` and other layout/content modules through canonical capability envelopes (`preview`, `tree`, `properties`, `publish`).
- Coordinates interaction capabilities with `rustok-forms` (`FORMS_PROVIDER_ID`).
- Publishes optional `rustok-page-builder-admin` visual composition surface.

## Minimum Contract Set

### Input DTOs/Commands
- `PublishPageBuilderInput`: `page_id`, `revision_id`, `project_data` JSON.
- `PreviewPageBuilderInput`: `page_id`, `project_data`, `PageBuilderPreviewRuntime`.
- `BuilderNodePropertiesInput`: `page_id`, `node_id`, `properties` JSON.
- `PageBuilderCapabilityRequest`: tagged enum covering `Preview`, `Tree`, `Properties`, `Publish`.
- `PageBuilderCapabilityResponse`: capability execution result.

### Domain Invariants
- Visual authoring contracts maintain vendor-neutral `grapesjs` write/read semantics.
- Mutating browser intents require the exact page ID, revision and project hash captured by the controlled workspace snapshot; missing or stale context is rejected before selection hints or document commands. Read-only selection and preview intents may remain unversioned.
- Static publish policy: strict sanitization of CSS, attributes, subresources, and URLs (`validate_static_publish_document`). The policy is a fixed compile-time contract (`PageBuilderStaticPublishPolicy::default()`), not an operator setting. Sources recorded under a superseded policy require reviewed re-publication before an exact rebuild under the current policy; already compiled artifacts remain served.
- Landing inspection checks Fly's JSON depth limit before cloning a borrowed project.
- A runtime scenario render matrix is not renderable if any case fails or if a case or the matrix itself reports an error, even when individual cases produced HTML.
- Preview/publish render parity: `rustok_page_builder_ports::landing_artifact::static_publish_render_policy()` (`allow_http: false`) is the one `RenderPolicy` used by `StaticLandingCompiler::new` and by consumer previews, so a preview never shows an `http://` resource that publication rejects.
- Materialization identity: context, locale, and scenario are deterministic components of the build artifact identity (`compile_materialized_static_landing`).
- Interaction providers: `forms-intake` exposes the host-owned `forms/submit`
  endpoint. Without it, new Forms-provider publication is blocked and existing
  dynamic rendering does not emit a form that submits to the current page.
- Rollout toggles: capability flags narrow configured rollout while keeping read paths alive.

### Events / Outbox Side Effects
- Consumer modules own document persistence and outbox event emissions; page builder remains stateless capability engine.
- Emits bounded provider SLO observations and health telemetry.

### Errors / Failure Codes
- `PageBuilderErrorKind::Validation`: schema or input validation error.
- `PageBuilderErrorKind::FeatureDisabled`: capability disabled by rollout profile (`FEATURE_DISABLED`).
- `PageBuilderErrorKind::Sanitize`: static policy or security rejection.
- `PageBuilderErrorKind::Runtime`: error during Fly project rendering or materialization.
