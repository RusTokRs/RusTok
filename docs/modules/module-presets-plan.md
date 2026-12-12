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
- Delivery progress: **0 / 10 acceptance stages**. MP-01 owner preset policy and discovery inventory matching the shipped manifest are source-implemented. Tax native membership and Cart dependency edges are source-implemented; Security and complete dependency verification remain open; compilation, scoped tests and owner review are pending. No install or runtime behavior is claimed.
- Next stage: MP-01 verification/owner review; MP-02 shared selection preview remains open. Update this single plan after each integrated slice with its commit, evidence and remaining blockers. A source change without required verification does not close a stage.

This is the separate feature plan for functional module sets, initial composition, optional infrastructure selection and demo content. It complements the [module control-plane plan](module-control-plane-consolidation-plan.md) and [installer owner plan](../../crates/utils/rustok-installer/docs/implementation-plan.md); it does not replace them, their lifecycle work, or any audit ledger. Track preset delivery here; owner plans link here rather than maintain competing checklists.

## 1. Accepted product rules

There are exactly two module kinds: Core (system) and Optional. A preset is a selection aid, not a third kind, a module, an installation edition, a dependency owner or a lifecycle entity.

The twelve mandatory backend modules remain `modules`, `auth`, `rbac`, `tenant`, `cache`, `channel`, `email`, `index`, `search`, `outbox`, `events`, `translation`. Their presence and backend activation cannot be removed by any preset, custom selection, direct API, CLI or build plan. User-facing UI availability does not change module kind.

- **AI:** optional, preselected in every ordinary composition, including headless and CRM; explicitly deselectable/removable. The exact twelve-core-only composition remains available when AI and all other optional selections are explicitly excluded. Include supported AI provider adapters without requiring a paid subscription, credentials, inference, or external network access to boot. Domain-specific AI bridges are selected only when AI, the consumer and all actual prerequisites are selected. Do not silently include unrelated domain modules to satisfy an optional bridge. Missing credentials show a configuration-required state; manual Translation works without AI. External inference and billing require explicit configuration, authorization, egress and budget policy.
- **Iggy Connector:** optional infrastructure; not selected by any normal preset, disabled by default, individually opt-in under advanced infrastructure. Default Events delivery uses Outbox. Installing the connector does not switch Events profiles. Changes to an active Iggy delivery route require explicit deployment-wide transition and durable drain/reconciliation; no silent fallback or loss of accepted work. Respect the [Outbox/Iggy decision](../../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md).
- **Alloy:** optional infrastructure/authoring capability, individually selectable under advanced infrastructure, off by default. Do not automatically include it in Automation or AI. Preserve the neutral sandbox foundation and its security policy independently of Alloy; an absent Alloy runner must yield a typed unavailable capability for consumers that need it. Existing persisted scripts, jobs and artifact ownership require safe lifecycle handling. See [neutral sandbox](../../DECISIONS/2026-07-11-neutral-sandbox-foundation.md).
- **Pages and Page Builder:** optional and selected in Website/CMS, with Content, Media and other dependencies. A CRM or headless deployment need not include them.
- **Media:** optional shared asset owner, selected by every functional preset to provide a usable media library. It is not a mandatory kernel module. Selection is distinct from a hard owner dependency: asset-consuming domains retain their accepted owner-port and fail-closed/degraded semantics. Do not claim attachment support for a domain that has no implemented owner integration. Core-only selection and explicit custom exclusion remain possible subject to actual hard dependencies.
- No fixed number of optional modules or fixed edition. Multiple functional presets may be combined. Custom module selection remains available. No presets selected means the mandatory core plus explicitly selected/default AI and any manually selected extras; deselect AI to obtain exact core-only.
- Separate module installation/composition, backend activation, Admin UI visibility and public Storefront activation. Only show controls for supported surfaces; preserve mandatory backend operation and auth/recovery access. Turning a public surface off must enforce actual server-side route/data access policy, not just hide navigation; authorized admin APIs and background responsibilities remain governed by their own policy. A hidden admin surface is not an authorization grant or revocation.

## 2. Initial preset catalog (owner source, pending verification)

The following is a readable projection of the owner source in [presets.rs](../../crates/modules/rustok-modules/src/presets.rs), using existing manifest slugs. The implementation must resolve and verify the full closure from canonical package/catalog metadata; these rows are not a second dependency graph or evidence of product readiness. Localized labels and descriptions are projections. Each row is an independent checkbox.

| Stable preset ID | Display label | Requested root modules |
| --- | --- | --- |
| `website` | Website and CMS | `pages`, `page_builder`, `media`, `navigation`, `seo`, `forms`, `taxonomy` |
| `blog` | Blog | `blog`, `comments`, `media` |
| `commerce` | Online store | `commerce`, `brand`, `product_relations`, `product_bundles`, `media` |
| `marketplace` | Marketplace | `commerce`, `brand`, `product_relations`, `product_bundles`, `media`, `marketplace` |
| `community` | Forum and community | `forum`, `profiles`, `groups`, `reactions`, `notifications`, `comments`, `moderation`, `media` |
| `crm` | CRM | `party`, `customer`, `deal`, `tasks`, `calendar`, `media` |
| `communications` | Communications | `messenger`, `calls`, `newsletter`, `notifications`, `media` |
| `finance` | Finance | `billing`, `accounting`, `finance`, `media` |
| `automation` | Automation and low-code | `workflow`, `flex`, `media` |
| `documents` | Documents and knowledge base | `docs`, `media` |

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

## Preset dependency coverage checkpoint (2026-12-08)

