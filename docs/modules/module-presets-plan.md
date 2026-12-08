---
id: doc://docs/modules/module-presets-plan.md
doc_type: implementation_plan
status: active
owner: platform-architecture
language: markdown
---
# Module Presets and Installation Plan

## Scope and checkpoint

- Decision: [Module presets and installation defaults](../../DECISIONS/2026-12-08-module-presets.md).
- Baseline reviewed: `412b3ef775e7d8968d226ff42b8869f5532c54d6` (2026-12-08).
- Delivery progress: **0 / 10 acceptance stages**. MP-01 owner preset policy and complete first-party discovery inventory are source-implemented; compilation, scoped tests and owner review are pending. No install or runtime behavior is claimed.
- Next stage: MP-01 verification/owner review; MP-02 shared selection preview remains open. Update this single plan after each integrated slice with its commit, evidence and remaining blockers. A source change without required verification does not close a stage.

This is the separate feature plan for functional module sets, initial composition, optional infrastructure selection and demo content. It complements the [module control-plane plan](module-control-plane-consolidation-plan.md) and [installer owner plan](../../crates/utils/rustok-installer/docs/implementation-plan.md); it does not replace them, their lifecycle work, or any audit ledger. Track preset delivery here; owner plans link here rather than maintain competing checklists.

## 1. Accepted product rules

There are exactly two module kinds: Core (system) and Optional. A preset is a selection aid, not a third kind, a module, an installation edition, a dependency owner or a lifecycle entity.

The twelve mandatory backend modules remain `modules`, `auth`, `rbac`, `tenant`, `cache`, `channel`, `email`, `index`, `search`, `outbox`, `events`, `translation`. Their presence and backend activation cannot be removed by any preset, custom selection, direct API, CLI or build plan. User-facing UI availability does not change module kind.

- **AI:** optional, preselected in every ordinary composition, including headless and CRM; explicitly deselectable/removable. The exact twelve-core-only composition remains available when AI and all other optional selections are explicitly excluded. Include supported AI provider adapters without requiring a paid subscription, credentials, inference, or external network access to boot. Domain-specific AI bridges are selected only when AI, the consumer and all actual prerequisites are selected. Do not silently include unrelated domain modules to satisfy an optional bridge. Missing credentials show a configuration-required state; manual Translation works without AI. External inference and billing require explicit configuration, authorization, egress and budget policy.
- **Iggy Connector:** optional infrastructure; not selected by any normal preset, disabled by default, individually opt-in under advanced infrastructure. Default Events delivery uses Outbox. Installing the connector does not switch Events profiles. Changes to an active Iggy delivery route require explicit deployment-wide transition and durable drain/reconciliation; no silent fallback or loss of accepted work. Respect the [Outbox/Iggy decision](../../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md).
- **Alloy:** optional infrastructure/authoring capability, individually selectable under advanced infrastructure, off by default. Do not automatically include it in Automation or AI. Preserve the neutral sandbox foundation and its security policy independently of Alloy; an absent Alloy runner must yield a typed unavailable capability for consumers that need it. Existing persisted scripts, jobs and artifact ownership require safe lifecycle handling. See [neutral sandbox](../../DECISIONS/2026-07-11-neutral-sandbox-foundation.md).
- **Pages and Page Builder:** optional and selected in Website/CMS, with Content, Media and other dependencies. A CRM or headless deployment need not include them.
- No fixed number of optional modules or fixed edition. Multiple functional presets may be combined. Custom module selection remains available. No presets selected means the mandatory core plus explicitly selected/default AI and any manually selected extras; deselect AI to obtain exact core-only.
- Separate module installation/composition, backend activation, Admin UI visibility and public Storefront activation. Only show controls for supported surfaces; preserve mandatory backend operation and auth/recovery access. Turning a public surface off must enforce actual server-side route/data access policy, not just hide navigation; authorized admin APIs and background responsibilities remain governed by their own policy. A hidden admin surface is not an authorization grant or revocation.

## 2. Initial preset catalog (owner source, pending verification)

The following is a readable projection of the owner source in [presets.rs](../../crates/modules/rustok-modules/src/presets.rs), using existing manifest slugs. The implementation must resolve and verify the full closure from canonical package/catalog metadata; these rows are not a second dependency graph or evidence of product readiness. Localized labels and descriptions are projections. Each row is an independent checkbox.

