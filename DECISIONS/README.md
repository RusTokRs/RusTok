# Architecture Decisions (ADR)

Significant architectural choices are recorded as ADRs. Historical ADR bodies are
preserved as engineering history; this registry is the canonical source for the
**current decision status**, implementation status, and supersession relation.

## Status model

Decision status describes the architectural decision:

- `Proposed` — under review and not yet authoritative;
- `Accepted` — authoritative target architecture;
- `Superseded` — historical decision replaced by a newer ADR;
- `Rejected` — considered but not adopted.

Implementation status is tracked separately:

- `Not started`;
- `In progress`;
- `Implemented`;
- `Not applicable` for decisions without an implementation lifecycle;
- `Not tracked` only for historical ADRs created before this governance contract.

Acceptance does not imply implementation. An implementation plan cannot promote a
proposal or redefine an accepted decision.

## Supersession policy

Do not rewrite an old ADR to make architectural history appear cleaner. When a
decision changes materially:

1. create or accept the replacement ADR;
2. set the old registry row to `Superseded`;
3. link the replacement in the `Relations` column and in the new ADR metadata;
4. update current architecture/component documentation to point at the active decision.

Small editorial fixes that do not change the decision are allowed, but they must
not silently change ownership, invariants, or the accepted architecture.

## How to add an ADR

1. Read `AGENTS.md`, `docs/index.md`, affected owner docs, and active related ADRs.
2. Copy [`template.md`](./template.md).
3. Name the file `YYYY-MM-DD-short-title.md` following the naming contract.
4. Separate decision status from implementation status.
5. Add the ADR to this registry in the same change.
6. Run `npm run verify:adrs`.
7. Update local/central architecture docs when the accepted boundary changes.

Non-ADR plans and research documents do not belong in this registry.

## Index