- Reviewed base: `baac418de2a83d938612e5e514b69879f2b6f070`. Media is an explicit root of all ten functional sets, and Marketplace now includes the entire Online Store root selection plus its marketplace umbrella. This does not turn Media into Core or invent mandatory package edges; actual hard dependencies are still resolved by package manifests.
- The declared Commerce closure includes Commerce, Cart, Customer, Product, Region, Pricing, Inventory, Order, Payment, Fulfillment, Taxonomy, Brand, Product Relations, Product Bundles and Media (15 optional modules); Marketplace adds Marketplace, Seller, Listing, Allocation, Commission, Balance, Payout and Accounting (23 optional modules in total). These are declared-graph counts, excluding Core, default AI and unresolved composition gaps. Authored a regression through the existing native dependency selection and topology/co-requisite validators for both sets; not executed. Product's Inventory/Pricing co-requisites must also be resolved for arbitrary custom selections without reverse ordinary edges.
- **Tax is an explicit unresolved commerce composition gap.** `rustok-tax` declares optional `TaxModule` and a package manifest, owns the TaxCalculationPort, and is already linked by Cart (alongside Region and Fulfillment). It is not in the shipped manifest, built-in catalog or distribution registry. Do not treat it as absent tax functionality, nor present it as an independently installable module. Before MP-02/MP-05 commerce acceptance, reconcile the Tax owner and Cart dependency contract, native feature/registry/catalog/manifest membership and embedded provider lifecycle; verify that disabling/removing Tax cannot break or bypass accepted Cart/checkout tax obligations. Review Cart's native Region and Fulfillment edges separately against actual owner contracts. These were the counts before the native Tax checkpoint below; the source gap has since been addressed, with runtime/upgrade verification still pending.
- **Inventory beyond the shipped composition:** repository tree contains 67 top-level module package manifests versus 65 in `modules.toml`; the two additional entries are Tax and Security. Security has a package contract and a distribution feature, but no normal server feature or shipped manifest membership. Review admission separately; keep Optional and do not silently add it to Core or a functional preset. Support/port crates, provider adapters and sandbox foundations must also be accounted for as technical capabilities, not automatically registered as tenant modules.
- Media audit evidence: Forum and Profiles already declare hard Media dependencies; Product explicitly permits catalog-only operation without Media but fails closed on new image writes, and Brand validates public Media assets for new logo assignments. Blog's package has no mandatory Media edge; Content provides richtext helpers. Pages and Page Builder already use the selected CMS capability composition. Docs references Media entities as an integration. CRM, communications, finance and automation now include the Media library as product selection, not evidence that each owner supports attachments. Verify authoring/upload/reference/retention/public delivery and missing-provider behavior on each actual consumer, including Blog and Forum, Product/Brand/Commerce, Pages/Builder, Profiles, Docs and other implemented attachment consumers. Keep one Media owner; no duplicate uploads, foreign-tenant asset access or direct owner table reads. Do not add a blanket dependency to every module storing data.
- Next dependency gate: derive an inventory reconciliation from actual package entrypoints, root manifest/catalog, Cargo feature graph and runtime registry, explicitly reporting every gap, conditional adapter and unsupported native candidate rather than relying on a handwritten module count. Resolve multi-root graph, co-requisites, version/conflict/exclusion and build availability before exposing an installable preview. Keep this gate in MP-02/MP-03/MP-05; no new module manager or parallel dependency graph.

## Native Tax and Cart dependency checkpoint (2026-12-08)

- Reviewed base: `f87451f016f9f36fd5d112f0a7550102103a9109`. Added Tax to the shipped full/example/runtime-local manifests, server's first-party inventory, server and distribution feature graph, distribution registry, and default commerce activation. The browser-smoke manifest contains no Cart and is unchanged. Current source inventory is 66 of 67 root package manifests; Security remains outside the default composition.
- Cart now declares the same ordinary native dependency edges in its package and runtime descriptor: Tax, Region and Fulfillment. Tax supplies the actual calculation port; Region supplies the transaction-local tax-policy read; Fulfillment supplies shipping option reads and Cart's explicit migration prerequisite. This describes the current native composition, not a new rule requiring physical shipment or region on every cart. The three providers remain Optional, and cannot be removed from a candidate that still depends on them.
- The existing built-in install default now includes Tax and Region so standalone Cart selection adds its three prerequisites to the candidate defaults. Regression sources cover Cart-only installation and removal rejection, Commerce/Marketplace graph coverage including Tax, and distribution feature/registry presence or absence. Declared Commerce closure now includes 16 optional modules; Marketplace includes 24, excluding the 12 core modules, separately selected AI and unresolved composition gaps. No tax algorithm, shipping behavior or new schema is introduced.
- **Upgrade blocker:** active composition snapshots or external custom manifests created before this change may lack Tax and will require reviewed composition/release adoption before starting the new registry. No active tenant or deployment state was mutated. Verify existing Cart-enabled tenants inherit/activate Tax and dependency policy blocks removal/disable while Cart remains active, including direct ingress paths. Native build candidate support still has the broader MP-05 limitations. Source-only changes are not proof of safe deployment or lifecycle transition.
- Security remains outside the standard composition. It declares an Optional module with Outbox dependency and a distribution feature, but its runtime permission declaration is still an empty placeholder and its event-listener registration is a stub. Complete the Security owner contract and independently review native server/UI wiring before exposing it as an installable feature. Do not equate it with the Core Auth/RBAC protection.

## Native distribution dependency checkpoint (2026-12-08)

- Reviewed base: `481251ebc2a0f496ab092450cf7dceb30c010ef5`. Social Graph no longer has unconditional registration/direct dependency in Distribution. The optional `mod-social_graph` feature is selected by Profiles and the matching server feature, retaining its Index integration; absent selection no longer adds a Social Graph registry entry. Flex's direct Distribution dependency is now optional under `mod-flex`; Docs still selects Flex. These do not prove physical dependency isolation of every consuming host.
- Forum's Distribution feature now selects its declared Media dependency instead of forcing Page Builder. Forum's owner manifest and descriptor require Content, Events, Media and Taxonomy; the builder consumer declares explicit fallback/degraded profiles rather than a hard provider edge. Pages still selects Page Builder. Blog's Media default remains the functional preset root, not an invented mandatory owner dependency.
- Reconciled 19 example-profile and 11 runtime-local manifest entries with the current owner package dependency declarations, including Events versus legacy Outbox edges, Pages/Taxonomy and Forms/Newsletter. Browser-smoke already matches the mandatory core entries. Retained each profile's membership, settings and build surfaces. Added a shared-profile drift regression and feature-specific registry tests for Profiles, Forum and Docs. Source checks only; execution is pending.
- Physical isolation remains open: the server directly links Flex, and Forum's Cargo dependencies include Flex, Profiles, Moderation, Notifications and Reactions despite its smaller declared mandatory graph. These may be hard native owner dependencies, selected adapters or explicitly degraded optional capabilities. Trace their real call/authorization and migration boundaries before changing owner edges; do not make all linked crates mandatory indiscriminately. AI still links optional domain owners. Build candidate feature derivation and full minimal-server verification remain MP-03/MP-05 blockers. Historical references above to unconditional Social Graph registration and direct Distribution Flex linkage describe the pre-fix state.

## Native co-requisite selection checkpoint (2026-12-08)

- Reviewed base: `0042940ac9e150a43269d334662ae051240ad2a9`. The existing native install dependency preview and candidate assembly now expand newly selected packages' deployment co-requisites through the same package metadata reader used by deployment admission. Ordinary dependencies still use the existing cycle-checked traversal; co-requisites are separate membership roots, not dependency or migration-order edges. Standalone Product and transitive Product selection through Product Relations now include missing Inventory, Pricing and their ordinary prerequisites without introducing a Product/Inventory cycle.
- Existing installed packages and their version/default selections are retained. The existing final candidate validation still checks ordinary dependencies, deployment co-requisite versions and available native build features; this change does not add a build path, authorize activation or modify the active composition. Authored source regressions for Product and Product Relations on core membership, preview purity, required additions, preserved dependency direction and absence of independent optional infrastructure. Compilation and test execution are pending.
- MP-02 remains open: shared multi-preset/custom selection, explicit exclusions, per-module reasons, exact reviewed version and availability facts, advanced option opt-in conflicts and revision binding are not delivered by this slice. No acceptance gate is closed.

## MP-02 first-party initial selection preview checkpoint (2026-12-08)

