# Module presets and installation defaults

- Date: 2026-12-08
- Decision status: Accepted
- Implementation status: In progress
- Owners: rustok-modules, rustok-manifest, rustok-installer, rustok-distribution, platform UI hosts
- Extends: [Module composition is the manifest](./2026-11-12-module-composition-is-the-manifest.md), [Installer topology composition identity](./2026-07-12-installer-topology-composition-identity.md)
- Supersedes: The deployment-extension classification and permanent non-toggleability exception for AI/Iggy in [Core and Optional](./2026-02-19-module-kind-core-vs-optional.md) (partial; existing runtime behavior remains until safe cutover)
- Superseded by: [Optional AI Order status binding](./2026-12-12-ai-order-status-binding.md) for Order status and [AI owner bindings](./2026-12-12-ai-owner-bindings.md) for Blog, Product and Media

## Context

RusToK serves CMS, commerce, community, CRM and headless deployments. A fixed default domain selection or a larger mandatory kernel is unnecessary. The existing installer has technical profiles, a module selection and seed policy, but not a composable functional preset catalog. AI and Iggy currently use deployment-scoped runtime wiring with Core runtime identity despite optional manifest membership. This is current implementation, not the desired operator taxonomy.

## Decision

Keep exactly two module kinds: Core and Optional. The thirteen system modules are modules, auth, cache, channel, email, index, search, outbox, events, iggy_connector, tenant, rbac and translation. Pages, Page Builder and their content dependencies remain Optional.

A module preset is a named, independently selectable collection of module roots. Operators may combine any compatible presets, choose individual modules, or select no functional presets. Presets do not own installed state. Default selection is distinct from mandatory membership: AI is Optional and preselected in all ordinary builds, with explicit removal/deselection available for exact core-only. Include compatible AI provider adapters and consumer-specific bridges only when their actual prerequisites are selected. AI absence or missing configuration cannot prevent core/manual Translation operation, and no provider calls or paid service are implicitly activated.

Media remains Optional but is selected by all functional presets to provide a common media library. This is a product default, not a blanket hard dependency or proof of attachment support. Marketplace includes the Online Store root selection plus marketplace capabilities.

Iggy Connector is Core and not a preset choice. The broker is not required, and Events uses Outbox by default. Alloy is Optional and independently opt-in under advanced infrastructure, default-off. Deployment-wide switching is governed by [Separate Outbox and Iggy delivery profiles](./2026-12-03-separate-outbox-and-iggy-profiles.md). Alloy is not required for neutral sandbox execution; retain the [neutral sandbox boundary](./2026-07-11-neutral-sandbox-foundation.md). Optional does not mean that an unsafe tenant toggle is allowed for deployment-wide infrastructure. Scope, active consumers, draining and release admission determine which lifecycle operations are currently safe; runtime packaging is not a third module kind.

Separate backend activation, admin visibility and storefront activation where supported. Core backend activation cannot be disabled. Public access controls enforce actual server-side policy. Demo content is an independent opt-in; production defaults to no demo data.

## Sources of truth and ownership

Modules owns the preset catalog and reviewed module selection; Manifest owns composition validation and dependency graph semantics. The selected manifest and admitted release remain composition authorities. Installer consumes the exact reviewed composition, not a parallel build or module lifecycle authority. Existing deployment profiles/topology and seed profiles keep their current meanings. UI and CLI consume shared catalog and preview results; owners retain their own seed/data and runtime capabilities.

### Automatic native connectors

An operational, reviewed stateless connector is an Optional native module, not
a third kind or preset root. Mark it with `automatic_connector = true` in the
first-party shipped manifest only after it implements a real adapter. Its two
distinct non-connector owners are its ordinary dependencies, declared by its
package and runtime. Owners never depend on the connector. Resolve ordinary
selection first, then include each reviewed connector when both owners are
present. The rule must not pull in either owner or activate a tenant capability.

When an owner leaves the desired composition, its automatic connectors leave
with it. Ordinary dependents of the owner or one of its connectors still block
removal; never cascade ordinary modules. Show connector changes in the reviewed
plan. Release admission and lifecycle/drain policy still govern execution; do
not treat computed removal as completed uninstall. A generated connector is not
eligible for automatic selection merely because it has scaffolded dependencies.