| Stable preset ID | Display label | Requested root modules |
| --- | --- | --- |
| `website` | Website and CMS | `pages`, `page_builder`, `media`, `navigation`, `seo`, `forms`, `taxonomy` |
| `blog` | Blog | `blog`, `comments` |
| `commerce` | Online store | `commerce`, `brand`, `product_relations`, `product_bundles` |
| `marketplace` | Marketplace | `commerce`, `marketplace` |
| `community` | Forum and community | `forum`, `profiles`, `groups`, `reactions`, `notifications`, `comments`, `moderation` |
| `crm` | CRM | `party`, `customer`, `deal`, `tasks`, `calendar` |
| `communications` | Communications | `messenger`, `calls`, `newsletter`, `notifications` |
| `finance` | Finance | `billing`, `accounting`, `finance` |
| `automation` | Automation and low-code | `workflow`, `flex` |
| `documents` | Documents and knowledge base | `docs` |

Default first-run functional checkbox: Website and CMS (editable; no forced storefront). AI is a separate default-on option. Iggy Connector and Alloy appear under Advanced infrastructure, both default-off. All three are ordinary Optional modules, never a new category. Custom selection can select none, some or all compatible modules. If an actual mandatory dependency requires an advanced optional module, explain the conflict and request an explicit reviewed choice rather than quietly activating it or bypassing dependency rules.

The catalog should report unavailable/incomplete capabilities honestly; a preset label never certifies that all its modules are production-ready. The root paths and package presence were checked against the repository tree. The owner regression reads package slugs and all four shipped manifests; execution and final owner review are pending.

## 3. Shared selection and execution

One authoritative preset catalog in the existing Modules ownership boundary; expose a typed read/preview contract shared by installer and module management. Reuse `rustok-manifest` for composition validation and graph resolution, and the existing module catalog for actual module versions, required membership, supported native/artifact paths and dependencies. No duplicate graph or list per client. Existing `InstallProfile` remains technical deployment intent, `InstallTopology` remains role/surface placement, and `SeedProfile` remains seed policy. Preset selection is separate functional intent.

Resolve the union of required roots, selected preset roots, optional defaults and manual additions; apply explicit exclusions only when valid. Recursively resolve all required dependencies, deduplicate, choose compatible reviewed versions, detect cycles, unknowns, conflicts and unavailable build paths. A required dependency cannot be excluded. Show why each module is selected and which preset or dependency requires it. Disabled optional modules with active consumers must be blocked or transitioned through the existing reviewed dependency workflow.

Preview must be side-effect free. Confirmation binds the catalog/manifest revision, exact resolved composition, exclusions, version pins, surface choices and applicable seed intent. Revalidate under existing owner admission and conflict fences before execution. Stale previews require recalculation; no client-supplied list is authority. Use the existing manifest candidate, build/admission, immutable bundle and desired/observed rollout, install session, receipt and recovery paths. Do not create a second release manager. A selection of modules not compiled in the current artifact needs a compatible admitted bundle or explicit build/preparation step before claiming installation; no fake install success. Physical removal is distinct from disabling or hiding UI and follows existing retention, rollback and data policy.

## 4. First-run and post-install UX

First-run flow: choose technical topology and instance root through the existing installer, select any combination of functional sets, review AI and Advanced infrastructure, choose available admin/storefront surfaces, optionally select demo data, preview final modules/dependencies and warnings, confirm the exact build/install plan, then display real progress/receipts and recovery status. A headless profile need not mount a public site. No external Next.js host is provisioned implicitly; use the existing external/manual Next deployment contract. Provide parity for module-set selection through applicable repository-owned Leptos and Next.js admin clients and the CLI/HTTP contract; distinguish setup-wizard hosting from external Next administration.

After installation, the module manager exposes installed modules, catalog and presets. Selecting another set creates an additive reviewed operation; already installed compatible modules are reused. The status of a set is derived from its current required closure (available, partial, installed/active, blocked as appropriate), never a new installed-preset authority. Deselecting a set is not a destructive uninstall action; users may separately remove eligible optional modules with a dependency and data-retention preview. A removed optional module is not reinstalled on restart just because it was in an original preset.

## 5. Demo data

Offer an independent opt-in for demo content, preselected only in an explicitly demo/local-friendly setup, off for production. Selecting a preset does not silently insert examples into an existing tenant. Seed only enabled/installed modules whose owners provide supported seed contracts. Example Website/CMS home/about/contact and editable builder content; Blog articles; Commerce example products; Community sample categories/topics; CRM synthetic contacts/deals. No real personal data, external mail, paid inference, real payments, live broker activation or irreversible workflow effects.