- Reviewed base: `4fce98f59fb9dcfc76fa6f01cc6235d1ccba4824`. Added Modules-owned explicit selection intent, editable initial defaults, deduplicated mandatory/preset/manual roots with typed reasons, and post-resolution exclusion/advanced opt-in policy. Excluding an optional preset root is allowed only if the final required graph does not reintroduce it; Core exclusions, unknown selections and contradictory explicit choices fail closed. No default is reapplied on resolution.
- The host's read-only initial preview reuses the native install traversal for multiple roots, ordinary dependencies and deployment co-requisites. It records direct dependency/co-requisite reasons alongside root reasons, reads local package versions, validates the selected topology and exposes current native feature-preflight errors separately. It never uses the active installed set as a fresh composition authority, and its temporary full-selection default list is not an activation command.
- Authored regressions for overlapping Website/Blog/Community roots, mandatory and advanced policy, default AI, exact core-only, Commerce/Marketplace combined closure, exclusion and preview purity. Compilation/tests and owner review are pending. This is a first-party local-package source API, not an installer or client integration, artifact catalog solve, explicit version pin workflow, admitted build or revision-bound confirmation. Post-install additive selection, complete native availability, external artifact resolution, revision binding and cross-surface transport remain open. No acceptance gate is closed.

## MP-02 local preview review identity checkpoint (2026-12-08)

- Reviewed base: `392ca8551660c85fb0aa7425c1a384c6abeae4e7`. Explicit exact version pins constrain selected local package versions (including dependencies); invalid semver, absent selection and mismatches are rejected, without relabeling a package or making pins into roots. The native preview verifies that every selected package has a parseable version and compares the reloaded version/dependency edges against the traversal result.
- The local review hash uses the existing canonical JSON SHA-256 contract and includes preset policy, first-party inventory, explicit intent/exclusions/pins, selected manifest and materialized package facts, co-requisite requirements, direct reasons, build topology/derived execution plan and the preflight outcome. Read-only recheck recomputes the preview and rejects a stale or tampered hash. A match does not bypass a build blocker or authorize installation.
- Regression sources cover valid/invalid/unselected/mismatched pins, repeatable hashes, changed build profile, changed pin intent with identical membership and stale/empty hashes. Tests and compilation are pending. The local review is not a durable catalog revision, an authenticated confirmation, a filesystem snapshot or an admitted source/distribution digest; unselected release versions, source bytes, role artifact admission, seed intent and owner admission fencing remain open in MP-02/MP-04/MP-05. No runtime execution or acceptance gate is claimed.

## MP-08 additive native preset preview checkpoint (2026-12-08)

- Reviewed base: `e5151056a1b011ad09955e52d8083c689d2b4a93`. Initial and additive preview share the selection and traversal. Additive review preserves exact installed entries, topology and default enablement, identifies retained/new membership and resolved local versions, rejects missing/unprotected Core, installed exclusions and retained version drift, and does not require re-opt-in for retained advanced options.
- Selected installed roots and their reached dependencies now participate in co-requisite expansion; partially installed Product can select Inventory, Pricing and Region without replacing Product. Full deployment co-requisite checks remain separate from actual defaults; unrelated inconsistent retained membership can still block the candidate.
- The host adapter reads an existing verified owner snapshot, validates its serving registry, and rechecks revision, active manifest hash and review hash. No bootstrap, write, tenant activation or build is performed. Authored regressions for retention, partial Product, no-op, exclusions, advanced opt-in, Core protection, version drift and stale/ABA review. Compilation and tests pending.
- MP-08 remains open: authenticated/idempotent multi-module candidate admission under existing owner fences, supported physical build/admitted deployment, observed status, rollback and both admin clients. MP-02/MP-04/MP-05 blockers remain. No acceptance gate is closed.

## MP-08 reviewed additive candidate admission checkpoint (2026-12-08)

- Reviewed base: `286244be451ffd22b41325238b66164474a5b9c5`. Added the trusted host confirmation adapter to the existing platform composition build service. It admits the owner operation receipt with selection and both review hashes, checks the current active revision/hash without bootstrapping, recomputes the reviewed graph, rejects stale, empty or blocked requests, derives an addition-only diff and always uses the existing candidate enqueue branch. The owner transaction locks the active base revision/hash and atomically enqueues the candidate and completes the receipt; exact terminal retries reuse the existing receipt and event delivery behavior. Existing manifest settings/defaults are preserved. No new queue, receipt store or active composition authority.
- All newly selected slugs must be supported by the shared native membership candidate policy (currently Blog, Forum and Forms), including automatically added dependencies. Unsupported selections report a blocker in additive preview rather than entering the build queue. Other native composition coverage remains MP-05 work.
- Source regressions cover unsupported transitive additions and terminal stale-review classification; existing owner candidate transaction/replay tests remain relevant. No test execution or live build/activation evidence. This is a trusted host API only; authenticated transport, both admin clients, source/distribution admission, observed deployment/status and rollback remain open. Local review is not an immutable source snapshot; do not claim installed status from a queued candidate. No acceptance gate is closed.

## MP-05 native feature closure and backend-only Tax checkpoint (2026-12-08)

- Reviewed base: `151cae75861aa75b6113ba75587efaf39269373b`. Shared Manifest policy parses server Cargo declarations and follows package-local feature aliases to a fixed point. Candidate preflight and release CLI reject effective native modules absent from the target (for example Cart implicitly re-enables Tax). Dependency-package features and Cargo unification remain outside local preflight; actual build/registry evidence is required.
- Tax is a narrowly reviewed backend-only addition to the membership policy: server and Distribution have explicit `mod-tax` gates, Cart selects the declared dependency, and Tax has no independent UI or migrations. Absent frontend edges are represented explicitly. Existing Blog/Forum/Forms surface selections remain unchanged. Other owners, including Accounting, retain admission limits pending review.
- Authored regressions for cyclic aliases, hidden transitive Tax, unknown explicit features, backend-only surface selection and release/candidate rejection. Compilation, tests and actual native Tax build/adoption remain pending. Unmanaged defaults, unconditional admin/storefront dependencies, directly linked AI owners/Alloy, and Iggy/Outbox infrastructure still prevent exact arbitrary native composition. No acceptance gate is closed.

## MP-05 Core-only AI admin edge checkpoint (2026-12-08)

- Reviewed base: `d4083e845d9edc79ed7d3e89b1d6ed991321ea27`. Exact twelve-Core selection remains the acceptance priority; no separate preset or edition. Identified the unconditional `rustok-ai-admin` dependency, which through SSR selects AI server and Alloy even without AI membership. Made it optional behind `ui-ai`, changed SSR/hydrate and Blog drafts to weak dependency edges, and wired embedded SSR from `mod-ai` without enabling an unselected Admin host. The shared native frontend planner/release tool selects AI UI only for Admin with AI membership. Ordinary default/dev Trunk and cargo-leptos profiles retain AI UI.
- Source regressions cover selected/unselected AI across SSR/CSR/hydrate, Blog-only and combined selections, no Storefront AI feature, real Cargo declaration checks and server plan parity. AI remains outside native membership candidate admission until lifecycle/bridge coverage is safe.
- Compilation and tests pending. This removes one direct AI/Alloy activation path; it does not prove physical absence. Global migration composition still links optional owner packages, Flex is linked by host services, Iggy transport is unconditional, and other Admin/Storefront owners remain hard dependencies. These must be resolved separately, without removing mandatory system services or weakening durable lifecycle. No acceptance gate is closed.