| ADR | Title | Decision status | Implementation status | Relations |
| --- | --- | --- | --- | --- |
| [2026-12-05](./2026-12-05-brand-logo-media-retention.md) | Durable Media retention for Brand logos | Proposed | Not started | Extends [Product image Media reference retention](./2026-10-17-product-image-media-reference-retention.md) and [Owner-local operations](./2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md) |
| [2026-12-04](./2026-12-04-forum-create-window-admission.md) | Forum create-window admission | Accepted | In progress | Partially supersedes [Posting-policy window enforcement](./2026-11-27-forum-posting-policy-window-enforcement.md) |
| [2026-12-04](./2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md) | Owner-Local Operations and Justified Derived Infrastructure | Accepted | Implemented | Extends [Durable Comment Revision Authority](./2026-12-04-comment-revision-authority.md) and [Separate Outbox and Iggy delivery profiles](./2026-12-03-separate-outbox-and-iggy-profiles.md) |
| [2026-12-04](./2026-12-04-comment-revision-authority.md) | Durable Comment Revision Authority | Accepted | In progress | Supersedes [Comments-to-Blog Monotonic Snapshot Cursor](./2026-09-22-comments-blog-monotonic-snapshot-cursor.md) |
| [2026-12-03](./2026-12-03-tenant-parent-cascade-lock-admission.md) | Tenant Parent Cascade and Cross-Owner Lock Admission | Accepted | In progress | Extends [Tenant admission fence for auth identity and session credential issuance](./2026-11-28-auth-session-tenant-admission.md), [Registry Trigger & Durable Generation Authority](./2026-12-02-registry-trigger-durable-generation-authority.md) and [Durable RBAC static role grant revision](./2026-11-27-rbac-role-grant-revision.md) |
| [2026-12-03](./2026-12-03-separate-outbox-and-iggy-profiles.md) | Separate Outbox and Iggy delivery profiles | Accepted | In progress | Extends [Acknowledged local root-event delivery](./2026-11-18-acknowledged-root-event-delivery.md) |
| [2026-12-03](./2026-12-03-index-query-graph.md) | Query Graph execution inside rustok-index | Proposed | Not started | Extends [Index Engine](./2026-07-23-index-engine-rewrite.md) and [Distribution owner reads](./2026-11-08-distribution-index-owner-read-contracts.md) |
| [2026-12-03](./2026-12-03-independent-iggy-event-delivery.md) | Independent Iggy publication and module delivery | Accepted | In progress | Extends [Global event delivery profiles](./2026-07-23-global-event-delivery-profiles.md) and [Acknowledged local root-event delivery](./2026-11-18-acknowledged-root-event-delivery.md) |
| [2026-12-02](./2026-12-02-registry-trigger-durable-generation-authority.md) | Registry Trigger & Durable Generation Authority | Accepted | In progress | Extends [Execution-bound host capability authority](./2026-11-27-artifact-execution-capability-lease.md); coordinates with [Durable RBAC static role grant revision](./2026-11-27-rbac-role-grant-revision.md) |
| [2026-12-01](./2026-12-01-runtime-bootstrap-single-generation.md) | Single-generation runtime bootstrap | Accepted | In progress | — |
| [2026-12-01](./2026-12-01-rate-limit-counter-retention.md) | Rate-limit counter retention | Accepted | In progress | Extends [Request trust](./2026-04-03-request-trust-and-tenant-hardening.md) |
| [2026-12-01](./2026-12-01-managed-http-transport.md) | Managed HTTP transport lifecycle | Accepted | In progress | — |
| [2026-11-28](./2026-11-28-auth-session-tenant-admission.md) | Tenant admission fence for auth identity and session credential issuance | Accepted | Implemented | Extends [Proof-bound direct session refresh recovery](./2026-11-26-session-refresh-retry-proof.md), [OAuth browser authorization CSRF boundary](./2026-11-25-oauth-browser-authorization-csrf.md), and [Invite static module policy binding](./2026-11-27-auth-invite-module-policy-binding.md) |
| [2026-11-27](./2026-11-27-rbac-role-grant-revision.md) | Durable RBAC static role grant revision | Accepted | In progress | Extends [Membership revision](./2026-11-27-rbac-membership-revision.md) |
| [2026-11-27](./2026-11-27-rbac-membership-revision.md) | Durable RBAC membership revision | Accepted | In progress | Extends [RBAC source of truth](./2026-02-26-rbac-relation-source-of-truth-cutover.md) |
| [2026-11-27](./2026-11-27-forum-posting-policy-window-enforcement.md) | Forum enforces configured posting-policy window rules in create transactions | Accepted | In progress | Extends [Posting rate limits](./2026-10-09-forum-posting-rate-limits.md) |
| [2026-11-27](./2026-11-27-forum-closed-topic-visibility.md) | Forum closed-topic visibility and lifecycle semantics | Accepted | Implemented | — |
| [2026-11-27](./2026-11-27-auth-invite-module-policy-binding.md) | Invite static module policy binding | Accepted | In progress | Extends [Effective module policy](./2026-07-22-effective-module-policy-decision.md) |
| [2026-11-27](./2026-11-27-artifact-execution-capability-lease.md) | Execution-bound host capability authority | Accepted | In progress | Extends [Deployment readiness authority](./2026-11-27-artifact-deployment-readiness-authority.md) |
| [2026-11-27](./2026-11-27-artifact-deployment-readiness-authority.md) | Deployment readiness is independent of tenant serving policy | Accepted | In progress | Extends [Node reconciliation ledger](./2026-08-14-module-node-reconciliation-ledger.md) and [Effective module policy](./2026-07-22-effective-module-policy-decision.md); supersedes their implicit shared revision identity |
| [2026-11-26](./2026-11-26-ui-grid-sort-and-locale-contract.md) | Admin data-grid contract: honest sorting, one locale, no inline styles | Accepted | Implemented | Extends [Fly SSR control contract](./2026-11-11-fly-ssr-control-contract-and-route-view-state.md) for the canvas stylesheet and host CSP |
| [2026-11-26](./2026-11-26-session-refresh-retry-proof.md) | Proof-bound direct session refresh recovery | Accepted | In progress | Supersedes [Direct session refresh history](./2026-11-25-session-refresh-history.md) |
| [2026-11-26](./2026-11-26-forum-transactional-settings-capability.md) | Forum configured policy requires transactional settings for writes | Accepted | In progress | Partially supersedes missing-reader fallback in [Vote policy settings](./2026-10-09-forum-vote-policy-settings.md) and [Delete policy admission](./2026-11-26-forum-delete-policy-admission.md) |
| [2026-11-26](./2026-11-26-forum-topic-restore-solution-replay.md) | Forum topic restoration may replay its archived solution snapshot | Accepted | In progress | Extends [Reply restore parent admission](./2026-11-26-forum-reply-restore-parent-admission.md) |
| [2026-11-26](./2026-11-26-forum-reply-restore-parent-admission.md) | Forum reply restoration requires a non-archived parent | Accepted | In progress | — |
| [2026-11-26](./2026-11-26-forum-delete-policy-admission.md) | Forum deletion revalidates tenant policy under the write fence | Accepted | In progress | Partially supersedes preflight-only ordering in [Author self-service and deletion](./2026-10-09-forum-author-self-service-and-deletion.md); missing-reader fallback superseded by [Transactional settings capability](./2026-11-26-forum-transactional-settings-capability.md) |
| [2026-11-26](./2026-11-26-executable-native-module-scaffolding.md) | Executable native module scaffolding | Accepted | In progress | Extends [native module layout](./2026-09-18-canonical-native-module-source-layout.md) and [native module reference contract](./2026-09-18-canonical-native-module-reference-contract.md) |
| [2026-11-26](./2026-11-26-auth-recovery-revision.md) | Monotonic account recovery revision | Accepted | In progress | Extends [Canonical JWT claims](./2026-11-25-jwt-canonical-claims.md) |
| [2026-11-25](./2026-11-25-taxonomy-native-composition.md) | Compose native Product and Groups Taxonomy adapters in Distribution | Accepted | In progress | Extends [Canonical FBA owner ports](./2026-11-11-canonical-fba-owner-ports.md); supersedes [Groups Taxonomy integration](./2026-11-12-groups-taxonomy-port-architecture.md) and the Taxonomy adapter placement and runtime dependency from [Inventory and Taxonomy decoupling](./2026-11-11-inventory-taxonomy-sovereignty-and-product-decoupling.md) |
| [2026-11-25](./2026-11-25-session-refresh-history.md) | Direct session refresh history | Superseded | In progress | Superseded by [Proof-bound direct session refresh recovery](./2026-11-26-session-refresh-retry-proof.md) |
| [2026-11-25](./2026-11-25-rs256-only-jwt.md) | RS256-only JWT architecture | Accepted | In progress | Supersedes [Canonical JWT algorithm metadata](./2026-11-25-jwt-canonical-algorithm-metadata.md) for algorithm selection and migration |
| [2026-11-25](./2026-11-25-oauth-browser-authorization-csrf.md) | OAuth browser authorization CSRF boundary | Accepted | Implemented | Extends [OAuth Access-Token Revocation Fence](./2026-11-01-oauth-access-token-revocation-fence.md) |
| [2026-11-25](./2026-11-25-jwt-rolling-admission.md) | JWT rolling replica admission | Accepted | In progress | Extends [JWT cluster lease barrier](./2026-11-25-jwt-cluster-lease.md) |
| [2026-11-25](./2026-11-25-jwt-rollback-witness.md) | JWT authority rollback witness | Accepted | In progress | Extends [Independent JWT authority](./2026-11-25-jwt-independent-authority.md) |
| [2026-11-25](./2026-11-25-jwt-purpose-keyrings.md) | JWT purpose keyrings and cryptographic separation | Accepted | In progress | Extends and supersedes shared-key scope of [JWT keyring](./2026-11-25-jwt-keyring.md) |
| [2026-11-25](./2026-11-25-jwt-prepared-keyring.md) | Immutable prepared JWT keyring snapshots | Accepted | In progress | Extends [JWT purpose keyrings](./2026-11-25-jwt-purpose-keyrings.md) |
| [2026-11-25](./2026-11-25-jwt-mandatory-key-identity.md) | Mandatory JWT key identity | Accepted | In progress | Partially supersedes [JWT keyring](./2026-11-25-jwt-keyring.md), [JWT purpose keyrings](./2026-11-25-jwt-purpose-keyrings.md), [JWT generation fence](./2026-11-25-jwt-generation-fence.md), [JWT rolling admission](./2026-11-25-jwt-rolling-admission.md), [JWT emergency revocation](./2026-11-25-jwt-emergency-revocation.md) and [canonical JWT algorithm metadata](./2026-11-25-jwt-canonical-algorithm-metadata.md) |
| [2026-11-25](./2026-11-25-jwt-keyring.md) | JWT keyring and controlled verification retirement | Accepted | In progress | Extends Auth lifecycle invalidation |
| [2026-11-25](./2026-11-25-jwt-independent-authority.md) | Independent JWT authority | Accepted | In progress | Extends [JWT clock discontinuity protection](./2026-11-25-jwt-clock-discontinuity.md) |
| [2026-11-25](./2026-11-25-jwt-hot-rotation.md) | Process-local JWT keyring publication | Accepted | In progress | Extends [Immutable prepared JWT keyring snapshots](./2026-11-25-jwt-prepared-keyring.md) |
| [2026-11-25](./2026-11-25-jwt-generation-fence.md) | Durable JWT generation fence | Accepted | In progress | Extends [Process-local JWT keyring publication](./2026-11-25-jwt-hot-rotation.md) |
| [2026-11-25](./2026-11-25-jwt-emergency-revocation.md) | JWT emergency key revocation | Accepted | In progress | Extends [JWT rolling replica admission](./2026-11-25-jwt-rolling-admission.md) |
| [2026-11-25](./2026-11-25-jwt-cluster-lease.md) | JWT cluster lease barrier | Accepted | In progress | Extends [Durable JWT generation fence](./2026-11-25-jwt-generation-fence.md) |
| [2026-11-25](./2026-11-25-jwt-clock-discontinuity.md) | JWT clock discontinuity protection | Accepted | In progress | Extends [JWT cluster lease barrier](./2026-11-25-jwt-cluster-lease.md) and [emergency revocation](./2026-11-25-jwt-emergency-revocation.md) |
| [2026-11-25](./2026-11-25-jwt-canonical-keyring-document.md) | Canonical JWT keyring document | Accepted | In progress | Extends [JWT hot rotation](./2026-11-25-jwt-hot-rotation.md), [durable JWT generation fence](./2026-11-25-jwt-generation-fence.md) and [canonical JWT claims](./2026-11-25-jwt-canonical-claims.md) |
| [2026-11-25](./2026-11-25-jwt-canonical-claims.md) | Canonical JWT claims | Accepted | In progress | Extends [Mandatory JWT key identity](./2026-11-25-jwt-mandatory-key-identity.md) |
| [2026-11-25](./2026-11-25-jwt-canonical-algorithm-metadata.md) | Canonical JWT algorithm metadata | Superseded | In progress | Superseded by [RS256-only JWT architecture](./2026-11-25-rs256-only-jwt.md); supersedes [JWT algorithm migration](./2026-11-25-jwt-algorithm-migration.md) |
| [2026-11-25](./2026-11-25-jwt-algorithm-migration.md) | JWT algorithm migration | Superseded | In progress | Superseded by [Canonical JWT algorithm metadata](./2026-11-25-jwt-canonical-algorithm-metadata.md) |
| [2026-11-25](./2026-11-25-fly-theme-token-reference-and-inline-rendering.md) | Fly theme-token reference and inline-rendering contract | Accepted | In progress | Partially supersedes the rename rule in [Fly token authoring and single backlog](./2026-10-14-fly-token-authoring-and-single-backlog.md) |
| [2026-11-25](./2026-11-25-dioxus-draft-recovery-and-multi-tab-reconciliation.md) | Dioxus draft recovery and conflict-safe multi-tab reconciliation | Accepted | In progress | Extends [Fly save-attempt correlation and peer-write fencing](./2026-11-24-fly-save-attempt-correlation-and-peer-write-fencing.md) and [Pages document save receipts](./2026-11-23-page-document-save-receipts.md) |
| [2026-11-25](./2026-11-25-canonical-auth-mac-proofs.md) | Canonical Auth MAC proofs | Accepted | In progress | Extends [OAuth browser authorization CSRF boundary](./2026-11-25-oauth-browser-authorization-csrf.md) |
| [2026-11-24](./2026-11-24-page-create-and-lifecycle-operation-receipts.md) | Pages create and lifecycle operation receipts | Accepted | In progress | Extends [Pages document save receipts](./2026-11-23-page-document-save-receipts.md) |
| [2026-11-24](./2026-11-24-installer-http-job-crash-quarantine.md) | Installer HTTP job crash quarantine | Accepted | In progress | Extends [Durable side-effect recovery](./2026-11-12-durable-side-effect-recovery.md) and [Module release rollback safety](./2026-08-06-module-release-rollback-safety.md) |
| [2026-11-24](./2026-11-24-fly-save-attempt-correlation-and-peer-write-fencing.md) | Fly save-attempt correlation and peer-write fencing | Accepted | In progress | Extends [Pages document save receipts](./2026-11-23-page-document-save-receipts.md) and [Fly SSR control contract](./2026-11-11-fly-ssr-control-contract-and-route-view-state.md) |
| [2026-11-23](./2026-11-23-workflow-cron-durable-scheduling-and-recovery.md) | Workflow cron durable scheduling, multi-replica claims and fail-closed recovery | Proposed | In progress | Extends [Durable side-effect recovery](./2026-11-12-durable-side-effect-recovery.md) |
| [2026-11-23](./2026-11-23-page-document-save-receipts.md) | Pages document save receipts and cross-session replay | Accepted | In progress | Extends [Page body working copies](./2026-10-09-page-body-draft-and-revision-history.md); distinct from [Shared owner-operation receipts](./2026-08-03-owner-operation-receipts.md) |
| [2026-11-18](./2026-11-18-outbox-consumer-retention-acknowledgements.md) | Outbox retention honors registered durable consumers | Accepted | In progress | Extends [Outbox runtime](./2026-03-11-queue-runtime-source-of-truth-outbox.md) and [Acknowledged local root-event delivery](./2026-11-18-acknowledged-root-event-delivery.md) |
| [2026-11-18](./2026-11-18-acknowledged-root-event-delivery.md) | Acknowledged local root-event delivery | Accepted | In progress | Extends [Sealed typed event families](./2026-07-17-sealed-typed-event-families.md) |
| [2026-11-13](./2026-11-13-standalone-admin-editor-delivery.md) | Standalone admin editor delivery | Accepted | In progress | Extends [Page Builder server preview delivery](./2026-11-12-page-builder-server-preview-delivery.md), [Fly SSR control contract and route-carried view state](./2026-11-11-fly-ssr-control-contract-and-route-view-state.md), [Fly SSR-first browser runtime](./2026-07-16-fly-ssr-first-browser-runtime.md) |
| [2026-11-13](./2026-11-13-auth-owned-client-ffa-boundary.md) | Auth-owned shared client FFA boundary | Accepted | In progress | Extends [HttpOnly session migration](./2026-09-27-leptos-httponly-session-migration.md) |
| [2026-11-12](./2026-11-12-page-builder-server-preview-delivery.md) | Page Builder server preview delivery | Accepted | Implemented | Extends [Fly SSR control contract and route-carried view state](./2026-11-11-fly-ssr-control-contract-and-route-view-state.md), [Fly SSR-first browser runtime](./2026-07-16-fly-ssr-first-browser-runtime.md) |
| [2026-11-12](./2026-11-12-module-composition-is-the-manifest.md) | Module composition is the manifest | Accepted | Implemented | Extends [Shared Platform Manifest Foundation Library](./2026-10-15-rustok-manifest-foundation-library.md) |
| [2026-11-12](./2026-11-12-mobile-admin-business-operator-boundary.md) | Mobile Admin and Storefront Separation: Dedicated Business Operator Host Without System Superadmin Settings | Accepted | Implemented | Extends [deployment-profiles-and-ui-stack.md](./2026-03-07-deployment-profiles-and-ui-stack.md), [dual-ui-strategy-next-batteries-included.md](./2026-03-17-dual-ui-strategy-next-batteries-included.md) |
| [2026-11-12](./2026-11-12-groups-taxonomy-port-architecture.md) | Groups and Taxonomy Storage Sovereignty and Group Taxonomy Port | Superseded | In progress | Superseded by [Native Taxonomy composition](./2026-11-25-taxonomy-native-composition.md) |
| [2026-11-12](./2026-11-12-forum-taxonomy-sovereignty-and-port-decoupling.md) | Forum and Taxonomy storage sovereignty and Forum port decoupling | Accepted | In progress | Extends [canonical-native-module-reference-contract.md](./2026-09-18-canonical-native-module-reference-contract.md), [inventory-taxonomy-sovereignty-and-product-decoupling.md](./2026-11-11-inventory-taxonomy-sovereignty-and-product-decoupling.md), [blog-taxonomy-sovereignty-and-port-decoupling.md](./2026-11-11-blog-taxonomy-sovereignty-and-port-decoupling.md) |
| [2026-11-12](./2026-11-12-durable-side-effect-recovery.md) | Durable operations do not retry unresolved side effects | Accepted | In progress | — |
| [2026-11-11](./2026-11-11-messenger-write-and-sync.md) | Messenger write authority and resumable delivery | Proposed | Not started | Extends [Outbox runtime](./2026-03-11-queue-runtime-source-of-truth-outbox.md), [Port ownership](./2026-07-01-port-contract-ownership-and-runtime-feature-boundary.md) |
| [2026-11-11](./2026-11-11-inventory-taxonomy-sovereignty-and-product-decoupling.md) | Inventory and Taxonomy storage sovereignty and Product port decoupling | Accepted | In progress | Extends [canonical native module reference contract](./2026-09-18-canonical-native-module-reference-contract.md), [pricing sovereignty](./2026-11-05-pricing-entity-sovereignty-and-product-decoupling.md); Taxonomy adapter placement and runtime dependency superseded by [Native Taxonomy composition](./2026-11-25-taxonomy-native-composition.md) |
| [2026-11-11](./2026-11-11-fly-ssr-control-contract-and-route-view-state.md) | Fly SSR control contract and route-carried view state | Proposed | In progress | Extends [Fly SSR-first browser runtime](./2026-07-16-fly-ssr-first-browser-runtime.md) |
| [2026-11-11](./2026-11-11-canonical-fba-transport-layout.md) | Canonical FBA transport layout | Superseded | In progress | Superseded by [owner ports and deployment](./2026-11-11-canonical-fba-owner-ports.md) |
| [2026-11-11](./2026-11-11-canonical-fba-owner-ports.md) | Canonical FBA owner ports and deployment | Accepted | In progress | Supersedes [transport layout](./2026-11-11-canonical-fba-transport-layout.md) and the attached-value authority scope of [Taxonomy/Flex ownership](./2026-08-22-taxonomy-category-flex-ownership.md) |
| [2026-11-11](./2026-11-11-blog-taxonomy-sovereignty-and-port-decoupling.md) | Blog and Taxonomy storage sovereignty and Blog port decoupling | Accepted | In progress | Extends [canonical-native-module-reference-contract.md](./2026-09-18-canonical-native-module-reference-contract.md), [inventory-taxonomy-sovereignty-and-product-decoupling.md](./2026-11-11-inventory-taxonomy-sovereignty-and-product-decoupling.md) |
| [2026-11-10](./2026-11-10-published-page-landing-transport.md) | Published pages are transported as their landing; the page body is editor state | Accepted | In progress | Extends [Page body working copies: draft revisions and body revision journal](./2026-10-09-page-body-draft-and-revision-history.md) |
| [2026-11-08](./2026-11-08-distribution-index-owner-read-contracts.md) | Distribution Index owner read contracts | Accepted | In progress | Extends [Index PostgreSQL storage model](./2026-07-24-index-storage-layout.md) |
| [2026-11-05](./2026-11-05-pricing-entity-sovereignty-and-product-decoupling.md) | Pricing storage sovereignty and Product port decoupling | Accepted | Implemented | Extends [native module reference contract](./2026-09-18-canonical-native-module-reference-contract.md), [initial commerce split](./2026-03-25-commerce-module-split-product-pricing-inventory.md) |
| [2026-11-05](./2026-11-05-migration-safety-assessment.md) | Shared migration safety assessment | Accepted | Implemented | Extends [migration consolidation](./2026-11-03-migration-consolidation.md), [release safety](./2026-08-06-module-release-rollback-safety.md) |
| [2026-11-05](./2026-11-05-bounded-migration-execution.md) | Bounded execution through the shared migration runner | Accepted | Implemented | Extends [migration consolidation](./2026-11-03-migration-consolidation.md), [release safety](./2026-08-06-module-release-rollback-safety.md) |
| [2026-11-04](./2026-11-04-region-storage-and-cart-tax-policy.md) | Region storage ownership and Cart tax policy reads | Accepted | Implemented | Extends [native module reference contract](./2026-09-18-canonical-native-module-reference-contract.md), [initial commerce split](./2026-03-25-commerce-module-split-product-pricing-inventory.md) |
| [2026-11-04](./2026-11-04-product-relations-dual-db-and-boundary-integrity.md) | Product Relations Dual-Database Support and Boundary Integrity | Accepted | Implemented | Extends [initial commerce split](./2026-03-25-commerce-module-split-product-pricing-inventory.md) |
| [2026-11-04](./2026-11-04-hybrid-brand-catalog-and-product-binding.md) | Hybrid Brand Catalog and Product Binding Architecture | Accepted | Implemented | Extends [Product catalog attributes](./2026-07-01-product-category-bound-attribute-schemas.md), [Multilingual DB storage](./2026-04-05-multilingual-db-storage-parallel-localized-records.md) |
| [2026-11-03](./2026-11-03-native-scaffold-recovery.md) | Native scaffold workspace locking and recoverable writes | Accepted | Implemented | Extends [native source layout](./2026-09-18-canonical-native-module-source-layout.md) |
| [2026-11-03](./2026-11-03-migration-consolidation.md) | Release-bound migration consolidation | Accepted | In progress | Extends [migration ordering](./2026-05-18-control-plane-lifecycle-and-migration-contracts.md), [operations boundary](./2026-07-02-axum-runtime-and-ops-cli-boundary.md), [release safety](./2026-08-06-module-release-rollback-safety.md) |
| [2026-11-02](./2026-11-02-rbac-graphql-grant-invalidation.md) | Durable invalidation for GraphQL role-grant edits | Accepted | Implemented | Extends [RBAC source of truth](./2026-02-26-rbac-relation-source-of-truth-cutover.md) |
| [2026-11-02](./2026-11-02-rbac-cache-resolution-consistency.md) | RBAC cache-resolution consistency failures | Accepted | Implemented | Extends [RBAC source of truth](./2026-02-26-rbac-relation-source-of-truth-cutover.md) |
| [2026-11-02](./2026-11-02-invalidated-rbac-request-scope.md) | Invalidated RBAC request snapshots fail closed | Accepted | Implemented | Extends [RBAC source of truth](./2026-02-26-rbac-relation-source-of-truth-cutover.md) |
| [2026-11-02](./2026-11-02-forum-remove-unwired-closing-and-digest-settings.md) | Forum removes the unwired `allow_user_topic_closing` setting and rejects digest selections it cannot deliver | Accepted | Implemented | Extends [Forum removes module settings that no runtime code reads](./2026-10-09-forum-remove-unwired-module-settings.md) |
| [2026-11-01](./2026-11-01-oauth-access-token-revocation-fence.md) | OAuth access-token revocation fence | Accepted | Implemented | — |
| [2026-10-28](./2026-10-28-forum-write-acknowledgements.md) | Forum owner-write acknowledgements do not re-read hidden content | Accepted | In progress | Extends [Forum anonymous discovery and category counts](./2026-10-15-forum-anonymous-discovery-and-category-counts.md) |
| [2026-10-28](./2026-10-28-forum-first-publication-event-lifecycle.md) | Forum first-publication event lifecycle uses its immutable owner journal | Accepted | In progress | Extends [Forum pre-moderation](./2026-10-09-forum-topic-pre-moderation.md) |
| [2026-10-28](./2026-10-28-forum-default-topic-order.md) | Forum topic list default ordering uses the tenant setting | Accepted | Implemented | Extends [Forum list page-size defaults](./2026-10-09-forum-list-page-size-from-settings.md) |
| [2026-10-26](./2026-10-26-collaborative-spreadsheet-engine-loro-ironcalc.md) | Collaborative Spreadsheet Engine on Loro CRDT and IronCalc with Live Business References | Accepted | In progress | — |
| [2026-10-25](./2026-10-25-search-projection-driver-ownership.md) | Search owns projection storage; the module owns the documents and the refresh width | Accepted | Implemented | Extends [Declared Search audience corpus with explainable fail-closed defaults](./2026-10-25-search-audience-declared-corpus.md) |
| [2026-10-25](./2026-10-25-search-audience-declared-corpus.md) | Declared Search audience corpus with explainable fail-closed defaults | Accepted | Implemented | Supersedes [Generic Search Audience Security SPI and Multi-Module Post-Authorization](./2026-10-16-generic-search-audience-security-spi.md) |
| [2026-10-21](./2026-10-21-shipment-stock-port-and-return-restock.md) | Shipment stock movement is a fulfillment-owned port; returned goods are restocked only by operator decision | Accepted | Implemented | Extends [Order shipped/delivered status follows fulfillment truth; stock consumption stays trigger-owned for now](./2026-10-21-order-shipment-status-projection.md) |
| [2026-10-21](./2026-10-21-return-refund-server-side-valuation.md) | Return refund amounts are valued on the server from the order line snapshot | Accepted | Implemented | — |
| [2026-10-21](./2026-10-21-order-shipment-status-projection.md) | Order shipped/delivered status follows fulfillment truth; stock consumption stays trigger-owned for now | Accepted | Implemented | — |
| [2026-10-21](./2026-10-21-order-cancellation-orchestration.md) | Order cancellation is a commerce-owned idempotent saga over fulfillment and payment | Accepted | Implemented | Extends [Checkout operation invariants are owned by typed Rust](./2026-10-07-checkout-operation-invariants-owned-by-rust.md) |
| [2026-10-18](./2026-10-18-seo-canonical-hreflang-route-family.md) | SEO canonical, hreflang, sitemap, and redirect route-family contract | Proposed | Not started | Extends [Multilingual content contract](./2026-03-28-multilingual-content-contract.md), [Blog post URL contract](./2026-10-08-blog-post-url-and-publication-contract.md), [Owner-held routes](./2026-10-08-owner-routes-and-batched-conversion.md) |
| [2026-10-17](./2026-10-17-product-image-media-reference-retention.md) | Product image relations use Product-owned IDs and Media durable reference retention | Accepted | In progress | Extends [Forum attachment relations use a Forum-owned CAS set and Media durable reference retention](./2026-09-24-forum-attachment-relations.md) |
| [2026-10-17](./2026-10-17-forum-topic-feed-selection.md) | Forum owner-backed topic feed selection | Accepted | Implemented | Extends [Forum anonymous discovery](./2026-10-15-forum-anonymous-discovery-and-category-counts.md), [Owner cursor pagination](./2026-10-08-owner-routes-and-batched-conversion.md) |
| [2026-10-16](./2026-10-16-page-and-template-builder-unification.md) | Page and Template Builder Unification: Unified Canvas, Layout Slots, and Preset Architecture | Accepted | In progress | Extends [Page layouts and owner-resolved menu page links](./2026-10-09-page-layouts-and-menu-page-links.md), [Site symbols: shared component definitions with instance re-issue](./2026-10-09-site-symbols-shared-definitions.md), [Fly page-builder architecture](./2026-07-13-fly-page-builder-architecture.md) |
| [2026-10-16](./2026-10-16-generic-search-audience-security-spi.md) | Generic Search Audience Security SPI and Multi-Module Post-Authorization | Superseded | Implemented | Superseded by [Declared Search audience corpus with explainable fail-closed defaults](./2026-10-25-search-audience-declared-corpus.md) |
| [2026-10-15](./2026-10-15-rustok-manifest-foundation-library.md) | Shared Platform Manifest Foundation Library (`rustok-manifest`) | Accepted | Implemented | Extends [Registry v2 clean contract without runtime compat](./2026-04-19-registry-v2-clean-contract-without-runtime-compat.md) |
| [2026-10-15](./2026-10-15-forum-anonymous-discovery-and-category-counts.md) | Forum anonymous discovery and category aggregate policy | Accepted | Implemented | Extends [Forum remove unwired module settings](./2026-10-09-forum-remove-unwired-module-settings.md) |
| [2026-10-14](./2026-10-14-pages-admin-package-for-next-admin.md) | Pages module UI for the classic Next admin (`@rustok/pages-admin`) | Accepted | Implemented | Extends [Both admins stay: functional parity over the shared GraphQL](./2026-10-14-admin-parity-program.md) |
| [2026-10-14](./2026-10-14-landing-scenario-domain-leaves-fly-core.md) | Landing and runtime-scenario domain leaves the Fly core for the Page Builder module | Accepted | Implemented | Extends [Fly rich text, embeds, action runtime, and framework adapters](./2026-10-14-fly-rich-text-embed-action-runtime-and-adapters.md) |
| [2026-10-14](./2026-10-14-fly-token-authoring-and-single-backlog.md) | Fly token authoring and the single owned backlog (Phase 6) | Accepted | Implemented | Extends [Fly design tokens, animations, and admin convergence](./2026-10-14-fly-design-tokens-animations-and-admin-convergence.md) |
| [2026-10-14](./2026-10-14-fly-style-states-class-rules-and-head-metadata.md) | Fly style states, class rules, unique ids, and head metadata | Accepted | Implemented | Extends [Fly page-builder architecture](./2026-07-13-fly-page-builder-architecture.md) |
| [2026-10-14](./2026-10-14-fly-rich-text-embed-action-runtime-and-adapters.md) | Fly rich text, embeds, action runtime, and framework adapters (Phase 2) | Accepted | Implemented | Extends [Fly style states, class rules, unique ids, and head metadata](./2026-10-14-fly-style-states-class-rules-and-head-metadata.md) |
| [2026-10-14](./2026-10-14-fly-performance-selection-cache-and-save-conflicts.md) | Fly command-path performance and save-conflict state (Phase 4) | Accepted | Implemented | Extends [Fly design tokens, animations, and admin convergence](./2026-10-14-fly-design-tokens-animations-and-admin-convergence.md) |
| [2026-10-14](./2026-10-14-fly-evidence-corpus-and-property-coverage.md) | Fly evidence corpus and property coverage (Phase 5) | Accepted | Implemented | Extends [Fly command-path performance and save-conflict state](./2026-10-14-fly-performance-selection-cache-and-save-conflicts.md) |
| [2026-10-14](./2026-10-14-fly-design-tokens-animations-and-admin-convergence.md) | Fly design tokens, animation actions, and admin convergence (Phase 3) | Accepted | Implemented | Extends [Fly rich text, embeds, action runtime, and framework adapters](./2026-10-14-fly-rich-text-embed-action-runtime-and-adapters.md) |
| [2026-10-14](./2026-10-14-admin-parity-program.md) | Both admins stay: functional parity over the shared GraphQL | Accepted | In progress | Extends [Pages module UI for the classic Next admin](./2026-10-14-pages-admin-package-for-next-admin.md) |
| [2026-10-12](./2026-10-12-atomic-crm-erp-accounting-architecture.md) | Atomic CRM, ERP, and Accounting Domain Architecture for RusToK | Accepted | Not started | Extends [Commerce module split: product, pricing, inventory](./2026-03-25-commerce-module-split-product-pricing-inventory.md), [Checkout operation invariants owned by typed Rust](./2026-10-07-checkout-operation-invariants-owned-by-rust.md), [Canonical money owner](./2026-10-07-canonical-money-owner.md) |
| [2026-10-11](./2026-10-11-notifications-outbox-intake-decoder-claims.md) | Notifications outbox intake selects by decoder claims instead of a module event list | Accepted | Implemented | Extends [Queue runtime source of truth: outbox](./2026-03-11-queue-runtime-source-of-truth-outbox.md), [Forum topic owner audience read](./2026-10-09-forum-topic-owner-audience-read.md) |
| [2026-10-11](./2026-10-11-forum-reply-anchor-route-contract.md) | Forum reply deep links address one post through `?reply=<uuid>`, and hosts serve the owner's canonical topic route prefix | Accepted | In progress | Extends [Owner-held routes, cursor pagination, and batched conversion for Blog and Forum](./2026-10-08-owner-routes-and-batched-conversion.md) |
| [2026-10-09](./2026-10-09-site-symbols-shared-definitions.md) | Site symbols: shared component definitions with instance re-issue | Accepted | Implemented | Extends [Multilingual content contract](./2026-03-28-multilingual-content-contract.md), [Page body working copies: draft revisions and body revision journal](./2026-10-09-page-body-draft-and-revision-history.md) |
| [2026-10-09](./2026-10-09-scheduled-page-publishing.md) | Scheduled page publishing | Accepted | Implemented | Extends [Multilingual content contract](./2026-03-28-multilingual-content-contract.md), [Page body working copies: draft revisions and body revision journal](./2026-10-09-page-body-draft-and-revision-history.md) |
| [2026-10-09](./2026-10-09-page-layouts-and-menu-page-links.md) | Page layouts and owner-resolved menu page links | Accepted | In progress | Extends [Site symbols](./2026-10-09-site-symbols-shared-definitions.md), [Multilingual content contract](./2026-03-28-multilingual-content-contract.md) |
| [2026-10-09](./2026-10-09-page-builder-media-asset-provider.md) | Page Builder media asset provider and srcset-safe static path | Accepted | Implemented | Extends [Multilingual content contract](./2026-03-28-multilingual-content-contract.md) |
| [2026-10-09](./2026-10-09-page-body-draft-and-revision-history.md) | Page body working copies: draft revisions and body revision journal | Accepted | Implemented | Extends [Multilingual content contract](./2026-03-28-multilingual-content-contract.md) |
| [2026-10-09](./2026-10-09-newsletter-module-architecture.md) | Newsletter Module Architecture | Accepted | Implemented | None |
| [2026-10-09](./2026-10-09-forum-wire-author-edit-window-and-locked-list-settings.md) | Forum enforces the author edit window and hides locked topics from storefront lists | Accepted | Implemented | Extends [Forum removes the unread vote undo window setting](./2026-10-09-forum-remove-vote-undo-window-setting.md) |
| [2026-10-09](./2026-10-09-forum-widget-preview-owner-audience.md) | Forum widget previews apply the owner audience of every topic and reply they return | Accepted | Implemented | Extends [Forum topic owner audience read](./2026-10-09-forum-topic-owner-audience-read.md) |
| [2026-10-09](./2026-10-09-forum-vote-subscription-write-audience.md) | Forum votes and topic subscriptions require the owner audience of the parent topic | Accepted | In progress | Extends [Forum topic owner audience read](./2026-10-09-forum-topic-owner-audience-read.md) |
| [2026-10-09](./2026-10-09-forum-vote-policy-settings.md) | Forum vote policy settings `allow_downvotes` and `allow_self_voting` are enforced on every internal vote write | Accepted | Implemented | Extends [Forum votes and topic subscriptions require the owner audience of the parent topic](./2026-10-09-forum-vote-subscription-write-audience.md); missing-reader fallback superseded by [Transactional settings capability](./2026-11-26-forum-transactional-settings-capability.md) |
| [2026-10-09](./2026-10-09-forum-user-reports-via-moderation.md) | Forum user reports are filed with the Moderation owner | Accepted | Implemented | Extends [Forum votes and topic subscriptions require the owner audience](./2026-10-09-forum-vote-subscription-write-audience.md) |
| [2026-10-09](./2026-10-09-forum-topic-pre-moderation.md) | Forum pre-moderation holds new topics as `Pending` until a moderator approves them, and only the author and moderators see them | Accepted | Implemented | Extends [Forum reply pre-moderation applies the tenant setting alongside the category flag](./2026-10-09-forum-reply-pre-moderation-setting.md) |
| [2026-10-09](./2026-10-09-forum-topic-owner-audience-read.md) | Forum topic reads apply the full audience contract and the anonymous selected-topic field is removed | Accepted | Implemented | Extends [Cross-module owner diagnostic ports](./2026-09-29-cross-module-owner-diagnostic-ports.md) |
| [2026-10-09](./2026-10-09-forum-soft-default-settings.md) | Forum module defaults are soft: they never restrict a user beyond the common platform norm | Accepted | Implemented | Extends [Forum vote policy settings](./2026-10-09-forum-vote-policy-settings.md) |
| [2026-10-09](./2026-10-09-forum-reply-pre-moderation-setting.md) | Forum reply pre-moderation applies the tenant setting alongside the category flag | Accepted | Implemented | Extends [Forum module defaults are soft](./2026-10-09-forum-soft-default-settings.md) |
| [2026-10-09](./2026-10-09-forum-remove-vote-undo-window-setting.md) | Forum removes the unread `vote_undo_window_minutes` setting | Accepted | Implemented | Extends [Forum vote policy settings](./2026-10-09-forum-vote-policy-settings.md) |
| [2026-10-09](./2026-10-09-forum-remove-unwired-module-settings.md) | Forum removes module settings that no runtime code reads and two admin toggles that did nothing | Accepted | Implemented | Extends [Forum module defaults are soft](./2026-10-09-forum-soft-default-settings.md) |
| [2026-10-09](./2026-10-09-forum-remove-edit-grace-period-setting.md) | Forum removes the unread `edit_grace_period_minutes` setting | Accepted | Implemented | Extends [Forum wires the author edit window and hides locked topics](./2026-10-09-forum-wire-author-edit-window-and-locked-list-settings.md) |
| [2026-10-09](./2026-10-09-forum-posting-rate-limits.md) | Forum enforces the topic and reply posting intervals per author | Accepted | Implemented | Extends [Forum module defaults are soft](./2026-10-09-forum-soft-default-settings.md) |
| [2026-10-09](./2026-10-09-forum-list-page-size-from-settings.md) | Forum list endpoints take an omitted `per_page` from the tenant page-size setting and pass settings to the public audience path | Accepted | Implemented | Extends [Forum module defaults are soft](./2026-10-09-forum-soft-default-settings.md) |
| [2026-10-09](./2026-10-09-forum-content-length-enforcement.md) | Forum enforces tenant length limits on topic titles and post bodies at every user write | Accepted | Implemented | Extends [Forum module defaults are soft](./2026-10-09-forum-soft-default-settings.md) |
| [2026-10-09](./2026-10-09-forum-author-self-service-and-deletion.md) | Forum authors edit their own topics and replies through the Customer role and delete them only when the tenant allows it | Accepted | Implemented | Extends [Forum enforces the author edit window and hides locked topics](./2026-10-09-forum-wire-author-edit-window-and-locked-list-settings.md); preflight-only ordering superseded by [Delete policy admission](./2026-11-26-forum-delete-policy-admission.md) |
| [2026-10-09](./2026-10-09-form-submissions-module.md) | Form submissions backend | Accepted | Implemented | Extends [Multilingual content contract](./2026-03-28-multilingual-content-contract.md) |
| [2026-10-08](./2026-10-08-owner-routes-and-batched-conversion.md) | Owner-held routes, keyset pagination, and batched Blog/Forum conversion | Accepted | In progress | Extends [Content orchestration port boundary](./2026-03-28-content-orchestration-port-boundary.md) and [Multilingual content contract](./2026-03-28-multilingual-content-contract.md); supersedes the route-registry part of [Blog post URL contract](./2026-10-08-blog-post-url-and-publication-contract.md) |
| [2026-10-08](./2026-10-08-blog-post-url-and-publication-contract.md) | Blog post URL, first-publication timestamp, featured image, and public locale contract | Accepted | Implemented | Extends [Multilingual content contract](./2026-03-28-multilingual-content-contract.md) |
| [2026-10-07](./2026-10-07-checkout-operation-invariants-owned-by-rust.md) | Checkout operation invariants are owned by typed Rust, not database triggers | Accepted | Implemented | — |
| [2026-10-07](./2026-10-07-canonical-money-owner.md) | Currency exponents, minor units, and money rounding are owned by `rustok-core::money` | Accepted | Implemented | Supersedes the provisional `rustok-commerce-foundation::money` recommendation of the 2026-10-07 e-commerce deep review (ECOM-MONEY-02) |
| [2026-09-29](./2026-09-29-cross-module-owner-diagnostic-ports.md) | Cross-module owner diagnostic ports | Accepted | Implemented | Extends [Port contract ownership and runtime feature boundary](./2026-07-01-port-contract-ownership-and-runtime-feature-boundary.md) and [ModuleRuntimeExtensions](./2026-04-20-module-runtime-extensions-for-capabilities.md) |
| [2026-09-27](./2026-09-27-leptos-httponly-session-migration.md) | HttpOnly session migration for Leptos browser authentication | Accepted | Implemented | Frontend package ownership superseded by [Auth-owned shared client](./2026-11-13-auth-owned-client-ffa-boundary.md); security decision retained |
| [2026-09-27](./2026-09-27-bounded-tenant-metric-cardinality.md) | Bounded tenant cardinality for shared metrics | Accepted | Implemented | — |
| [2026-09-24](./2026-09-24-forum-attachment-relations.md) | Forum attachment relations use a Forum-owned CAS set and Media durable reference retention | Accepted | Implemented | Extends [Direct object-store runtime and owner-local lifecycle](./2026-07-22-direct-object-store-runtime-owner-local-lifecycle.md) |
| [2026-09-23](./2026-09-23-profile-summary-api-contract.md) | Profile Summary API Contract | Accepted | Implemented | — |
| [2026-09-23](./2026-09-23-comments-thread-api-contract.md) | Comments Thread API Contract | Accepted | Implemented | — |
| [2026-09-22](./2026-09-22-platform-module-settings-architecture.md) | Platform and module settings architecture | Accepted | Implemented | Extends [Static module lifecycle revision aggregate](./2026-08-20-static-module-lifecycle-revision.md), [Module release rollback safety](./2026-08-06-module-release-rollback-safety.md), and [Multilingual DB storage](./2026-04-05-multilingual-db-storage-parallel-localized-records.md) |
| [2026-09-22](./2026-09-22-comments-blog-public-snapshot-invalidation.md) | Comments-to-Blog Public Snapshot Invalidation | Accepted | Implemented | Extends [Comments-to-Blog Reply Count Projection](./2026-07-16-comments-blog-event-projection.md) |
| [2026-09-22](./2026-09-22-comments-blog-monotonic-snapshot-cursor.md) | Comments-to-Blog Monotonic Snapshot Cursor | Superseded | Implemented | Superseded by [Durable Comment Revision Authority](./2026-12-04-comment-revision-authority.md) |
| [2026-09-22](./2026-09-22-blog-tag-bounded-pagination.md) | Bounded Blog tag pagination through a derived usage projection | Accepted | Implemented | — |
| [2026-09-18](./2026-09-18-unified-variant-axis-architecture.md) | Unified variant axis architecture | Accepted | In progress | Extends [Product category-bound attribute schemas](./2026-07-01-product-category-bound-attribute-schemas.md), [Product storage integrity](./2026-07-11-product-storage-integrity-and-request-trust.md), and [Channel binding policy](./2026-07-22-channel-binding-policy-boundary.md) |
| [2026-09-18](./2026-09-18-canonical-native-module-source-layout.md) | Canonical native module source layout | Accepted | Implemented | Extends [Categorized workspace layout for crates](./2026-09-06-crates-workspace-layout-split.md) |
| [2026-09-18](./2026-09-18-canonical-native-module-reference-contract.md) | Canonical native module reference contract | Accepted | In progress | Extends [Canonical native module source layout](./2026-09-18-canonical-native-module-source-layout.md) |
| [2026-09-06](./2026-09-06-crates-workspace-layout-split.md) | Categorized workspace layout for crates | Accepted | Not tracked | — |
| [2026-08-22](./2026-08-22-taxonomy-category-flex-ownership.md) | Taxonomy owns shared Categories; Flex owns runtime custom fields | Accepted | Not tracked | — |
| [2026-08-22](./2026-08-22-module-command-context-evidence.md) | Typed module command-context evidence | Accepted | Not tracked | — |
| [2026-08-20](./2026-08-20-static-module-lifecycle-revision.md) | Static module lifecycle revision aggregate | Accepted | Not tracked | — |
| [2026-08-15](./2026-08-15-shared-retention-policy.md) | Shared retention policy | Accepted | Not tracked | — |
| [2026-08-14](./2026-08-14-module-node-reconciliation-ledger.md) | Durable module node reconciliation ledger | Accepted | Not tracked | — |
| [2026-08-06](./2026-08-06-oci-registry-transport-boundary.md) | Platform-owned OCI registry transport boundary | Accepted | Not tracked | — |
| [2026-08-06](./2026-08-06-module-release-rollback-safety.md) | Module release rollback safety | Accepted | Not tracked | — |
| [2026-08-03](./2026-08-03-owner-operation-receipts.md) | Shared owner-operation receipt ledger | Accepted | Not tracked | — |
| [2026-07-31](./2026-07-31-forum-search-versioned-invalidation-rollout.md) | Forum Search versioned invalidation rollout | Accepted | Not tracked | — |
| [2026-07-26](./2026-07-26-translation-control-plane-boundary.md) | Translation control plane and owner-owned localized data | Proposed | Not started | — |
| [2026-07-24](./2026-07-24-index-storage-layout.md) | Physical PostgreSQL layout for the Index Engine | Accepted | Not tracked | — |
| [2026-07-23](./2026-07-23-user-registration-event-pii.md) | User-registration event PII boundary | Accepted | Not tracked | — |
| [2026-07-23](./2026-07-23-remote-event-consumer-delivery.md) | Remote event consumer delivery | Accepted | Not tracked | — |
| [2026-07-23](./2026-07-23-index-engine-rewrite.md) | Rewrite rustok-index as a generic cross-module Index Engine | Accepted | Not tracked | — |
| [2026-07-23](./2026-07-23-iggy-bundled-single-node-deployment.md) | Iggy bundled single-node deployment | Accepted | Not tracked | — |
| [2026-07-23](./2026-07-23-global-event-delivery-profiles.md) | Global event delivery profiles | Accepted | Not tracked | — |
| [2026-07-23](./2026-07-23-event-schema-release-discipline.md) | Event schema release discipline | Accepted | Not tracked | — |
| [2026-07-23](./2026-07-23-event-messagepack-wire-format.md) | Event MessagePack wire format | Accepted | Not tracked | — |
| [2026-07-22](./2026-07-22-static-promotion-review-boundary.md) | Static promotion review boundary | Accepted | Not tracked | — |
| [2026-07-22](./2026-07-22-richtext-capability-boundary.md) | Richtext capability boundary and single-document contract | Accepted | Not tracked | — |
| [2026-07-22](./2026-07-22-effective-module-policy-decision.md) | Effective module policy decision | Accepted | Not tracked | — |
| [2026-07-22](./2026-07-22-direct-object-store-runtime-owner-local-lifecycle.md) | Direct object-store runtime and owner-local lifecycle | Accepted | Not tracked | — |
| [2026-07-22](./2026-07-22-channel-binding-policy-boundary.md) | Channel binding policy boundary | Accepted | Not tracked | — |
| [2026-07-22](./2026-07-22-artifact-security-state-boundary.md) | Artifact security state boundary | Accepted | Not tracked | — |
| [2026-07-22](./2026-07-22-artifact-data-snapshot-restore.md) | Durable artifact-data snapshot and guarded restore | Accepted | Not tracked | — |
| [2026-07-21](./2026-07-21-language-agnostic-legacy-locale-provenance.md) | Truthful locale provenance for legacy localized rows | Accepted | Not tracked | — |
| [2026-07-21](./2026-07-21-groups-owner-and-feature-provider-boundary.md) | Groups owner and feature-provider boundary | Accepted | Not tracked | — |
| [2026-07-18](./2026-07-18-storage-physical-owner-media-facade.md) | Storage as the physical file owner and Media as the media facade | Superseded | Not applicable | Superseded by [Direct object-store runtime and owner-local lifecycle](./2026-07-22-direct-object-store-runtime-owner-local-lifecycle.md) |
| [2026-07-18](./2026-07-18-repository-connector-module-github-first.md) | Repository connector module with GitHub as the first provider | Accepted | Not tracked | — |
| [2026-07-18](./2026-07-18-rag-postgres-capability-profiles.md) | Athanor-owned RAG data plane | Accepted | Not tracked | — |
| [2026-07-18](./2026-07-18-artifact-declarative-ddl-boundary.md) | Artifact declarative DDL boundary | Accepted | Not tracked | — |
| [2026-07-17](./2026-07-17-typed-tenant-resolution.md) | Typed tenant resolution boundary | Accepted | Not tracked | — |
| [2026-07-17](./2026-07-17-sealed-typed-event-families.md) | Sealed typed event families | Accepted | Not tracked | — |
| [2026-07-17](./2026-07-17-sandbox-artifact-installation-identity.md) | Exact installation identity for sandboxed module artifacts | Accepted | Not tracked | — |
| [2026-07-16](./2026-07-16-module-build-worker-transport.md) | Module build worker transport | Accepted | Not tracked | — |
| [2026-07-16](./2026-07-16-media-search-extraction-boundaries.md) | Media and Search as whole-module extraction pilots | Proposed | Not started | — |
| [2026-07-16](./2026-07-16-fly-ssr-first-browser-runtime.md) | Fly SSR-first browser runtime | Accepted | Not tracked | — |
| [2026-07-16](./2026-07-16-comments-blog-event-projection.md) | Comments-to-Blog reply count projection | Accepted | Not tracked | — |
| [2026-07-13](./2026-07-13-module-trust-verification-transport.md) | Module trust-verification transport | Accepted | Not tracked | — |
| [2026-07-13](./2026-07-13-module-artifact-rollback-boundary.md) | Module artifact rollback boundary | Accepted | Not tracked | — |
| [2026-07-13](./2026-07-13-fly-page-builder-architecture.md) | Fly page-builder engine and dual Page Builder surfaces | Accepted | Not tracked | — |
| [2026-07-13](./2026-07-13-agent-workflow-platform-contracts.md) | Platform contracts for agent workflow configuration and scheduling | Proposed | Not started | — |
| [2026-07-13](./2026-07-13-agent-principals-and-owner-owned-workflows.md) | Agent principals and owner-owned workflows | Accepted | Not tracked | — |
| [2026-07-12](./2026-07-12-installer-topology-composition-identity.md) | Installer topology composition identity | Accepted | Not tracked | — |
| [2026-07-11](./2026-07-11-product-storage-integrity-and-request-trust.md) | Product storage integrity and request trust | Accepted | Not tracked | — |
| [2026-07-11](./2026-07-11-neutral-sandbox-foundation.md) | Neutral sandbox foundation for Alloy and module artifacts | Accepted | Not tracked | — |
| [2026-07-10](./2026-07-10-mcp-management-owner-boundary.md) | MCP management owner boundary | Accepted | Not tracked | — |
| [2026-07-02](./2026-07-02-axum-runtime-and-ops-cli-boundary.md) | Axum runtime and platform CLI boundary | Accepted | Not tracked | — |
| [2026-07-01](./2026-07-01-product-category-bound-attribute-schemas.md) | Product category-bound attribute schemas | Accepted | Not tracked | — |
| [2026-07-01](./2026-07-01-port-contract-ownership-and-runtime-feature-boundary.md) | Port contract ownership and runtime feature boundary | Accepted | Not tracked | — |
| [2026-05-22](./2026-05-22-module-lifecycle-hook-phases-and-retry-contract.md) | Module lifecycle hook phases and retry contract | Accepted | Not tracked | — |
| [2026-05-18](./2026-05-18-control-plane-lifecycle-and-migration-contracts.md) | Control-plane lifecycle and migration ordering contracts | Accepted | Not tracked | — |
| [2026-04-26](./2026-04-26-hybrid-installer-architecture.md) | Hybrid RusTok installer | Accepted | Not tracked | — |
| [2026-04-24](./2026-04-24-ssr-first-leptos-hosts-with-headless-parity.md) | SSR-first Leptos hosts with headless parity | Accepted | Not tracked | — |
| [2026-04-20](./2026-04-20-module-runtime-extensions-for-capabilities.md) | Module-owned runtime capability registration through `ModuleRuntimeExtensions` | Accepted | Not tracked | — |
| [2026-04-19](./2026-04-19-seo-ui-ownership-by-content-module.md) | SEO UI ownership by content modules | Accepted | Not tracked | — |
| [2026-04-19](./2026-04-19-registry-v2-clean-contract-without-runtime-compat.md) | Registry V2 clean contract without runtime-compat layer | Accepted | Not tracked | — |
| [2026-04-12](./2026-04-12-url-owned-admin-route-selection.md) | URL-owned route selection for module-owned admin UI | Accepted | Not tracked | — |
| [2026-04-05](./2026-04-05-multilingual-db-storage-parallel-localized-records.md) | Multilingual DB storage via parallel localized records | Accepted | Not tracked | — |
| [2026-04-03](./2026-04-03-system-i18n-fluent-migration.md) | Fluent migration path for system i18n bundles | Accepted | Not tracked | — |
| [2026-04-03](./2026-04-03-rustok-ai-capability-module.md) | `rustok-ai` as a separate capability module | Accepted | Not tracked | — |
| [2026-04-03](./2026-04-03-request-trust-and-tenant-hardening.md) | Request trust, strict tenant fallback and forwarded-header policy | Accepted | Not tracked | — |
| [2026-03-29](./2026-03-29-taxonomy-module-scope-aware-terms.md) | `rustok-taxonomy` as a shared scope-aware vocabulary module | Accepted | Not tracked | — |
| [2026-03-29](./2026-03-29-single-alloy-capability-module.md) | Single Alloy capability module | Accepted | Not tracked | — |
| [2026-03-29](./2026-03-29-pages-comments-no-default-integration.md) | `rustok-pages` does not get default integration with `rustok-comments` | Accepted | Not tracked | — |
| [2026-03-29](./2026-03-29-leptos-server-functions-as-internal-data-layer.md) | Leptos `#[server]` functions as the internal data layer | Accepted | Not tracked | Historical amendments recorded in ADR |
| [2026-03-29](./2026-03-29-index-search-boundary.md) | Boundary between `rustok-index` and `rustok-search` | Accepted | Not tracked | — |
| [2026-03-29](./2026-03-29-forum-slug-locale-contract.md) | Forum slug/locale contract after content split | Accepted | Not tracked | — |
| [2026-03-28](./2026-03-28-multilingual-content-contract.md) | Multilingual content contract for `blog` / `pages` / `comments` | Accepted | Not tracked | — |
| [2026-03-28](./2026-03-28-content-orchestration-port-boundary.md) | Port boundary for `rustok-content` orchestration | Accepted | Not tracked | — |
| [2026-03-28](./2026-03-28-content-domain-split-and-comments-module.md) | Content-domain split and `rustok-comments` | Accepted | Not tracked | — |
| [2026-03-27](./2026-03-27-channel-resolution-pipeline-and-typed-policies.md) | Channel resolution pipeline and typed policy trajectory | Accepted | Not tracked | — |
| [2026-03-25](./2026-03-25-rustok-channel-experimental-core.md) | `rustok-channel` as an experimental core platform module | Accepted | Not tracked | — |
| [2026-03-25](./2026-03-25-commerce-module-split-product-pricing-inventory.md) | Split of `rustok-commerce` into `product`, `pricing`, and `inventory` | Accepted | Implemented | — |
| [2026-03-25](./2026-03-25-commerce-family-root-submodules-and-provider-slots.md) | `commerce` root module and submodule provider slots | Accepted | Not tracked | — |
| [2026-03-23](./2026-03-23-rustok-api-thin-shared-host-api-layer.md) | `rustok-api` as a thin and unified shared host/API layer | Accepted | Not tracked | — |
| [2026-03-20](./2026-03-20-persisted-alloy-scaffold-drafts-in-server-control-plane.md) | Persisted Alloy scaffold drafts in server control plane | Accepted | Not tracked | — |
| [2026-03-20](./2026-03-20-mcp-runtime-scaffold-store-binding.md) | MCP runtime scaffold flow via pluggable draft store | Accepted | Not tracked | — |
| [2026-03-20](./2026-03-20-alloy-scaffold-review-apply-boundary.md) | Review/apply boundary for Alloy scaffold flow in `rustok-mcp` | Accepted | Not tracked | — |
| [2026-03-20](./2026-03-20-alloy-is-alloy-not-rustok-alloy.md) | Alloy transport crate naming | Superseded | Not applicable | Superseded by [Single Alloy capability module](./2026-03-29-single-alloy-capability-module.md) |
| [2026-03-19](./2026-03-19-mcp-runtime-binding-through-server-bridge.md) | MCP runtime binding through server-owned bridge | Accepted | Not tracked | — |
| [2026-03-19](./2026-03-19-mcp-persisted-management-layer.md) | Persisted MCP management layer in `apps/server` | Superseded | Not applicable | Superseded by [MCP management owner boundary](./2026-07-10-mcp-management-owner-boundary.md) |
| [2026-03-19](./2026-03-19-mcp-identity-and-tool-policy-foundation.md) | MCP identity and tool policy foundation in `rustok-mcp` | Accepted | Not tracked | — |
| [2026-03-19](./2026-03-19-alloy-module-scaffold-via-mcp.md) | Alloy module scaffold as the first real MCP product slice | Accepted | Not tracked | — |
| [2026-03-17](./2026-03-17-dual-ui-strategy-next-batteries-included.md) | Leptos and Next.js UI strategy | Accepted | Not tracked | — |
| [2026-03-11](./2026-03-11-queue-runtime-source-of-truth-outbox.md) | Queue runtime source of truth: `rustok-outbox` and `event_transport_factory` | Accepted | Not tracked | — |
| [2026-03-07](./2026-03-07-deployment-profiles-and-ui-stack.md) | Deployment profiles and UI stack | Accepted | Not tracked | Partially superseded by [Leptos server functions](./2026-03-29-leptos-server-functions-as-internal-data-layer.md) |
| [2026-03-07](./2026-03-07-admin-module-ui-unification.md) | UI module unification between Next.js and Leptos Admin | Accepted | Implemented | — |
| [2026-02-26](./2026-02-26-rbac-relation-source-of-truth-cutover.md) | RBAC source of truth and decision engine | Accepted | Implemented | — |
| [2026-02-26](./2026-02-26-auth-lifecycle-unification-session-invalidation.md) | Auth lifecycle unification and session invalidation policy | Accepted | Not tracked | — |
| [2026-02-25](./2026-02-25-shared-design-system-shadcn-port.md) | Unified design system with shadcn/ui CSS variables | Accepted | Not tracked | — |
| [2026-02-19](./2026-02-19-rustok-events-canonical-contract.md) | Canonical event contract in `rustok-events` | Proposed | Not started | — |
| [2026-02-19](./2026-02-19-module-kind-core-vs-optional.md) | Module split into Core and Optional | Accepted | Implemented | — |
| [2026-02-19](./2026-02-19-core-server-module-bundles-routing.md) | Auto-registration of HTTP routes and `core-server` / `module-bundles` split | Proposed | Not started | — |