Use the existing installer seed ports, owner-local services, stable synthetic identifiers and durable tenant-scoped receipts. Retries must not duplicate records or restore deliberately removed examples. Explicit cleanup previews only demo-owned records, preserves user-created and user-modified data and referenced records, honors tenant scope/RBAC/retention, and reports blocked or partial cleanup. Do not truncate a table or infer ownership from a name prefix. Record seed/cleanup outcomes and recovery in existing owner workflow; no parallel installer state machine.

## 6. Delivery stages and acceptance gates

- [ ] **MP-01 — Preset catalog and module taxonomy.** Canonical typed preset roots, defaults and advanced choices, stable IDs, catalog validation and owner review. Align AI/Iggy target classification with Optional without treating a runtime packaging mode as a third category. Audit Alloy and bridge metadata and document current-vs-target limitations. Confirm all 12 core modules are present in required compositions. Gate: catalog fixtures, unknown/duplicate root rejection, exact defaults and no hardcoded UI graph.
- [ ] **MP-02 — Complete dependency closure and preview.** Resolve from catalog and manifests, include all mandatory roots, deduplicate, enforce explicit exclusions, detect cycles/missing dependencies/conflicts and provide reasons. Reuse existing native/artifact dependency preview. Gate: empty/core-only, default AI, Website+Blog+Community overlap, Commerce+Marketplace overlap, exclusion and version-conflict cases; no writes on preview.
- [ ] **MP-03 — Core protection and optional lifecycle.** Enforce required membership and backend activation in native/GraphQL/CLI/installer and both admin surfaces. Complete AI optional build and lifecycle, conditional provider/domain bridges, and safe AI job admission/drain/cancellation/settlement. Complete Iggy opt-in and safe route protection, Alloy opt-in and sandbox-independent execution. Check hidden hard dependencies (including Social Graph and Flex) without declaring extra core. Gate: bypass tests, no AI/Alloy/Iggy mandatory dependency, safe disable/re-enable/uninstall, no lost accepted work or accidental provider egress.
- [ ] **MP-04 — Installation composition and immutable preview binding.** Add functional selection to existing installer contracts and CLI/HTTP preview, bind exact reviewed graph and selected surfaces. Preserve backward compatibility only through an explicit owner-approved cutover. Gate: stale revision, tampered inputs, concurrent mutations, retries and deterministic plan/receipt evidence.
- [ ] **MP-05 — Actual native/distribution composition.** Generate candidate manifest and feature/UI selection from reviewed closure, use existing build/admission and desired/observed deployment flow; prove absent optional modules are not compiled/registered/mounted where applicable. Do not claim physical schema deletion for globally composed migrations. Gate: exact 12-core build; default AI-only addition; Website with builder; headless CRM; advanced Iggy/Alloy; matching registry, migration and admitted role artifacts. Resolve existing installer rollout blockers; unavailable build/deploy paths must fail closed.
- [ ] **MP-06 — First-run Leptos wizard.** Multi-select presets, editable defaults, advanced infrastructure, individual override, dependency explanation, surface choices, demo opt-in and real install status/recovery. Gate: localized accessible keyboard controls, empty selection, preview confirmation, rejected requests and resume/status behavior.
- [ ] **MP-07 — Next.js and CLI/HTTP parity.** Share the same catalog/preview/confirmation semantics, enforce setup/auth boundaries, and support applicable external Next client selection without auto-provisioning Next. Gate: contract fixtures and mounted client/CLI tests for the same selected composition and error states.
- [ ] **MP-08 — Post-install preset management.** Both admin module-management clients expose presets and derived statuses; install selected missing closure with one reviewed operation. Never remove shared modules implicitly. Gate: overlapping sets, partial installation, retry, stale preview, existing data preservation and rollback through owner flow.
- [ ] **MP-09 — Surface activation and visibility.** Separate backend, administrative surface and storefront policy, scoped to supported deployment/tenant/channel/surface authority. Hide unsupported controls. Block public route/API/cache/search exposure when required; preserve authorized management, auth recovery and durable jobs. Gate: Leptos/Next, direct requests, stale cached route, unauthorized changes, headless behavior, core backend unaffected.
- [ ] **MP-10 — Demo data and end-to-end acceptance.** Owner demo providers, deterministic tenant receipts, opt-in and cleanup with user-data protection. Gate: repeat install without duplicates, deletion not resurrected, multi-tenant isolation, no external side effects; complete fresh website, headless CRM, add-preset, disable/uninstall, failed-build recovery and exact core-only scenarios. Document operations and remaining owner blockers; do not mark done until required runtime evidence is retained.

## MP-01 source checkpoint (2026-12-08)