## MP-05 Core-only AI schema contribution checkpoint (2026-12-08)

- Reviewed base: `376ab529acb909d4988a4e014a930d62064d10f6`. Extracted the six AI owner migration implementations into a schema-only workspace package using their existing source paths, matching the Blog/Forum/Forms pattern. The AI runtime reexports the same contribution and canonical slug; the global migrator uses the narrow migration port instead of the full AI server crate. Cargo workspace and lockfile updated. No SQL, historical migration name, owner, order or declared transaction metadata intentionally changed.
- Authored regression checks for the exact six migration identities, owner slug and metadata in the executable composed inventory. The three historical platform AI migrations and full global journal validation remain unchanged; this is dependency isolation, not a Core-only schema or authority to discard prior steps. Tests and compilation pending.
- Other full-runtime migration contributions and unconditional host dependencies remain. Exact selected-schema installation and safe later extension need durable admitted schema identity and journal-compatible planning; do not filter applied history or silently skip schema. No acceptance gate is closed.

## MP-05 Core-only Alloy schema contribution checkpoint (2026-12-08)

- Reviewed base: `e472fda9a863589bd9d2741807f15059ba2b204b`. Extracted Alloy's eleven numbered migrations into its owner schema-only workspace package using existing migration source paths. The two initial schema helpers are moved without SQL changes, with existing public runtime paths preserved through reexports. Runtime and global migrator share the canonical owner slug and the same executable migration source; updated Cargo workspace/lockfile and existing Alloy source guard.
- Authored regression checks for all eleven historical names, owner, ordering and transaction metadata. The complete historical inventory and database journal remain unchanged; this removes the direct runtime dependency, not historical Alloy tables. Compilation, tests and guard execution pending.
- Other dependency paths, including AI/Alloy integration, host services and other full-runtime migration contributions, remain. No Core-only build or selected-schema installation is yet verified. No acceptance gate is closed.

## MP-05 Core-only Flex schema contribution checkpoint (2026-12-08)

- Reviewed base: `b1b03b525b2d1f382dc2e8cf2b75402411d6f83f`. Extracted Flex's nine numbered migrations into the owner schema-only workspace package using existing migration source paths. Moved the shared field-definition cache-generation DDL and its existing transactional tests into that package, preserving the public runtime import path. Runtime and global migrator share the exact owner slug, executable migrations, three dependency declarations and four safety declarations; updated Cargo workspace/lockfile.
- Added source regressions for historical migration identities, metadata and transaction declarations in the composed inventory. Existing SQL and the complete historical journal remain unchanged. Auth's user-field trigger and other donor migrations still need the generation table, and Auth, Product, Order and Forum schema package retain direct Flex dependencies at this checkpoint. The host still links Flex. No physical Core-only build or selected-schema installation is claimed.
- Compilation and tests pending. Further isolate schema-only donor edges and distinguish shared system field-definition infrastructure from optional Flex runtime before enabling selected schema installation. No acceptance gate is closed.

## MP-05 Core-only Auth donor schema edge checkpoint (2026-12-08)

- Reviewed base: `d133e45ab5fb2d15544f71f3bea08743302868b9`. Auth's sole Flex source reference was the historical user-field cache-generation trigger. Auth now depends directly on the existing `flex-migrations` package rather than the optional full Flex runtime; Cargo lock and owner documentation synchronized. Both up/down use the same DDL implementation as before. The migration identity, owner and explicit ordering dependency on the shared generation-table migration are unchanged.
- Authored an Auth migration SQLite regression for repeated up, mutation generation bump, down without dropping the shared generation singleton, and restoration. Compilation and execution pending. The source change removes one direct runtime linkage, not the shared schema prerequisite or other transitive Flex dependencies.
- Forum's schema package and Commerce's historical Order trigger still import Flex runtime; Order and server runtime integrations remain to be traced. Product already uses a local migration implementation and Flex ports with a dev-only Flex dependency at this base; its historical missing-generation behavior requires separate review. No physical Core-only build or acceptance gate is claimed.

## MP-05 Core-only Forum donor schema edge checkpoint (2026-12-08)

- Reviewed base: `438cdd4278b6eface752281b545ad9501ccd39ff`. Checked all 110 Rust files in the Forum schema package for Flex imports; its historical topic-field cache-generation trigger was the only direct runtime reference. The package now selects `flex-migrations` directly, with synchronized lockfile and owner schema documentation. Both migration directions retain the same DDL implementation, name, owner and explicit ordering dependency on the shared generation-table migration.
- Authored a SQLite regression of the actual Forum migration covering replay, insert/update/delete generation bumps, repeated down, isolation from the Auth donor trigger and restoration. Compilation and execution pending. The Forum runtime retains its existing attached-field integration and direct Flex dependency; the change removes a schema-package edge, not every path to Flex.
- Commerce's historical Order trigger and native Order/host integrations remain open. No Core-only build, schema filtering or acceptance gate is claimed.

## MP-05 Core-only Commerce donor schema edge checkpoint (2026-12-08)

- Reviewed base: `4121820c0486945fcb660a9e481d05cdc1feab4f`. Checked all 283 Rust files in Commerce `src` and `tests` for Flex references. The historical Order field-definition generation trigger was the only production reference; the Product catalog fixture used public Flex port types. Commerce now uses `flex-migrations` for both migration directions and `flex-ports` as a dev-only dependency for that fixture, removing its direct full Flex runtime edge. Cargo lock and owner documentation are synchronized. Historical migration identity, owner, DDL and explicit generation-table dependency are unchanged.
- Authored a SQLite regression of the actual Commerce migration covering repeated up/down, insert/update/delete generation bumps, preservation of the Auth donor trigger and restoration. Compilation, tests and architecture/source guards remain pending.
- Order and host runtime integrations still require separate review; the global journal and shared generation schema prerequisite are unchanged. This does not establish physical Core-only exclusion, selected-schema installation or any acceptance gate.

## MP-05 Core-only Product donor schema checkpoint (2026-12-08)

- Reviewed base: `7b4d66e4a7805a21d701810d18428b6ff354160e`. Product's historical cache-generation trigger duplicated the canonical Flex migration DDL. It now uses the existing schema-only `flex-migrations` dependency, with synchronized Cargo lock and owner docs; no new runtime Flex edge. Global ordering, historical migration identity and trigger names are retained.
- Fixed rollback skipping trigger cleanup when the shared generation table is absent (SQLite can retain invalid donor triggers). Authored SQLite regressions for isolated Product fixtures, repeated up/down, insert/update/delete, transactional rollback, restoration and missing-generation cleanup. Tests, compilation and dependency guards pending.
- The historical up branch still permits isolated Product fixtures without the shared generation table; the global inventory explicitly declares that prerequisite. This is not a general missing-schema recovery mechanism, and a previously recorded skipped step needs separate admitted schema-extension/reconciliation design. Order and host runtime edges, exact selected schema, and physical Core-only build remain open. No acceptance gate is closed.

