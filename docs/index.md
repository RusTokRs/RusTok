---
id: doc://docs/index.md
doc_type: current_contract
status: current
owner: platform-architecture
canonical_for:
  - documentation-map
language: markdown
---

# RusTok: Documentation Map

This file is the canonical entry point for repository documentation.
Follow the authority and source-of-truth hierarchy defined in [AGENTS.md](../AGENTS.md) §1.

Documentation in `docs/` describes the platform as a whole.
Component-local documents live in `apps/*/docs/`, `crates/{libs,modules,ui,utils,workers}/*/docs/` and `README.md` adjacent to code.

## How to Use the Map

1. **Architecture & Foundation:** Start with [Architecture Quick Reference](../ARCHITECTURE.md) and [Platform Overview](./architecture/overview.md).
2. **Architecture Decisions:** Consult the [ADR Registry](../DECISIONS/README.md) for authoritative accepted decisions.
3. **Module System:** Use [Module Platform Overview](./modules/overview.md) and [Module and Owner Registry](./modules/registry.md).
4. **UI & Frontends:** Consult [UI Architecture](./UI/README.md) and [Fluid Frontend Architecture (FFA)](./UI/module-package-architecture.md).
5. **Operations & Config:** Use [Platform Configuration & Environment Reference](./operations/configuration-reference.md) and [Operations README](./operations/README.md).
6. **Continuous Quality & Audits:**
   - [CodeGraph and GitNexus tool selection and fallback](../AGENTS.md#22-optional-codebase-intelligence-tooling-codegraph-and-gitnexus)
   - [Continuous Code Review (By-Module Crate Audit)](./standards/continuous-review-ledger.md)
   - [Cross-Cutting Architectural Review (CCAR)](./standards/cross-cutting-review-ledger.md)
   - [Architecture & Documentation Governance (DAR)](./standards/docs-governance-ledger.md)
   - [GitNexus Deep Graph Audit (GDAC)](./standards/gitnexus-deep-audit-plan.md)

## Required Starting Documents

- [Platform delivery roadmap](./roadmaps/platform-delivery.md) — [public contracts for every module](./roadmaps/platform-delivery.md#1-public-contracts-for-every-module), [API tests](./roadmaps/platform-delivery.md#api-tests-during-contract-migration), [builds](./roadmaps/platform-delivery.md#2-derive-and-verify-builds), [installed Digital Case acceptance](./roadmaps/platform-delivery.md#functional-mvp) and [independent developer release](./roadmaps/platform-delivery.md#platform-mvp).
- [Architecture Quick Reference](../ARCHITECTURE.md)
- [Contract-First Fluid Architecture](./architecture/overview.md#contract-first-fluid-architecture) — platform vision, [accepted decision](../DECISIONS/2026-12-13-contract-first-fluid-architecture.md), [baseline and delivery order](./research/fluid-backend-architecture-unified-plan.md#contract-first-delivery) and [ten acceptance scenarios](./research/fluid-backend-architecture-unified-plan.md#acceptance-scenarios).
- [Independent module authors](./modules/module-authoring.md#select-an-extension-profile) — supported profiles, [publication rules](./backend/module-backend-architecture.md#publishing-a-contract) and [external verification](./backend/module-backend-verification.md#external-contract-evidence).
- [ADR Registry](../DECISIONS/README.md)
- [ADR: Owner-Local Operations and Justified Derived Infrastructure](../DECISIONS/2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md) — owner-local CRUD/reads by default, events only for durable asynchronous cross-owner effects, and evidence-gated projections/indexes.
- [ADR: RBAC operator role-assignment history](../DECISIONS/2026-12-11-rbac-role-assignment-history.md) — exact history captured with administrative replacements and read through one tenant-scoped owner query.
- [ADR: Durable Comment Revision Authority](../DECISIONS/2026-12-04-comment-revision-authority.md) — Comments-owned revision and authoritative visibility facts, Blog-owned cache generation and reconciliation.
- [ADR: Forum quote content history](../DECISIONS/2026-12-08-forum-quote-content-history.md) — immutable localized body snapshots, relation-revision mapping, Forum-journal publication proof and current-access rechecks; implementation is in progress.
- [Platform processes and tenant automation](../DECISIONS/2026-12-22-workflow-and-automation.md) — [Workflow runtime](../crates/modules/rustok-workflow/docs/README.md) and [Automation authoring](../crates/modules/rustok-automation/docs/README.md).
- [Automation use-case matrix](../crates/modules/rustok-automation/docs/use-case-matrix.md) — product goals, domain coverage, required capabilities, and pilot candidates.
- [Proposed ADR: Workflow cron durable scheduling and recovery](../DECISIONS/2026-11-23-workflow-cron-durable-scheduling-and-recovery.md) — workflow-owned schedule cursors, per-firing claims, conservative recovery and operator evidence.
- [ADR: Durable Auth recovery email delivery](../DECISIONS/2026-12-13-auth-recovery-email-delivery.md) — original-expiry signing, owner-held intent, opaque event identity and fail-closed SMTP recovery.
- [ADR: Proof-bound direct session refresh recovery](../DECISIONS/2026-11-26-session-refresh-retry-proof.md) — retain rotated digests and recover only the current successor with the original secret operation proof during grace.
- [ADR: Tenant admission fence for auth identity and session credential issuance](../DECISIONS/2026-11-28-auth-session-tenant-admission.md) — linearize auth identity creation and register/login/refresh issuance with tenant deactivation, while preserving replay-only revocation after admission is lost.
- [ADR: Tenant Parent Cascade and Cross-Owner Lock Admission](../DECISIONS/2026-12-03-tenant-parent-cascade-lock-admission.md) — owner-specific tenant child preflight, phased security authorization/slug/RBAC locks, and separate durable generation authorities.
- [ADR: Registry Trigger & Durable Generation Authority](../DECISIONS/2026-12-02-registry-trigger-durable-generation-authority.md) — owner-first registry release fences and distinct Modules security/RBAC invalidation authorities.
- [ADR: Canonical Auth MAC proofs](../DECISIONS/2026-11-25-canonical-auth-mac-proofs.md) — unversioned reset and consent proofs with strict encoding.
- [ADR: OAuth browser authorization CSRF boundary](../DECISIONS/2026-11-25-oauth-browser-authorization-csrf.md) — cookie-authenticated authorization GETs are side-effect-free and require a CSRF-bound POST before code issuance.
- [ADR: Installer HTTP job crash quarantine](../DECISIONS/2026-11-24-installer-http-job-crash-quarantine.md) — heartbeat-based interruption detection, fail-closed recovery status, and no automatic lease takeover or target replay.
- [ADR: Fly save-attempt correlation and peer-write fencing](../DECISIONS/2026-11-24-fly-save-attempt-correlation-and-peer-write-fencing.md) — UUID-backed save response correlation, editor-scoped cross-tab fencing, and the boundary between draft save and release gating.
- [ADR: Pages document save receipts and owner-bound draft provenance](../DECISIONS/2026-11-23-page-document-save-receipts.md) — durable document receipts, exact tenant/user draft ownership, and fail-closed treatment of unattributed legacy sessions.
- [ADR: Page Builder server preview delivery](../DECISIONS/2026-11-12-page-builder-server-preview-delivery.md) — standalone preview rechecks current page-source authorization before loading a draft session.
- [ADR: Channel-owned language policy and transparent tenancy](../DECISIONS/2027-01-01-channel-owned-language-policy.md) — independent Channel language sets and defaults, neutral application locale context, preserved project isolation.
- [Platform Overview](./architecture/overview.md)
- [Architecture Principles](./architecture/principles.md)
- [API and Surface Contracts](./architecture/api.md)
- [Routing](./architecture/routing.md)
- [Module Architecture](./architecture/modules.md)
- [Distribution Profiles and Builds](./architecture/distribution-profiles.md)
- [Settings and Configuration Architecture](./architecture/settings.md)
- [Platform Glossary](./glossary.md)
- [Module and Owner Map](./modules/registry.md)
- [UI Architecture and Landscape](./UI/README.md)
- [UI Workbench Architecture](./UI/ui-workbench-architecture.md)

## Module System

### Platform Overview and Guides

- [Module Platform Overview](./modules/overview.md)
- [How to Write a Module in RusToK](./modules/module-authoring.md)
- [`rustok-module.toml` Contract](./modules/manifest.md)
- [Module and Application Registry](./modules/registry.md)
- [FFA/FBA Readiness Board and Boundary Evidence](./modules/registry.md#ffafba-readiness-board-module-owned-ui)
- [Module Platform Crate Registry](./modules/crates-registry.md)
- [Module Documentation Index](./modules/_index.md)
- [Module Documentation Template](./templates/module_contract.md)

### Module Control Plane and Workers

- [ADR: Modules physical object identity](../DECISIONS/2026-12-08-module-physical-object-identity.md) — permanent physical allocation and generation-bound collection authority; implementation in progress.

RusToK provides a sandboxed, extensible module runtime supporting native Rust crates, isolated Rhai scripting workers, and WASM guest modules managed through `rustok-modules` and platform build/node workers.

- [`rustok-modules` Control-Plane Documentation](../crates/modules/rustok-modules/docs/README.md)
- [`rustok-manifest` Foundation Documentation](../crates/libs/rustok-manifest/docs/README.md)
- [`rustok-runtime` Portable Instance and Deployment Primitives](../crates/libs/rustok-runtime/docs/README.md)
- [Module Control-plane Consolidation Plan](./modules/module-control-plane-consolidation-plan.md)
- [Module Presets and Installation Plan](./modules/module-presets-plan.md) — composable functional presets, default AI, opt-in infrastructure, install and demo-data delivery.
- [`rustok-build-source` Deterministic Source Archives](../crates/utils/rustok-build-source/docs/README.md)
- [`rustok-build-publication` Credential and Signing Foundation](../crates/utils/rustok-build-publication/docs/README.md)
- [`rustok-module-build-worker` Documentation](../crates/workers/rustok-module-build-worker/docs/README.md)
- [`rustok-module-sdk` Generated Guest Bindings](../crates/utils/rustok-module-sdk/docs/README.md)
- [`rustok-module-template` Canonical Rust Component Template](../crates/utils/rustok-module-template/docs/README.md)
- [`rustok-module-build-dispatcher` Documentation](../crates/workers/rustok-module-build-dispatcher/docs/README.md)
- [`rustok-module-build-transport` Build-Worker gRPC Documentation](../crates/workers/rustok-module-build-transport/docs/README.md)
- [`rustok-artifact-node-transport` Node-Agent gRPC Documentation](../crates/workers/rustok-artifact-node-transport/docs/README.md)
- [`rustok-artifact-node-controller` Node-Agent Controller Documentation](../crates/workers/rustok-artifact-node-controller/docs/README.md)
- [`rustok-artifact-node-reconciler` Topology Reconciliation Documentation](../crates/workers/rustok-artifact-node-reconciler/docs/README.md)
- [`rustok-artifact-node-agent` Node Materialization Documentation](../crates/workers/rustok-artifact-node-agent/docs/README.md)
- [`rustok-verification-worker` Documentation](../crates/workers/rustok-verification-worker/docs/README.md)
- [`rustok-verification-transport` gRPC Documentation](../crates/workers/rustok-verification-transport/docs/README.md)
- [`rustok-static-distribution-worker` Documentation](../crates/workers/rustok-static-distribution-worker/docs/README.md)
- [`rustok-registry-validation-worker` Documentation](../crates/workers/rustok-registry-validation-worker/README.md)
- [`rustok-worker-transport` mTLS Foundation](../crates/workers/rustok-worker-transport/docs/README.md)
- [Federated Registry Freshness Verification](../scripts/verify/verify-marketplace-registry-freshness.mjs)
- [`rustok-sandbox` Execution Foundation Documentation](../crates/workers/rustok-sandbox/docs/README.md)
- [`rustok-sandbox-transport` Streaming Worker Transport](../crates/workers/rustok-sandbox-transport/docs/README.md)
- [`rustok-sandbox-worker` Isolated Rhai Worker](../crates/workers/rustok-sandbox-worker/docs/README.md)
- [`rustok-events-module` Runtime Adapter Documentation](../crates/modules/rustok-events-module/docs/README.md)

### Module Backend Guides

- [Architecture Guide](./backend/module-backend-architecture.md) — backend ownership, FBA capability versus whole-module scope, composition, packaging and transaction boundaries
- [FBA Concept](./research/fluid-backend-architecture.md) — portability target and supported-profile terminology
- [Unified FBA Plan](./research/fluid-backend-architecture-unified-plan.md) — [next open binding](./research/fluid-backend-architecture-unified-plan.md#next-open-binding), [public contract migration by module](./research/fluid-backend-architecture-unified-plan.md#public-contract-migration-by-module), [layout checks](./research/fluid-backend-architecture-unified-plan.md#contract-package-layout-checks), [progress measures](./research/fluid-backend-architecture-unified-plan.md#how-to-measure-progress) and gated remote roadmap
- [Implementation Guide](./backend/module-backend-implementation.md) — crate layout, runtime helpers, transport adapters, ports and forbidden patterns
- [Verification Guide](./backend/module-backend-verification.md) — fast guardrails, targeted Rust checks and FBA evidence

### Module UI Guides

- [Module UI Packages Index](./modules/UI_PACKAGES_INDEX.md)
- [UI Packages Quick Start](./modules/UI_PACKAGES_QUICKSTART.md)

### Domain Module Documentation

- [Digital Keys custody and external invoice intake](../DECISIONS/2026-12-09-digital-key-custody.md)

- [ADR: Canonical JWT keyring document](../DECISIONS/2026-11-25-jwt-canonical-keyring-document.md) — unversioned file shape and bounded monotonic generations.
- [ADR: Canonical JWT claims](../DECISIONS/2026-11-25-jwt-canonical-claims.md) — explicit access grant type/scopes, direct issuance nonce and mandatory invitation nonce.
- [ADR: Mandatory JWT key identity](../DECISIONS/2026-11-25-jwt-mandatory-key-identity.md) — no missing-ID or raw-root JWT bridge.
- [ADR: Per-key access JWT signature algorithms](../DECISIONS/2026-12-08-access-jwt-key-algorithms.md) — access supports RS256 and ES256, with per-key pinning and mixed verification history.
- [ADR: RS256-only JWT architecture](../DECISIONS/2026-11-25-rs256-only-jwt.md) — retained for internal-link purposes and the historical cutover.
- [ADR: Canonical JWT algorithm metadata](../DECISIONS/2026-11-25-jwt-canonical-algorithm-metadata.md) — superseded historical algorithm metadata contract.
- [ADR: JWT authority rollback witness](../DECISIONS/2026-11-25-jwt-rollback-witness.md) — authenticated full-state checkpoint, witness-first commits and offline recovery.
- [ADR: Independent JWT authority](../DECISIONS/2026-11-25-jwt-independent-authority.md) — separate restore domain, pinned identity and offline cutover.
- [ADR: JWT clock discontinuity protection](../DECISIONS/2026-11-25-jwt-clock-discontinuity.md) — dual lease deadlines, bounded DB clock samples and sticky local fencing.
- [ADR: JWT emergency key revocation](../DECISIONS/2026-11-25-jwt-emergency-revocation.md) — irreversible identity bans and bounded lease enforcement.
- [ADR: JWT rolling replica admission](../DECISIONS/2026-11-25-jwt-rolling-admission.md) — registered grants and compatible staged signer promotion.
- [ADR: JWT cluster lease barrier](../DECISIONS/2026-11-25-jwt-cluster-lease.md) — bounded crypto leases and database-serialized generation drain.
- [ADR: Durable JWT generation fence](../DECISIONS/2026-11-25-jwt-generation-fence.md) — authenticated persistent generation and lifetime key identity admission.
- [ADR: Process-local JWT keyring publication](../DECISIONS/2026-11-25-jwt-hot-rotation.md) — versioned host file, shared runtime fence and atomic key publication.
- [ADR: Immutable prepared JWT keyring snapshots](../DECISIONS/2026-11-25-jwt-prepared-keyring.md) — once-only preparation, shared immutable keys and candidate replacement.
- [ADR: JWT purpose keyrings and cryptographic separation](../DECISIONS/2026-11-25-jwt-purpose-keyrings.md) — independent access, reset, verification and invite keys.
- [ADR: JWT keyring and controlled verification retirement](../DECISIONS/2026-11-25-jwt-keyring.md) — active signing key, exact key ID selection and bounded verification retirement.
- [Auth Module Documentation](../crates/modules/rustok-auth/docs/README.md)
- [RBAC Module Documentation](../crates/modules/rustok-rbac/docs/README.md) — canonical persisted relation reads/writes, transaction-backed role-mutation facts and administrator continuity, and uncached tenant-policy decisions used by owner-transaction purge authorization.
- RBAC host request snapshots feed the module policy engine through its resolver
  contract; persisted role-user queries remain module-owned. These boundaries
  and their remaining verification gates are recorded in the RBAC local plan.
- [MCP Capability Documentation](../crates/modules/rustok-mcp/docs/README.md)
- [AI Capability Documentation](../crates/modules/rustok-ai/docs/README.md) — provider-neutral RAG ingestion and retrieval
- [Content Module Documentation](../crates/modules/rustok-content/docs/README.md)
- [Cart Module Documentation](../crates/modules/rustok-cart/docs/README.md)
- [Product axis reconfiguration and standalone SKU recovery](../crates/modules/rustok-product/docs/variant-axis-reconfiguration.md) — source-only bounded preview/full-tuple CAS/receipts and Next/Leptos immutable full-request recovery, with unexecuted runtime gates.
- [Product sparse combination browser](../crates/modules/rustok-product/docs/variant-combinations.md) — bounded local filters/pages and explicit tuple picking in both admin clients; no automatic SKU/price/stock generation and no runtime sign-off.
- [Product image Media retention workflow](../crates/modules/rustok-product/docs/media-reference-retention.md) — accepted owner ordering, durable release queue, bounded backfill and explicit unexecuted runtime gates.
- [Media Module Documentation](../crates/modules/rustok-media/docs/README.md)
- [Order Module Documentation](../crates/modules/rustok-order/docs/README.md)
- [Pricing Module Documentation](../crates/modules/rustok-pricing/docs/README.md)
- [Flex Module Documentation](../crates/modules/flex/docs/README.md)
- [`rustok-page-builder` Runtime Contract](../crates/modules/rustok-page-builder/docs/README.md)
- [`rustok-translation-targets` Provider Contract](../crates/libs/rustok-translation-targets/docs/README.md)
- [`rustok-ai-translation` Machine-Translation Bridge Contract](../crates/modules/rustok-ai-translation/docs/README.md)
- [Messenger Module Documentation](../crates/modules/rustok-messenger/docs/README.md) and [implementation plan](../crates/modules/rustok-messenger/docs/implementation-plan.md)

### Implementation Plans and Machine-Readable Contracts

- [Implementation Plans Registry](./modules/implementation-plans-registry.md)
- [Module Release and Rollback Plan](./modules/module-release-rollback-plan.md) — end-to-end portable instance-root, source, artifact, installation, update, recovery, retention, and database-safety contract for platform, native, WASM, and Rhai releases; tracks the in-progress owner/namespace storage cutover, actual snapshot/restore copy verification and source holds, shared [opaque namespace object keys](../crates/utils/rustok-storage/docs/README.md), production purge fences, and protected recovery requirements separately from bounded ledger tests.
- [Richtext Implementation Plan](./modules/rich-text-implementation-plan.md)
- [Page Builder Backlog (the one owned plan)](./modules/page-builder-backlog.md)
- [Admin Parity: Rust FFA vs Next](./modules/admin-parity.md)
- [Translation Module Implementation Plan](./modules/translation-implementation-plan.md) — owner-safe control plane, 49-operation admin contract, guarded human workflow controls, private workflow collaboration, checksum-verified expiring interchange artifacts, fixed-cardinality content-free observability, and AI machine-translation workflow
- [Machine-readable Translation Surface Registry](./modules/translation-surfaces.json)
- [Page Builder FBA Registry](../crates/modules/rustok-page-builder/contracts/page-builder-fba-registry.json)
- [Page Builder Wave Evidence Template](../crates/modules/rustok-page-builder/contracts/page-builder-wave-evidence-template.json)
- [Page Builder Control-plane Dry-run Contract](../crates/modules/rustok-page-builder/contracts/page-builder-control-plane-dry-run.json)
- [Page Builder Flutter Wave Hand-off Contract](../crates/modules/rustok-page-builder/contracts/page-builder-flutter-wave-handoff.json)
- [Synthetic Pages Wave 0 Dry-run Evidence Packet](../crates/modules/rustok-page-builder/contracts/evidence/pages-wave0-dry-run-evidence.json)

## UI and Client Surfaces

- [UI Overview](./UI/README.md)
- [GraphQL and Leptos Server Functions](./UI/graphql-architecture.md) — including native/GraphQL parity for owner-owned storefront payment collection/refund reads
- [Storefront and Checkout Slots Contract](./UI/storefront.md)
- [Flutter Mobile Storefront Host](../rustok_mobile/apps/rustok_frontend_mobile/README.md)
- [Flutter Mobile Package Catalog/Cart](../rustok_mobile/packages/rustok_catalog_mobile/README.md)
- [Admin ↔ Server Quick Start](./UI/admin-server-connection-quickstart.md)
- [SEO Runtime/Control-plane Contracts (`rustok-seo`)](../crates/modules/rustok-seo/docs/README.md)
- [SEO Operations Runbook](../crates/modules/rustok-seo/docs/operations-runbook.md)
- [Rust UI Component Catalog](./UI/rust-ui-component-catalog.md)
- [Richtext Track](./modules/rich-text-implementation-plan.md) — shared editor
  runtime, completed Blog article source cutover, and Next/Leptos integration
- [Shared browser richtext runtime](../packages/richtext/README.md)
- [Page Builder Track](./modules/page-builder-backlog.md)
- [i18n Architecture](./architecture/i18n.md)
- **Module UI Package Guides** (read the relevant one when working on `crates/modules/rustok-*/admin` or `crates/modules/rustok-*/storefront`):
  - [Architecture Guide](./UI/module-package-architecture.md) — FFA, `core/transport/ui` split, dual-path model, Dioxus-readiness and [optional integrations in owner screens](./UI/module-package-architecture.md#optional-integrations-inside-module-editors)
  - [Implementation Guide](./UI/module-package-implementation.md) — file structure, internal crates, i18n, URL-selection, manifest wiring, forbidden patterns
  - [Verification Guide](./UI/module-package-verification.md) — all verification commands, what each checks, common errors

## Architecture and Foundation

- [CRM, ERP, and Accounting Matrix and Plan](./architecture/crm-erp-accounting-matrix-and-plan.md) — exhaustive domain overlap matrix, atomic module decomposition, and FFA mobile integration plan for CRM, ERP, and Accounting capabilities in RusToK.
- [Workplace & Collaboration SuperApp Plan](./architecture/workplace-collaboration-superapp-plan.md) — team messaging, collaborative docs (Loro CRDT), LiveKit WebRTC calls, calendar scheduling, and live ERP block embedding.
- [ADR: Durable invalidation for GraphQL role-grant edits](../DECISIONS/2026-11-02-rbac-graphql-grant-invalidation.md) — grant replacement and the durable recovery generation commit together.
- [ADR: Invalidated RBAC request snapshots fail closed](../DECISIONS/2026-11-02-invalidated-rbac-request-scope.md) — matching invalidated request scopes cannot fall back to unscoped grants.
- [ADR: Managed value-cache lifecycle](../DECISIONS/2026-12-12-managed-value-cache-lifecycle.md) — retained handles and terminal runtime retirement, without changing distributed authority.
- [ADR: Cache namespace write fencing](../DECISIONS/2026-12-12-cache-namespace-write-fencing.md) — source loads and CAS stay within the locally observed namespace generation.
- [ADR: RBAC cache-resolution consistency failures](../DECISIONS/2026-11-02-rbac-cache-resolution-consistency.md) — rejected cached permission reads produce a typed error rather than an unvalidated grant set.
- [ADR: Atomic CRM, ERP, and Accounting Domain Architecture](../DECISIONS/2026-10-12-atomic-crm-erp-accounting-architecture.md) — sovereign domain decomposition into atomic crates, transactional outbox choreography, and Flex/FFA parity.
- [Settings and Configuration Architecture](./architecture/settings.md) — canonical current-state inventory and accepted target for platform settings, module settings, lifecycle retention, update compatibility, minimal unconditional dependencies, tenant integrations, contextual capabilities, localization, secrets, activation, and verification.
  - [Settings implementation plan](./architecture/settings.md#settings-implementation-plan) — shared library adoption, Root Tenant, module assignment, Admin navigation, compatibility and verification.
  - [Settings library](../crates/libs/rustok-settings/docs/README.md) and [implementation plan](../crates/libs/rustok-settings/docs/implementation-plan.md) — shared schema validation, normalization and owner integration.
  - [Root Tenant and native module grants ADR](../DECISIONS/2026-12-25-root-tenant-module-grants.md) — installation identity, current Root authority and tenant-scoped optional native module grants.
  - [Settings in embedded and independent execution](./architecture/settings.md#embedded-and-independent-execution) — storage ownership, local and gRPC calls, cache freshness and transaction boundaries.
- [ADR: Checkout operation invariants are owned by typed Rust](../DECISIONS/2026-10-07-checkout-operation-invariants-owned-by-rust.md) — the checkout journal state machine, the compensation parking decision, and the cross-aggregate tenant checks live in typed Rust; the database keeps declarative schema shape only, and the behavioral triggers are removed.
- [ADR: Platform and module settings architecture](../DECISIONS/2026-09-22-platform-module-settings-architecture.md) — owner-specific settings with normalized schema-bound documents, safe disable/re-enable/update semantics, real N/N+1 guards, optional-integration decisions, Fluent presentation metadata, and secret handles.
- [ADR: Canonical FBA owner ports and deployment](../DECISIONS/2026-11-11-canonical-fba-owner-ports.md) — one native owner layout, independent deployment and attached-value ownership.
- [ADR: Canonical native module source layout](../DECISIONS/2026-09-18-canonical-native-module-source-layout.md) — one responsibility-oriented physical vocabulary for native modules, with `rustok-blog` as the first strict reference implementation.
- [ADR: Executable native module scaffolding](../DECISIONS/2026-11-26-executable-native-module-scaffolding.md) — generated owner operations, platform bindings and executable evidence selected by capability.
- [ADR for Region storage and Cart tax policy](../DECISIONS/2026-11-04-region-storage-and-cart-tax-policy.md) — private Region mappings and a typed policy read in Cart's native database transaction.
- [ADR: Typed module command-context evidence](../DECISIONS/2026-08-22-module-command-context-evidence.md) — one UUID-backed command identity preserved by lifecycle, tenant/platform registry-staging and platform-composition receipts, and events.
- [ADR: Static module lifecycle revision aggregate](../DECISIONS/2026-08-20-static-module-lifecycle-revision.md) — one durable revision and execution claim for static enablement, settings, and lifecycle recovery.
- [ADR: Shared retention policy](../DECISIONS/2026-08-15-shared-retention-policy.md) — closed owner lifecycle, deadline, and legal-hold vocabulary for retained evidence.
- [ADR: Durable module node reconciliation ledger](../DECISIONS/2026-08-14-module-node-reconciliation-ledger.md) — owner-selected dynamic artifact/sandbox assignments, durable node observations, and fail-closed convergence.
- [ADR: Module release rollback safety](../DECISIONS/2026-08-06-module-release-rollback-safety.md) — canonical artifact planes, complete static role bundles, dynamic installation recovery, safe automatic deployment recovery, and controlled data handling.
- [ADR: Platform-owned OCI registry transport boundary](../DECISIONS/2026-08-06-oci-registry-transport-boundary.md) — client-enforced OCI egress policy for module publication and admission.
- [ADR: Translation control plane and owner-owned localized data](../DECISIONS/2026-07-26-translation-control-plane-boundary.md)
- [ADR: Shared owner-operation receipt ledger](../DECISIONS/2026-08-03-owner-operation-receipts.md)
- [ADR: Richtext capability boundary and single-document contract](../DECISIONS/2026-07-22-richtext-capability-boundary.md)
- [ADR: Artifact security state boundary](../DECISIONS/2026-07-22-artifact-security-state-boundary.md)
- [ADR: Channel binding policy boundary](../DECISIONS/2026-07-22-channel-binding-policy-boundary.md)
- [ADR: Effective module policy decision](../DECISIONS/2026-07-22-effective-module-policy-decision.md)
- [ADR: Static promotion review boundary](../DECISIONS/2026-07-22-static-promotion-review-boundary.md)
- [ADR: Durable artifact-data snapshot and guarded restore](../DECISIONS/2026-07-22-artifact-data-snapshot-restore.md)
- [ADR for AI bindings to Blog, Product and Media](../DECISIONS/2026-12-12-ai-owner-bindings.md)
- [ADR: Optional AI Order status binding](../DECISIONS/2026-12-12-ai-order-status-binding.md)
- [ADR: Dedicated Athanor build](../DECISIONS/2026-12-12-standalone-athanor-build.md)
- [ADR: Repository connector module with GitHub as the first provider](../DECISIONS/2026-07-18-repository-connector-module-github-first.md)
- [ADR: Direct object-store runtime and owner-local lifecycle](../DECISIONS/2026-07-22-direct-object-store-runtime-owner-local-lifecycle.md) — canonical object keys with a portable `<instance-root>/storage` Local mapping or an external S3-compatible provider
- [ADR: Event MessagePack wire format](../DECISIONS/2026-07-23-event-messagepack-wire-format.md)
- [ADR: Iggy bundled single-node deployment](../DECISIONS/2026-07-23-iggy-bundled-single-node-deployment.md)
- [ADR: Global event delivery profiles](../DECISIONS/2026-07-23-global-event-delivery-profiles.md)
- [ADR: Independent Iggy publication and module delivery](../DECISIONS/2026-12-03-independent-iggy-event-delivery.md)
- [ADR: Separate Outbox and Iggy delivery profiles](../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md)
- [ADR: User-registration event PII boundary](../DECISIONS/2026-07-23-user-registration-event-pii.md)

- [`rustok-installer` contract and implementation plan](../crates/utils/rustok-installer/docs/README.md) — installer ownership, operator-selected portable instance root, browser-safe contract surface, native seed-runtime boundary, monolith/distributed topology contract and CLI/HTTP adapter boundaries

- [Platform Diagram](./architecture/diagram.md)
- [Backend Module Guides](./backend/README.md) - target backend module architecture, implementation and verification for `rustok-runtime`, `rustok-web`, `rustok-fba` and `rustok-cli-core`
- [Database](./architecture/database.md) — live DB/i18n storage contract: `base + translations + optional bodies`, `VARCHAR(32)` locale storage, `tenant_locales` policy layer, `flex` standalone schema translations, shared attached localized Flex values, live donor paths for `user`, `product`, `order`, and `topic`, and the generic Index JSONB migration foundation
- [`rustok-index` documentation](../crates/modules/rustok-index/docs/README.md) — structured catalog reads, optional materialized storage and recovery
- [ADR: Index PostgreSQL storage model](../DECISIONS/2026-07-24-index-storage-layout.md) — evidence-backed JSONB entity envelope, independent links, source-version rules, and migration/rollback strategy
- [ADR: Distribution Index owner read contracts](../DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md) — owner-defined PostgreSQL read projections composed by Distribution
- [ADR for Query Graph inside Index](../DECISIONS/2026-12-03-index-query-graph.md) and [delivery plan](../crates/modules/rustok-index/docs/implementation-plan.md#query-graph-delivery) — one logical plan, Direct catalog reads, live SQL joins, bounded federation and [read, write and recovery metrics](../crates/modules/rustok-index/docs/implementation-plan.md#acceptance-metrics)
- [Independent Index supplier](../crates/modules/rustok-index/docs/implementation-plan.md#public-index-and-query-graph-contracts) — scope of native source publication and the pending M9.6 consumer test.
- [Catalog Search migration](../crates/modules/rustok-search/docs/implementation-plan.md#catalog-search-without-retired-index-tables) — remove dependencies on retired Index tables and verify ranked facets on a clean database
- [Hybrid Installer ADR](../DECISIONS/2026-04-26-hybrid-installer-architecture.md) — installer-core/CLI/web wizard layering, PostgreSQL production policy, explicit separation of build composition, schema composition and tenant enablement
- [Axum Runtime and Operations CLI Boundary](../DECISIONS/2026-07-02-axum-runtime-and-ops-cli-boundary.md)
- [ADR: Installer Topology Composition Identity](../DECISIONS/2026-07-12-installer-topology-composition-identity.md) — operator-selected portable instance placement, trusted distribution identity, installer topology ownership, and one role-bundle deployment request without per-role release heads
- [Backup owner backend](../crates/modules/rustok-backup/README.md) — required Core owner and independent recovery journal; authenticated connected controls remain open.
- [ADR: Core Backup and offline restore](../DECISIONS/2026-12-26-core-backup-and-offline-restore.md) — independent archive CLI and shared library, required Backup control plane, module-level portable forward restore, CLI/Admin parity and separately admitted cutover; implementation in progress.
- [ADR: Explicit partial backup restore](../DECISIONS/2026-12-26-explicit-partial-backup-restore.md) — named optional-owner exceptions, retained data and independent serving gates; implementation in progress.
- [ADR: Restored journal migration phase](../DECISIONS/2026-12-26-restored-journal-migration-phase.md) — separate isolated recovery execution with preserved excluded history, exact pending target steps and unchanged ordinary prefix mode; in progress.
- [ADR: Axum Runtime and Platform CLI Boundary](../DECISIONS/2026-07-02-axum-runtime-and-ops-cli-boundary.md) — pure Axum server binary without maintenance CLI code, separate `rustok-cli`, module-local `cli/` adapters and generated registries for distribution-aware builds
- [ADR: Lifecycle Hook Phases/Retry Contract](../DECISIONS/2026-05-22-module-lifecycle-hook-phases-and-retry-contract.md) — `validated/running/committed/failed`, explicit `pre/post` hooks and retryable post-hook failures without partial rollback
- [ADR: Neutral Sandbox Foundation](../DECISIONS/2026-07-11-neutral-sandbox-foundation.md) — one sandbox contract for Alloy-authored Rhai, WebAssembly module artifacts and future sidecars
- [ADR: Exact Sandbox Artifact Installation Identity](../DECISIONS/2026-07-17-sandbox-artifact-installation-identity.md) — exact owner-selected identity for dynamic artifact capability scope resolution
- [ADR: Product Storage Integrity and Request Trust](../DECISIONS/2026-07-11-product-storage-integrity-and-request-trust.md) — PostgreSQL product storage, tenant-composite integrity, canonical primary category and request-bound product writes
- [ADR: Unified Variant Axis Architecture](../DECISIONS/2026-09-18-unified-variant-axis-architecture.md) — single canonical attribute ontology, variant axis as contextual role, category-bound axis policy, product-level axis configuration, database-enforced combination identity, atomic axis mutation, and zero-legacy cutover of the option subsystem
- [ADR: Shared API Contract Ownership](../DECISIONS/2026-07-01-port-contract-ownership-and-runtime-feature-boundary.md) — `Port*`, permission and locale contracts in `rustok-api`, one-way graph `rustok-core -> rustok-api` and owner-owned outbox adapter
- [ADR: canonical platform money kernel](../DECISIONS/2026-10-07-canonical-money-owner.md) — storage-free `rustok-money` implementation reexported by `rustok-core::money` for native consumers.
- [ADR: Media and Search Extraction Boundaries](../DECISIONS/2026-07-16-media-search-extraction-boundaries.md) — proposed whole-module remote pilots; existing adapters do not establish complete isolated deployment, and search connectors remain inside `rustok-search`
- [Channels](./architecture/channels.md)
- [DataLoader](./architecture/dataloader.md)
- [Event Flow Contract](./architecture/event-flow-contract.md) — Canonical Events delivery boundary, alternative Outbox/Iggy backends, host composition and remaining build isolation.
- [Event delivery operator guide](../apps/server/docs/event-transport.md) — admin settings, broker modes, restart and retention.
- [Matryoshka / Composition Model](./architecture/matryoshka.md)
- [Performance Baseline](./architecture/performance-baseline.md)

## Examples and Smoke Scenarios

- [Executable Examples Catalog](./examples/README.md)

## Guides and Standards

- [Quick Start](./guides/quickstart.md)
- [Starter Blueprints & Demo Data](./guides/starter-blueprints.md)
- [Multilingual Demo & Architecture](./guides/multilingual-demo.md)
- [Testing](./guides/testing.md)
- [Observability Quick Start](./guides/observability-quickstart.md)
- [Runtime Guardrails](./guides/runtime-guardrails.md)
- [Safe Database Migrations and Squashing Guide](./guides/safe-database-migrations-and-squashing.md)
- [Release-bound migration consolidation](../DECISIONS/2026-11-03-migration-consolidation.md) — stable history protection, PostgreSQL schema/data comparison and implementation gates
- [Shared migration safety assessment](../DECISIONS/2026-11-05-migration-safety-assessment.md) — canonical additive/maintenance/unknown facts used by schema summaries and module preflight; native phase authorization and consolidation admission remain separate gates
- [Bounded migration execution](../DECISIONS/2026-11-05-bounded-migration-execution.md) — exact contiguous phases through the shared runner and CLI, with journal-boundary validation and restart; production owner authorization remains pending
- [Alloy Runtime Hardening Contract](../crates/modules/alloy/contracts/alloy-runtime-contract.json)
- [ADR: Control-plane Lifecycle and Migration Ordering Contracts](../DECISIONS/2026-05-18-control-plane-lifecycle-and-migration-contracts.md)
- [Input Validation](./guides/input-validation.md)
- [Error Handling](./guides/error-handling.md)
- [Security Audit](./guides/security-audit.md)
- [Logging](./standards/logging.md)
- [Errors](./standards/errors.md)
- [Security](./standards/security.md)
- [Coding Standards](./standards/coding.md)
- [Domain Logic, Invariant Integrity, and Anti-Slop Patterns](./standards/logic-hygiene-patterns.md)
- [RusToK Doctor](../crates/utils/rustok-doctor/README.md) — complementary RusToK-specific hygiene diagnostics, not a replacement for the Rust analysis ecosystem, with a separate [proposal for module boundary checks](../crates/utils/rustok-doctor/docs/implementation-plan.md#proposed-module-boundary-diagnostics).
- [Engineering standards navigation](./standards/patterns-vs-antipatterns.md)
- [Continuous Code Review & Slop Remediation (ACRE)](./CONTINUOUS_CODE_REVIEW.md)
- [Continuous Review Progress Ledger (Full-Stack / By-Module)](./standards/continuous-review-ledger.md)
- [Cross-Cutting Architectural Review Ledger (Horizontal / CodeGraph)](./standards/cross-cutting-review-ledger.md)
- [Architecture & Documentation Governance Ledger (DAR)](./standards/docs-governance-ledger.md)

## Platform Verification

- [Workspace CLI Tool `xtask`](../xtask/README.md)
- [Native Module Scaffolding Plan](../xtask/docs/implementation-plan.md) — [public contract migration](../xtask/docs/implementation-plan.md#public-contract-migration), [FBA delivery order](./research/fluid-backend-architecture-unified-plan.md#native-scaffolding-and-public-contracts) and generated module verification.
- [Standalone Athanor operator guide](../crates/modules/rustok-ai-athanor/README.md)
- [Main Verification README](./verification/README.md)
- [Migration Source Diagnostics](../scripts/dev/safe-migration-squash.mjs) — partial syntax coverage, see the consolidation guide for verification limits
- [Cross-platform OpenAPI/GraphQL Reference Artifacts Export](../scripts/verify/export-reference-artifacts.mjs)
- [OpenAPI/GraphQL Reference Artifacts Verification](../scripts/verify/verify-reference-artifacts.mjs)
- [Flex Multilingual Contract Verification](../scripts/verify/verify-flex-multilingual-contract.mjs)
- [Flex Standalone Contract Guardrails Verification](../scripts/verify/verify-flex-standalone-contract.mjs)
- [Consolidated Cyclic Verification Plan](./verification/PLATFORM_VERIFICATION_PLAN.md) - resumable Core-modules-first pre-release sweep with a resettable cycle cursor and local implementation-plan handoffs; `rustok-core` is tracked separately as a foundation crate.
- [Foundation Layer Verification](./verification/platform-foundation-verification-plan.md)
- [API Surfaces Verification](./verification/platform-api-surfaces-verification-plan.md) — [operation parity rules](./backend/module-backend-verification.md#api-parity-and-cross-transport-tests), [delivery sequence](./roadmaps/platform-delivery.md#api-delivery-sequence), [Blog pilot](../crates/modules/rustok-blog/docs/testing.md#rest-and-graphql-comparison) and [generated cases](../xtask/docs/implementation-plan.md#operation-parity-in-generated-modules).
- [Frontend Surfaces Verification](./verification/platform-frontend-surfaces-verification-plan.md)
- [Core Integrity Verification](./verification/platform-core-integrity-verification-plan.md)
- [Quality and Operations Verification](./verification/platform-quality-operations-verification-plan.md)
- [Remediation Verification Gatekeeper (verify-remediation-gate)](../scripts/verify/verify-remediation-gate.py)

## AI, Research and Templates

- [AI Context](./AI_CONTEXT.md)
- [AI Session Template](./ai/SESSION_TEMPLATE.md)
- [Known Pitfalls](./ai/KNOWN_PITFALLS.md)
- [Continuous Code Review Protocol](./CONTINUOUS_CODE_REVIEW.md)
- [MCP Reference Index](./references/mcp/README.md)
- [DevMesh: AI-Native Collaborative Network](./research/devmesh-concept.md) — proposed community, participant, work, provenance, settlement, and resource-commons architecture
- [Digital distribution strategy](./research/digital-distribution-plan.md) — from a paid Digital Keys pilot to a supplier network, with an optional [token payments pilot](./research/token-payments-plan.md)
- [RusTok vs Medusa Architecture Comparison](./research/medusa-vs-rustok-architecture.md)
- [Fluid Frontend Architecture for RusTok](./research/fluid-frontend-architecture.md)
- [Fluid Backend Architecture for RusTok](./research/fluid-backend-architecture.md)
- [Flutter Application Architecture for RusTok](./research/flutter.md)
- [FFA for Flutter: Platform Mobile Architecture Article](./research/flutter-ffa-architecture-article.md)
- [Unified Fluid Backend Architecture Implementation Plan](./research/fluid-backend-architecture-unified-plan.md) — active embedded-first production focus, then evidence-gated remote profiles
- [FFA UI Refactoring Plan and Dioxus Preparation](./research/dioxus-ffa-ui-migration-plan.md)
- [FFA/Dioxus Pilot Connectivity Map (Phase A)](./research/dioxus-ffa-pilot-connectivity-map.md)
- [FFA UI Migration Parity Checklist](./verification/ffa-ui-parity-checklist.md)

## Application Documentation

- [Server Documentation](../apps/server/docs/README.md)
- [Server Runbook: Retry/Compensation Lifecycle Hook Failures](../apps/server/docs/module-lifecycle-retry-compensation-runbook.md)
- [Admin Documentation](../apps/admin/docs/README.md)
- [Storefront Documentation](../apps/storefront/docs/README.md)
- [Digiseller Supplier API adapter](../apps/digiseller/README.md)
- [Next Admin Documentation](../apps/next-admin/docs/README.md)
- [Next Frontend Documentation](../apps/next-frontend/docs/README.md)
- [Flutter Admin Mobile Documentation](../rustok_mobile/apps/rustok_admin_mobile/README.md)
- [Flutter Frontend Mobile Documentation](../rustok_mobile/apps/rustok_frontend_mobile/README.md)

## Crate Documentation

- For platform modules: `crates/modules/rustok-*` per the
  [module and application registry](./modules/registry.md).
- For foundation/shared libraries see `crates/modules/rustok-*`
  and the corresponding `README.md`.
- For infrastructure/capability crates see `crates/modules/*`
  and `docs/modules/crates-registry.md`.
- For UI libraries use `crates/ui/rustok-ui` (`leptos`, `dioxus`),
  `crates/ui/leptos-ui-routing`,
  `crates/ui/rustok-ui-*`, `crates/ui/rustok-graphql`, `crates/ui/rustok-grid`,
  and `crates/ui/fly`; Auth client lifecycle
  is owned by `crates/modules/rustok-auth/ui` and `crates/ui/rustok-ui-auth`.
- Every crate must have an up-to-date `README.md`,
  and `docs/` if needed.

## Keeping Documentation Up to Date

- All documentation is written in English.
- `README.ru.md` is the only file allowed in Russian (localized translation of the main README).
- One file — one language.
- Do not create a new document if a suitable one already exists:
  extend the current one.
- When changing architecture, API, tenancy, routing, observability
  or the module system, update both local component docs
  and central documents in `docs/`.
- Any new schema undergoes an i18n audit;
  localized display fields live in `*_translations`.
- Read-side locale matching uses shared normalization
  (`requested -> tenant default -> first available`).
- Module-owned admin UI stores selection state in URL
  with typed `snake_case` query keys.

## Architecture Decisions

- [ADR Index](../DECISIONS/README.md)

- [Security: RUSTSEC-2026-0045 Remediation Note](./security/aws-lc-rustsec-2026-0045.md)
- [Security: RUSTSEC-2026-0098 / 0099 / 0104 Remediation Note](./security/rustls-webpki-rustsec-2026-0099-0104.md)
- [Security: RUSTSEC-2023-0071 Remediation Note](./security/rsa-rustsec-2023-0071.md)

Inventory quantity-writer continuation (2026-11-01, source only):
[owner contract](../crates/modules/rustok-inventory/CRATE_API.md#canonical-quantity-writes-2026-11-01-source-continuation),
[decision](../DECISIONS/2026-03-25-commerce-module-split-product-pricing-inventory.md#quantity-writer-consolidation-2026-11-01),
[source packet](../crates/modules/rustok-inventory/contracts/evidence/quantity-writes-source.json),
[verification limits](verification/README.md#inventory-quantity-writer-prerequisite-2026-11-01-source-only).
33 Rust/10 Node new definitions uncompiled/unrun; not Inventory Index/step-8/client-readiness evidence.

Inventory source-history continuation: [owner plan](../crates/modules/rustok-inventory/docs/implementation-plan.md#inventory-source-history-continuation-2026-11-01-uncompiled)
and [source evidence](../crates/modules/rustok-inventory/contracts/evidence/source-history-source.json)
cover explicit paged current-state baseline, revisions and retained deletes through actual owner
writers. 18 Rust/8 Node definitions remain uncompiled/unrun; canonical versioned delivery,
selected Distribution/generic source/event/worker and Index/step-8 readiness remain pending.

Inventory canonical source delivery (2026-11-02):
[contract](../crates/modules/rustok-inventory/CRATE_API.md#inventory-source-canonical-delivery-2026-11-02-source-continuation),
[plan](../crates/modules/rustok-inventory/docs/implementation-plan.md#source-canonical-delivery-continuation-2026-11-02-uncompiled),
[evidence](../crates/modules/rustok-inventory/contracts/evidence/source-delivery-source.json).
Canonical producers and required-module relay refusal are source-wired; 26 new Rust/10 Node
definitions remain unrun. Selected current-authority source/durable replay/Index and full
operator-client recovery remain pending; no runtime/live-baseline/Product step-8 promotion.