- Reviewed base: `9095927086221a1d6c86281318a59b46f48972e0`. Added owner-owned `module_preset_catalog` in `rustok-modules/src/presets.rs`: ten typed preset identifiers/root lists, Website default, AI separate default-on, Iggy/Alloy independent default-off. No runtime default or existing installation changed.
- Added catalog validation for unknown and duplicate module facts, empty/duplicate roots, duplicate preset IDs/options, mandatory roots and independent-option leakage. Overlap between separate sets is intentional. Authored regression tests for exact defaults, root package slug checks, exact twelve mandatory entries in all four shipped manifests and rejection paths. Tests and compilation not run; owner review remains pending.
- All preset roots and independent choices exist in the root manifest and have package manifests in the reviewed tree. The server's `builtin_module_catalog` is incomplete independently of active composition (for example it lacks AI, Iggy Connector, Alloy, Navigation and several CRM/Marketplace roots); the host's current catalog merges it with installed composition, so removing such modules can hide them. Complete selectable catalog and real package/version/availability resolution are required before MP-02 preview can be exposed. Do not equate root manifest membership with guaranteed installability.
- `rustok-ai/server` directly enables Alloy, Media and Order dependencies plus domain adapters, while the AI package manifest declares no mandatory domain dependencies. Distribution AI/Translation is separately feature-gated. Keep these current dependencies visible as MP-03/MP-05 blockers; they cannot be satisfied by silently adding unrelated modules to every AI selection. AI and Iggy still use Core runtime protection while optional in the manifest; do not flip that protection before scoped lifecycle is safe. Alloy package is verified and capability-only; the neutral sandbox must remain independent.
- Social Graph remains unconditionally registered and Flex an unconditional distribution dependency. These are existing core-only build blockers, not new required modules. No new Cargo dependency, transport, database schema, worker or lifecycle authority was introduced.

## MP-01 inventory checkpoint (2026-12-08)

- Reviewed base: `3e92249aba4d63c67f607177ada09693a63104cd`. Extended the existing server first-party catalog from 27 to 65 shipped entries (38 previously missing), including all twelve mandatory modules, all functional preset roots and independently selectable AI/Iggy/Alloy. Catalog discovery no longer depends on those entries being present in the active manifest. This is the existing catalog boundary, not a second registry; new entries defer dependency/version/UI facts to their owner package manifests.
- Added source regressions for catalog coverage and crate/path/runtime/required agreement with the shipped full manifest, preset validation against the independent catalog, and discovery from a reduced core-only composition with materialized package contracts. No active composition, default enablement, feature list or lifecycle policy changed. Compilation/tests and owner review remain pending.
- Product declares Inventory and Pricing as deployment co-requisites, not ordinary dependency edges. MP-02 must incorporate the existing co-requisite admission policy without creating reverse dependency cycles or silently adding advanced optional choices. Exact versions, availability, multi-root closure/exclusion reasons and stale confirmation are still open; native candidate support is not implied by listing a module.
- The previous inventory gap is source-addressed, not verified. AI adapter isolation and safe AI/Iggy lifecycle, unconditional Social Graph/Flex dependencies, full native candidate coverage and installer rollout remain unchanged.

## 7. Existing blockers to carry forward

At the reviewed baseline, module selection, seed profiles, shared installer, manifest validation and module lifecycle exist, but no complete functional preset workflow is verified. Current AI and Iggy are deployment-scoped extensions with Core runtime kind; no ordinary tenant toggle is safe for those globally active handles today. Current default enablement includes commerce and other modules independent of this proposed catalog. Native build candidate coverage is incomplete, and the installer owner plan reports unavailable desired/observed rollout adapters. Next.js is externally deployed. Core-only compilation, actual physical optional exclusion, full UI parity and durable lifecycle transitions have not been verified by this planning change.

Preserve and close these gaps in the owning stages. Existing install/update/rollback/retention/security work remains in its owner plans. Do not expand this feature into unrelated architecture or audit work.

## 8. Verification and handover

Use focused crate tests for manifest, Modules and Installer; feature-neutral installer and exact composition checks; scoped server/native/GraphQL/CLI and both client checks; PostgreSQL lifecycle/replay and deployment evidence where applicable. Run repository documentation/ADR/manifest guards. Maintainer runs compilation and tests where agent execution is unavailable; report such evidence as pending, not passed.

For each completed stage record date, main commit, changed owner contracts, verification evidence and any remaining blockers here. MP-01 source is available; run `cargo test -p rustok-modules --no-default-features --lib presets::tests` and repository documentation/ADR guards, review the actual catalog and finish acceptance before marking it complete.