## MP-05 Flex owner consolidation correction (2026-12-08)

- Maintainer clarified that Flex is the single reusable module for extending donor entities, including Order. The preceding Flex schema-isolation checkpoints are superseded for packaging: remove the separate `flex-migrations` Cargo package and restore the numbered migrations and shared generation DDL to the existing `flex` package. Preserve the existing `flex-ports` public FBA contracts; they are not an independently installable module.
- Preserve migration identities, SQL, dependency/safety declarations and the donor replay/rollback regression sources, including Product's missing-generation cleanup. The global migrator consumes `FlexModule` again; Auth, Forum schema, Commerce and Product use `flex::cache_generation`.
- Do not eliminate normal owner dependencies merely to reduce a build graph. Reconcile actual donor requirements with module manifests and feature closure. Auth's historical DDL and the global migrator still link Flex; this does not establish a hard requirement to activate Flex custom-field administration for the twelve-module kernel. Physical Core-only composition remains blocked until its historical schema and host integration constraints are resolved without artificial capability fragmentation.
- No tests or compilation run, no acceptance gate closed. Existing non-Flex schema packages and prior FBA ownership contracts are outside this correction.

## MP-05 AI and Alloy owner consolidation correction (2026-12-08)

- Supersede the prior AI and Alloy schema-package isolation checkpoints. Remove the separate `rustok-ai-migrations` and `alloy-migrations` Cargo packages. AI's six numbered migrations are now part of `rustok-ai`, exposed via its `migrations` feature, included by `server`. Global migration composition selects the same package without requesting AI server or inference providers. Alloy's eleven migrations are part of `alloy` again; both initial DDL helpers return to their original source paths and the source guard follows those paths.
- Keep the historical migration inventory, identities, SQL and owner declarations, and existing regression sources. No database state, module membership or tenant activation is changed.
- Blog, Forum and Forms still have earlier schema package splits; those need separate review of actual dependency and installer constraints before consolidation. A package feature is not a module identity. Keep module-owned schema and legitimate dependencies rather than inventing independently selectable migration modules.
- Physical Core-only build and selection-specific schema remain open. No compilation, tests or acceptance gate claimed.

## MP-05 Blog, Forum and Forms owner consolidation correction (2026-12-08)

- Reviewed base: `385c0bdb4acd24b325c409e7de5312df06f923bf`. Following the AI, Alloy and Flex corrections, remove the separate Blog, Forum and Forms migration Cargo packages. The existing `rustok-blog`, `rustok-forum` and `rustok-forms` packages own their executable migration history under `src/migrations`. The default `server` feature includes `migrations`; the global migrator selects only `migrations` without default features. Existing runtime, UI and FBA ports keep their owner and public paths.
- Preserve the standard and fresh-Iggy Forum contributions, existing migration names, SQL, dependency descriptors, safety metadata and journal. Blog's category settings size constant remains shared by the same domain and schema. Forum's real Flex schema dependency remains intact. No module registry slug or tenant state changes.
- Update the existing Blog/Forum/Forms package-selection guards to assert the presence of the historical schema and the absence/presence of the owner `server` feature on remove/restore, while retaining the existing UI, registry and AI/Page Builder checks. The owner package may remain reachable for the historical installer inventory; that is not runtime membership.
- Cargo lock and owner schema documentation synchronized. Compilation, tests, feature graphs and deployment evidence pending. Actual transitive hard dependencies, including Forum's Flex integration and Blog asset-owner policy, require their own owner review before declaring arbitrary composition supported. No acceptance gate is closed.

## MP-05 Single Flex owner and donor dependency checkpoint (2026-12-08)

- Reviewed base: `25fee5fffd740663a929985f5c6598db61943330`. Flex remains the single optional custom-fields module for all explicit donors; keep the public FBA ports and donor-owned aggregate values, not separate donor-specific custom-field engines. A Cargo/helper/schema edge does not automatically imply a required tenant activation edge.
- Reviewed Order create/read paths: they load the current Order field definitions, but ordinary orders without active custom fields preserve their operational metadata. Order now delegates the nonempty-schema create path to the common Flex donor helper rather than rebuilding the same split/validate/merge sequence. The no-definition path is retained.
- Fixed common attached read resolution: only active localized keys may participate in locale selection and merge into the donor payload. Retired or formerly localized rows cannot override shared metadata or mask the fallback locale. Shared-only reads no longer query the localized storage table. Authored two pure resolver regressions and a Flex SQLite regression without the localized table. No historical schema or stored rows removed.
- Checked current package/runtime/root manifest declarations for Forum (Content, Events, Media, Taxonomy), Blog (Content, Events, Taxonomy, Channel), Pages (Content, Events, Page Builder capability), Commerce (existing domain owners), Product (Taxonomy), and Docs (Flex). The Blog reference documents external image URLs, not a Media asset owner integration; preserve the Media preset default without fabricating a hard runtime edge. Product's Media write capability is optional/fail-closed. No new required modules or forced Flex activation introduced by this slice.
- Actual feature closure, donor admission/activation behavior, owner schema boundaries, remaining support crates and complete repository-wide reference analysis remain open. Local checkout and code graph not available; compilation and tests not run at maintainer request. No acceptance gate closed.

## MP-05 Flex donor composition admission checkpoint (2026-12-08)

- Reviewed base: `37b9ff30b397e0fe0914789173f2f838e9efc8fa`. The host field-definition registry used to register Product, Order and Forum even when their owner feature was absent. Align registration with the selected native owner features; retain Auth's user donor and the existing conditional Taxonomy adapter. Historical donor tables are not authority to expose an unselected module. Generic Order/Forum schema lookup rejects absent owners before database access.
- The common Flex field-definition cache previously admitted an unregistered donor on a cache hit. Resolve the registered owner before the cache lookup and reuse that service on misses. Embedded versioned Product schema reads now enforce the same registration as unversioned schema and policy reads; the standalone explicitly configured Product-schema provider is unchanged.
- Authored four regression definitions for native donor membership, unselected generic schema lookup, retained cache hits and unregistered embedded versioned Product schema reads. No schema, persisted data, tenant activation or module kind changed. Compile-time native membership is not tenant activation; donor mutation admission, remote/runtime composition and lifecycle fences remain separate review work. Full reference analysis is limited to available repository sources. Compilation, tests and guards not run. No acceptance gate closed.

## MP-05 Flex tenant donor request admission checkpoint (2026-12-08)