### Tenant availability of a stateless connector

Tenant intent remains separate: the deployed profile may explicitly default a
connector on, and a tenant's explicit off override takes precedence. Effective
availability then requires both owners. A reviewed stateless native connector
can declare dependency-gated tenant lifecycle: owner disablement does not run
connector hooks, create or clear overrides, or disable ordinary dependents.
An enabled ordinary dependent of the owner or of a connector that would lose
availability still blocks the owner toggle. The Modules owner applies both
rules; the connector still authorizes each request before any provider call.
Media, Blog and Product retain this contract. [Order status](./2026-12-12-ai-order-status-binding.md) now uses an optional read binding.
Custom profiles keep control of their tenant defaults.

## Invariants

### Allowed states

- Any compatible union of presets and explicit module choices, with all mandatory roots and transitive dependencies.
- AI default-on yet explicitly absent, Alloy default-off, Iggy broker opt-in, or an exact thirteen-core deployment without a broker.
- A module installed but inactive, or backend active with an optional public surface disabled, subject to owner constraints.

### Forbidden states

- Removing or disabling the Core backend; treating a preset as a module, installed authority, mandatory edition, or third kind.
- Missing dependencies, duplicate installation, hidden compulsory AI, Alloy or Iggy broker, or unsafe infrastructure toggle.
- Claiming physical installation or removal before exact bundle admission and observed deployment; hiding navigation as a substitute for authorization.
- Automatically sending external inference requests, switching delivery profiles, deleting data or enabling demo effects merely because a preset is selected.

## Non-goals

New module manager, new deployment controller, new sandbox, new audit ledger, universal reverse migration, implicit Next.js host provisioning, or changing domain owners.

## Data, transaction, and concurrency boundary

Preview is side-effect-free and binds exact catalog/manifest revision, closure, versions and selection intent. Confirmation revalidates through existing admission/conflict fences; stale previews fail closed. Use existing build, release, installer receipt and lifecycle operations for retry, reconciliation and recovery. No new persisted preset-installation authority. Explicit destructive operations preserve existing retention and dependency policies. Demo providers use tenant-scoped stable ownership/receipts, preserving user-created/modified data during cleanup.

## Context dimensions

Deployment composition, tenant activation, authorized principal, channel/surface, locale and trace are distinct. Catalog display localization does not change stable IDs or graph identity. Server-enforced permission and surface policy apply independently. No currency/timezone effect on composition.

## Events and projections

Existing module lifecycle and deployment events remain owner-owned. Preset status is derived from the observed module state. Surface projections/caches must respect current access policy; demo mutations use owner-local contracts and their justified side effects. Iggy delivery transitions preserve durable accepted work.

## Failure semantics

Unknown roots, unsatisfied or conflicting dependencies, missing artifacts, stale previews and unsupported transitions fail with actionable reasons. AI without credentials is unavailable for inference without breaking core. Iggy outage cannot silently switch delivery. Alloy absence cannot bypass sandbox policy. Preserve existing receipts and recovery semantics; never report success from a preview.

## Migration and cutover

Implement in the [separate module presets plan](../docs/modules/module-presets-plan.md). Keep the existing runtime protection for globally active AI/Iggy until lifecycle scope, safe drain, build and authorization are implemented. Synchronize manifest/package metadata, registry, build feature derivation and both clients in each completed vertical slice. Keep existing installations unchanged until an explicit reviewed operation; no automatic removal or activation from changed defaults.

## Alternatives considered

Fixed editions and making Pages/Builder/AI core were rejected because optional composition and multi-select presets support the same first-run experience without making unrelated domain functionality mandatory. Treating Iggy/Alloy as a third kind was rejected: the relevant distinction is lifecycle scope and prerequisites, not module taxonomy.

## Verification

Prove exact core-only and default AI builds; combined-preset dependency deduplication; stale/invalid preview rejection; Core protection across entry points; optional infrastructure absence and safe transitions; installer and UI parity; actual route/data policy and repeatable demo setup/cleanup. Retain runtime evidence before claiming completion.

## Consequences

The default user experience is richer while the kernel remains small. The dependency resolver, build closure and deployment transition must be complete before the UI can promise actual installation. Implementation progress is maintained solely in the feature plan.