- Reviewed base: `2eab01e2d6621c061a7afa825cb1afe86c1b49ed`, integrated on `554e7811ee9db72431b683d744fa8c3c3854b57c` after checking concurrent changes. All twelve attached administrative GraphQL operations previously checked Flex activation but not donor activation. Resolve the explicit donor owner (Auth, Product, Order, Forum, Taxonomy), require both module decisions in one existing effective tenant-policy read and verify donor registration before accessing definitions, caches, policies or values. Standalone operations retain their Flex-only requirement; ordinary business operations and owner cleanup are unchanged. No new module dependency, policy store or persisted state.
- The shared GraphQL admission helper now checks multiple module slugs against one host policy snapshot; existing single-module callers delegate without changing their denial taxonomy or detached explicit-intent semantics. Authenticated tenant and RBAC checks precede attached admission.
- Authored a mounted-schema denial matrix for all twelve attached fields, with both directions of disabled membership and one policy read per operation, plus explicit donor-owner mapping coverage. Updated the existing detached PostgreSQL Category policy fixture to provide its DB and explicit enablement, and exercise disabled donor reads/mutations followed by re-enable and the original policy/Translation assertions. No tests, compilation or guards executed.
- This is request admission, not a transaction-held lifecycle fence. Concurrent disable/uninstall versus writes, tenant-aware FBA caller authorization, standalone REST effective-policy parity, retained donor schema/data and safe Flex disable remain open. No schema or runtime tenant state was changed by this source patch; no acceptance gate closed.

## MP-05 Flex REST effective-policy parity checkpoint (2026-12-09)

- Reviewed base: `b8a333c2b5981518333d6382c1c8b2f2bb49a968`, integrated on `b0590680c9a24a0317bfb83ce8e2238acba31398` after checking concurrent changes. All ten standalone REST handlers previously used an explicit `tenant_modules` row as availability authority. Replace the row lookup with the existing uncached Modules effective-policy reader; missing/denied Flex decisions return the same `MODULE_NOT_ENABLED` HTTP 403, missing or unavailable policy authority fails closed with HTTP 500. Inherited enablement is supported; explicit enablement cannot bypass composition/dependency policy.
- Publish the reader once in the immutable host runtime after extension composition, reuse it in GraphQL and REST, and reject GraphQL startup without it. Preserve transport RBAC, standalone owner operations, DTOs and routes. No new dependency, table, or tenant state changes.
- Updated existing REST roundtrip and denial fixtures to contradict explicit override rows and exercise the effective-policy port; added missing/unavailable reader regression. Tests, compilation and guards not run. Repository code-search index did not return references; full call-site verification remains pending.
- Identified the existing Modules transaction-bound static policy resolver (`lock_and_resolve_static_policy_state_in_transaction`) and the Auth invite composition/cursor lock example. Do not emulate it with a second request check or a separate transaction: integrate admission into the actual Flex owner transaction with the canonical lock order, and address remote Product writes at their owner boundary. This patch is request admission only. Safe disable, retained data/schema, FBA lifecycle admission and acceptance gates remain open.

## MP-05 Standalone Flex CRUD transaction admission checkpoint (2026-12-09)

- Reviewed base: `a500bb20cb9b2ffa41074d1d655370fe3d78d67d`, integrated on `7f09efd39eed1af51996fea195182005db025172` after checking concurrent changes. Extracted the existing Auth invite composition/cursor lock sequence into the shared host static-policy helper, retaining the exact invite binding and permission calculation. No new lock namespace, cursor, table, or counter.
- Serving standalone Flex schema/entry create, update and delete now start the owner transaction with the active tenant parent fence, then lock the active composition and Modules `module.lifecycle` cursor and evaluate static policy on that transaction. PostgreSQL uses READ COMMITTED; SQLite reserves the writer via owner helpers. Reject missing registry, inactive tenant, unavailable policy and disabled Flex before touching Flex aggregates, translations or Outbox. Locks remain until the existing commit. REST and GraphQL construct the governed adapter; explicit detached embedders retain the original constructor.
- Authored a missing-registry regression and extended REST roundtrip with stale positive request admission versus disabled live tenant intent and subsequent restoration. The fixture changes intent directly to exercise denial; it is not evidence of concurrent canonical lifecycle serialization. Commit-time denial uses the existing redacted Flex storage-error mapping (HTTP 500/internal GraphQL), distinct from ordinary request-time MODULE_NOT_ENABLED; a typed lifecycle denial needs a broader shared error-contract change.
- This slice only fences canonical static composition/lifecycle writers against six serving standalone CRUD operations. Attached definitions/values, both field-policy stores, Translation owner commands, remote FBA, full credential/RBAC revocation and raw SQL paths remain separate work. Detached adapter call-site inventory and actual PostgreSQL/SQLite contention, RLS and lock-order verification remain pending. No tests, compilation or guards executed. No acceptance gate closed.

## MP-05 Attached Flex definition transaction admission checkpoint (2026-12-09)

- Reviewed base: `3f13767bf2aa65053426c293e3f2e2b297675f9e`, integrated on `14b015645f6986a1c73da1cadc5280a946ef86ac` after checking concurrent changes. Share the previously implemented standalone governed transaction opener; add the explicit donor decision and stronger tenant-parent admission mode for definitions. The historical create paths already lock the tenant exclusively for the count guard: acquire that mode before composition and lifecycle cursor, never upgrade after those locks. Keep PostgreSQL READ COMMITTED and SQLite owner writer admission. The existing tenant, composition, lifecycle and schema generation authorities remain independent.
- Mount a governed definition registry in the serving GraphQL schema. User/Product/Order/Forum historical adapters and generic Taxonomy definitions open their actual create/update/deactivate/reorder transactions through the same admission contract. No nested or separate admission transaction. Preserve the existing transactional Outbox, definition cache invalidation, storage and detached constructor contracts. No change to donor business operations, schema migrations or persisted data.
- Added a missing-authority regression covering four operations for each registered donor; no storage tables are available in that fixture. Compilation, tests and guards not run. Real concurrent lifecycle disable and re-enable, lock-order/RLS evidence and detached call-site inventory remain unverified. In-transaction denial retains the existing internal error mapping.
- Attached values (especially Product FBA owner), both field-policy stores and Translation commands remain open; the shared transaction opener is available for subsequent integration. No acceptance gate closed.

## MP-05 Category attached Flex value transaction admission checkpoint (2026-12-09)

- Reviewed base: `e94e33bac8540634721780e1b9a60cb2e9ed0fe6`; integration base: `be53a54a2242be0d3dcefd61dcaf4ca32f6b1f3d`. Serving Category attached-value update and delete now begin through the existing transaction-bound Modules policy authority, requiring Flex and Taxonomy before acquiring the existing Flex schema generation (update) and Category owner locks. Missing authority fails closed; the same extracted persistence functions serve explicit detached adapters without duplicating value mutation logic. Category owner hard-delete cleanup is unchanged. No new module dependency, lock namespace, schema or persisted state.
- Authored SQLite regressions for missing authority, inherited/default admission, each disabled module decision and restored admission. The override fixtures model stale positive request admission; they do not prove actual concurrent lifecycle serialization. Existing detached PostgreSQL owner/cleanup tests remain unchanged. No compilation, tests or guards run.
- User, Order and Forum value mutation lock order, embedded/remote Product admission, both field-policy stores, Translation commands, post-commit readback, full credential/RBAC revocation and live contention/RLS evidence remain open. No acceptance gate closed.

## MP-05 local donor attached Flex value transaction admission checkpoint (2026-12-09)

- Reviewed base: `0ec120b5e9dff9b8924f7712c2ed527695cf446a`; integration base: `834c87340aa1eacffe88818961fbb3f3ebf95ce7`. All four local attached-value donors now use one governed serving adapter; missing authority fails closed even when Taxonomy is not compiled. Split the existing transaction opener into tenant-parent and Modules policy phases, without duplicating authority. Auth User locks the tenant and user before composition/lifecycle to preserve the established Auth identity-before-policy order. Category retains its existing schema-generation/owner revision law.
- Order and Forum attached update/clear are moved into explicit embedded owner transaction commands. Reuse the canonical Order row fence and non-deleted Forum topic mutation fence; load active definitions on the same connection/transaction instead of the pool. Preserve Flex validation, locale persistence and non-Flex metadata. The host retains admission and commit. Existing detached adapter uses the same persistence path. Ordinary donor business commands, owner cleanup and Product port selection are unchanged.
- Authored missing-authority coverage for every compiled local donor, plus User inherited admission, disabled Flex denial with unchanged user state, and restored admission; retained Category two-decision regression. Added owner regressions for Order transaction rollback/commit, reserved metadata, locale persistence and wrong-tenant denial, plus deleted Forum topic update/clear denial. Tests, compilation and repository guards not run. The fixtures change intent directly, not through a concurrent lifecycle command. Full Order/Forum contention, positive Forum attached roundtrip, detached writer inventory, typed denial, post-commit readback, Product owner/FBA, field policies, Translation admission and credential/RBAC revocation remain open. No acceptance gate closed.

## MP-05 Product attached Flex value transaction admission checkpoint (2026-12-09)

- Embedded Product update/delete require both Flex and Product in the active composition and enabled for the tenant. The owner transaction uses READ COMMITTED on PostgreSQL and acquires the tenant, composition and Modules lifecycle fences before the Product row. Receipts, storage, event publication and ordinary Product commands are unchanged.
- The standalone daemon does not own current Modules policy. It rejects authenticated attached mutations before receipt admission; schema replication does not confer write authority. Remote writes remain blocked until an authoritative policy fence can be held through remote owner commit. Remote attached reads remain available.
- Added regression sources for both module decisions, rejection with no authority, no Product revision/event on denied writes, and standalone gRPC denial before and after restart. Concurrent PostgreSQL behavior and the full MP-05 acceptance gate remain open.

## Automatic native connector membership

- The shared Manifest rule derives additions/pruning from the reviewed target
  owner set. Initial installer composition preview
  (`POST /api/install/composition/preview`, setup-token protected), additive
  presets and native module install/uninstall planning use that rule. The
  separate module dependency preview identifies connectors to remove; ordinary
  dependents still block. Both server and release build planning select marked
  connector features from the target.
- Connector fixtures exercise AI + Media, either owner absent, and ordinary
  dependents blocking removal. The embedded AI ↔ Media connector declares
  automatic build membership in the shipped catalog. It registers a typed
  sink instead of linking Media from AI; before provider egress it requires
  a configured sink, owner availability and Media create/update permissions.
  Media owns atomic localized persistence. Shipped profiles explicitly default
  the connector on, but it follows effective AI and Media availability and
  preserves tenant opt-out. Remote Media upload, in-flight work during owner
  removal, and real admitted rollout are separate gates. Installer apply still requires an admitted immutable
  distribution; MP-05 and the deployment controller remain open.
  SEO now links only the Media read-port contract and does not retain the
  Media implementation when the provider is absent. Full removal still
  requires compatible manifest membership: Profiles and Forum have real
  hard dependencies on Media and must be explicitly removed first, not
  cascaded. The Profiles Leptos storefront package now follows explicit
  Profiles membership instead of being selected by every `ssr` build. The
  ordinary default storefront still includes Profiles. A reviewed native
  release now selects the Media and Profiles server roots only when present
  in its manifest; ordinary Cargo defaults remain unchanged. The migration
  inventory still includes
  the Media and Profiles owner packages, but only their `migrations` features.
  Both keep their historical migrations even when neither runtime is selected.
  Blog (including its Leptos storefront) and Customer now link only the
  Profiles presentation contract.
  Customer continues to serve the record without profile enrichment when the
  host has no Profiles reader; Profiles still owns all visibility decisions.
  The Leptos admin picker used by Brand and Pages now links only the Media
  admin capability contract; the embedded host supplies the
  owner when selected. Native Media admin requests require effective tenant
  availability; the picker cannot access an unselected or disabled owner.
  The removal matrix distinguishes retained migration-only owner crates from
  runtime and UI packages, and checks the whole dependent fixture. The shared
  Media picker remains a UI package dependency of Pages and Brand, not a
  Media runtime or a mounted library route. Forum now uses host-selected
  Profiles ports for author projections, member cards and personal mentions.
  Without a selected provider, author enrichment is absent and member cards
  read no Forum statistics. Personal mentions fail closed; plain text and
  moderator mentions do not require Profiles.
  The strict Profiles-only removal matrix passes with Forum, Media, AI and
  AI ↔ Media still selected. The server retains only the Profiles owner
  migrations and the neutral contracts, not the Profiles runtime or
  storefront package. At `ad0c1e637704d22ff2445482d88b7460cfa7876c`, a local
  server executable built with the exact selector output from that snapshot,
  including embedded Leptos SSR. Binary symbols confirmed the four retained
  modules and Profiles migrations, with no Profiles runtime or storefront
  symbols. The executable reached its CLI argument handler without starting
  the host. This does not verify browser assets, a database-backed boot or
  live membership admission. Media and Profiles still require lifecycle,
  staged rollout and rollback evidence before live membership can be admitted.
- AI ↔ Order uses the same automatic membership rule. It replaces the host's
  direct AI-to-checkout wiring with a factory for a read-only status reader.
  Shipped profiles default to enabling the connector with Order; the reader still
  requires effective owner and connector policy and Order read permission.
  Order projects only saved status fields, not the full order or buyer data.
  The global installer migrator now selects migration-only features for
  Order and Commerce. It keeps the Order journal and Commerce's historical
  dependency ordering without linking their runtime services through the
  installer. At `491f74dfeb0236ad34649303bcff2f7e9997a5f1`, the exported
  Standard (794 steps) and Iggy (748 steps) plans were byte-identical before
  and after the split. Native Leptos Admin selects the Order and Commerce
  UI packages from their respective owners, with matching hydration and
  embedded SSR edges. Native
  Admin SSR and Wasm hydration both type-check with and without the two owners;
  their generated routes and navigation follow the same selection. The
  diagnostic server graph retains Admin while the historical Order and Commerce
  packages are migration-only and AI ↔ Order is absent. Native Storefront now
  selects Commerce checkout and its Cart, Fulfillment, Order and Payment
  surfaces from Commerce membership. Product keeps its independent catalog
  and shared client-side Cart types without enabling the Cart SSR adapter.
  The global migrator now takes only historical schema from Marketplace
  Allocation, Commission, Balance and Payout as well. Against
  `6d312927795bb107ff6e268f46de7014c7333764`, the exported Standard (796)
  and Iggy (750) plans match byte for byte; no numbered migration changed.
  The native server build selector follows reviewed membership for Order,
  Commerce, Marketplace and those four financial owners. A snapshot that omits Order must explicitly
  omit its ordinary dependents; only AI ↔ Order is automatically pruned.
  The strict Commerce, Marketplace and Order removal fixtures now slice the
  effective Cargo graph. The Order fixture retains both Leptos hosts, Product,
  Marketplace Seller and Listing, and AI ↔ Media. It retains the Order,
  Commerce and four financial owners only as historical migrations. The
  repository's release selector produced this exact feature set. At
  `9673d3c6f5ad8134aade0bc11e187c3f2072a14c`, the selected native server built
  and linked as a local Linux executable with both embedded Leptos host
  features. The generated registries retain Product in both UIs and omit the
  Order and Commerce UI packages. The ELF symbol table confirmed Product,
  Forum, Media, Marketplace Seller and Listing, and the AI connectors for
  Media, Blog and Product. It contained the six historical migration owners,
  but no Order or Commerce runtime, removed Marketplace runtime, Order or
  Commerce UI, or AI ↔ Order connector symbols. The AI Order advisory task
  contracts remain in the AI build; they are not the Order owner connector.
  The executable reached its argument handler without starting the host.
  Browser assets, a database-backed boot, and live membership admission were
  not verified.
- AI ↔ Product follows the same automatic membership rule. It binds to the
  host-selected Product catalogue; matched read and write authority is
  required to save localized copy with a predecessor revision.

- The four native AI connectors passed committed tenant enable/disable
  verification on PostgreSQL 17.12. The integration test uses the real Modules
  lifecycle writer and canonical Modules/Outbox migrations with fixture module
  registrations. Owner changes affect connector availability without changing
  its override or lifecycle revision. Explicit opt-out survives re-enabling the
  owner; an enabled ordinary consumer still blocks owner disablement. This does
  not verify HTTP entry points, full server startup, or deployment.
  Run against a disposable PostgreSQL instance with
  `RUSTOK_MODULES_TEST_DATABASE_URL` and a role allowed to create a database:
  `cargo test -p rustok-modules --test policy_commit_guard_sqlite postgres_native_ai_connectors_follow_committed_owner_toggles -- --ignored --exact`.


## Blog + Forum additive installation stage

On PostgreSQL 17.12 at source base
`76624afe2a0adbde4106f4fa9281415894d7ff12`, the real server composition service
reviewed Blog and Forum against a seeded serving composition with AI already
present. Content, Events and Taxonomy retained their existing identities. The
candidate added only Blog, Forum and the derived AI ↔ Blog connector. Preview
wrote no build; confirmation enqueued one build; an exact idempotency retry
returned its existing ID; candidate export did not change the serving manifest
or tenant defaults. The Cargo removal matrix independently verified the Blog and
Forum slices.

A diagnostic rerun with a fresh command ID, the same selection and the same
unchanged serving base queued a second build while the first was pending. Exact
retry safety alone was not deduplication of pending work across independent
commands. The Build owner now serializes admission by exact candidate identity
and reuses a queued, running, or completed candidate across separate command
receipts. A new command may retry a failed or cancelled candidate. Existing
duplicate rows are left intact.

This stage uses the real owner and build queue with fixture registry descriptors
and an isolated database. It does not verify an authenticated additive-preset
endpoint, build or sign the candidate, admit a release, or perform an observed
rollout. In particular, a queued candidate is not an installation.

The signed rollout preflight still stops before deployment. The trusted worker
materializes the exact admitted native candidate source and manifest and
refuses a server plan that does not match the reviewed source's feature graph.
A local before/after check with digest-verified snapshots confirmed that the
release resolver selects the Blog and Forum packages for embedded storefront
and admin hydration, adds the AI ↔ Blog connector to the server, and keeps
Content, Events and Taxonomy in both server graphs. This checked Cargo
dependency graphs, not output artifacts. The worker now has a separate
unpublished native server stage: fixed locked and offline Cargo, the exact
owner-claimed manifest, the archive's unchanged dependency lock, and a fresh
output directory. A fixture exercises real Cargo linking with Blog, Forum and
their connector feature roots. It is not a build of the full platform modules.
The existing embedded Admin recipe now supports offline execution against a
digest-pinned composition snapshot and immutable Cargo/npm locks. The
preinstalled toolchain and dependency caches must already be available; the
recipe cannot hydrate missing tools or packages in this mode. The native
server stage runs the recipe itself when embedding Admin and checks the resulting file inventory before and after compiling. The
promotion launcher is not the native orchestrator. Full Storefront output,
lease orchestration, signed role bundle, admission and observed rollout
remain open. The checked-in Installer adapter does not provide rollout;
a separate supported controller for the isolated stand is not yet verified.
Do not install an unsigned or unmatched binary as a shortcut.

```sh
# Set RUSTOK_PRESET_TEST_DATABASE_URL to a disposable PostgreSQL database first.
cargo test -p rustok-server --no-default-features --test platform_composition_build_service \
  postgres_blog_and_forum_preset_reuses_shared_dependencies_and_replays_build -- --ignored --exact
```


## 7. Existing blockers to carry forward

At the reviewed baseline, module selection, seed profiles, shared installer, manifest validation and module lifecycle exist, but no complete functional preset workflow is verified. Current AI and Iggy are deployment-scoped extensions with Core runtime kind; no ordinary tenant toggle is safe for those globally active handles today. Current default enablement includes commerce and other modules independent of this proposed catalog. Native build candidate coverage is incomplete, and the installer owner plan reports unavailable desired/observed rollout adapters. Next.js is externally deployed. Core-only compilation, actual physical optional exclusion, full UI parity and durable lifecycle transitions have not been verified by this planning change.

Preserve and close these gaps in the owning stages. Existing install/update/rollback/retention/security work remains in its owner plans. Do not expand this feature into unrelated architecture or audit work.

## 8. Verification and handover

Use focused crate tests for manifest, Modules and Installer; feature-neutral installer and exact composition checks; scoped server/native/GraphQL/CLI and both client checks; PostgreSQL lifecycle/replay and deployment evidence where applicable. Run repository documentation/ADR/manifest guards. Maintainer runs compilation and tests where agent execution is unavailable; report such evidence as pending, not passed.

For each completed stage record date, main commit, changed owner contracts, verification evidence and any remaining blockers here. MP-01 source is available; run `cargo test -p rustok-modules --no-default-features --lib presets::tests` and repository documentation/ADR guards, review the actual catalog and finish acceptance before marking it complete.
