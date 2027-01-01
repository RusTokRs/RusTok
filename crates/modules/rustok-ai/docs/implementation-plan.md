# rustok-ai implementation plan

## Selected Alloy script assistance contract (2027-01-01)

AI's four existing script-assist operations (list, get, validate, run) now
consume the defining `alloy-ports` capability selected by the production host.
The boundary carries tenant/actor context, current scripts.manage permission,
bounded read admission, immutable script identity and the canonical status,
trigger and Rhai workspace vocabulary. The selected owner checks scope and
selector before projecting results; AI checks returned tenant, selector,
source digest and execution actor before using a response. Missing selection
fails closed. Script execution uses the original admitted snapshot and actual
operator; the owner executor records its single canonical audit row rather
than an AI-side second log write. Sandbox execution has its own limits and is
a single attempt, not an idempotent replay or an independent deployment claim.

The MCP generic runtime no longer enables Alloy's remote-only native adapters.
The server's mod-alloy profile explicitly selects MCP alloy-owner for those
existing endpoints; generic MCP tool names and access metadata remain
available without native Alloy. The locked standalone AI server normal/build
dependency graph contains no native Alloy, direct or transitive. The portable
Alloy package contains no Rhai engine, SeaORM or SQLx. Locked declaration
counts: **71 owners / 46 ports / 99 portable pairs / 6 owner-root pairs**.

Verification: 144 Alloy library cases, three portable contract cases, one
actual AI direct-handler case and one native remote MCP import case passed
(**149 scoped Rust cases**, one ignored). The SQLite owner test verified
tenant filtering, denied/mismatched selector without execution, exact
snapshot execution and only one actor-bound audit row. The AI test verified
selected/withdrawn/foreign providers and denied permission; the remote
MCP owner adapter still imports through the selected owner. Strict Alloy FBA,
locked table, four source guards, and production server library
`mod-ai,mod-alloy` compilation passed. No live PostgreSQL or deployed worker
acceptance is claimed. Next owner-root boundaries: Events → Outbox and Iggy.


## Current state

`rustok-ai` is the capability-owned AI host/orchestrator. Rig 0.46 is the only
inference path for chat, streaming, tools, typed output, images, embeddings,
and reranking. RusToK keeps tenancy, RBAC, routing, policy, approvals,
persistence, traces, GraphQL/native transport, and first-party domain
operations at this boundary.

The active repair wave moves connectivity from tenant-owned profile settings to
deployment-owned `AiProviderTargetCatalog` entries. A profile selects a stable
target id, model, policy, and permitted external credential references; it
never supplies an endpoint, cloud project/region/identity, or plaintext
secret. The catalog remains locked to
`contracts/provider-catalog.json`; updating Rig or adding a provider
requires an intentional snapshot change and executable factory evidence. The
snapshot is an inventory guard, not evidence that every advertised feature can
be materialized by the selected build.

### Rig 0.46 adaptation

The inference/vector adapters use the SDK's operation-specific `DynModel`,
non-exhaustive request builders, typed tool names, canonical stream finalization,
and the current sans-I/O `AgentRun` answer API. Unknown usage remains unknown;
an explicit zero is retained. Tool-result projection preserves every call ID and
tool name, including synthetic closures after unknown-tool recovery. Malformed
arguments suppress peer execution and cannot be coerced into valid objects.

The registry removes the unavailable Galadriel adapter without preventing reads
or deactivation of persisted profiles. Active snapshot filenames are unversioned;
their declared SDK version must match every exact workspace Rig dependency pin.
`cargo check --locked --offline -p rustok-ai --features graphql --tests` passed.
The scoped GraphQL library test run passed 188 tests. Two live probes and the
recovery child entrypoint are ignored in the default run. The offline protocol
cases exercise three provider stream formats, fragmented calls, premature EOF,
unknown usage, and indexed embedding alignment. Live cloud/authentication
probes and billable provider runs remain operator-only.
Clippy passed for the GraphQL and FastEmbed configuration with warnings denied.

The platform now supplies a generic manifest/runtime contribution contract with
no AI-specific imports in `apps/server`. AI GraphQL surfaces and runtime data
are composed through generated generic contributions; final boundary status
still requires targeted platform verification evidence.

Durable accounting recovery has deterministic multi-instance and real
separate-process database evidence: one runtime can leave an expired execution
and provider attempt, a second process releases only the abandoned provider
slot while retaining the budget reservation, and that process reclaims the
queued execution with a new lease. The process test uses a file-backed SQLite
database under the workspace target directory and cleans its exact artifacts.
Production-database multi-replica concurrency and external-provider restart
evidence remain open.

Deterministic composed runtime evidence covers ordered provider fallback,
fail-closed JSON Schema enforcement, sanitized failure recording, exact
per-attempt token/price/cost settlement, request-hash conflict rejection,
in-flight cancellation with reservation release, quota rejection before
provider execution, and authenticated encrypted restart replay without another
provider call or bill. This evidence exercises a newly
constructed runtime over the same durable database and keyring; it does not
replace the remaining live external-provider and production-database
multi-replica gate.
Configuration-level provider unavailability also produces typed degraded
health; external runtime outage/degradation remains part of the live gate.
An ignored operator-only probe now runs a deployment-owned provider config
through the same durable structured runtime, including schema validation,
usage/cost settlement, encrypted result persistence, runtime reconstruction,
and replay. The harness is complete; retained output from an approved billable
deployment run is still required as live evidence.

## FFA/FBA readiness

- FFA status: `in_progress`.
- FBA status: `boundary_ready` (`core_transport_ui`).
- Structural shape: `core_transport_ui`.
- `rustok-ai` composes owner-provided registration APIs from `ai-content`,
  `ai-order`, `ai-product`, `ai-media`, and `ai-alloy`; it must not reclaim
  their task identity or policy.
- Leptos remains native `#[server]` first with the parallel GraphQL/headless
  contract. `apps/server` is a composition root, not the owner of AI
  capability logic.
- Static evidence: `crates/modules/rustok-ai/contracts/ai-fba-registry.json`,
  `crates/modules/rustok-ai/contracts/evidence/ai-runtime-static-matrix.json`,
  `crates/modules/rustok-ai/contracts/evidence/ai-runtime-fallback-smoke.json`,
  `scripts/verify/verify-ai-fba-baseline.mjs`, and
  `scripts/verify/verify-orchestrator-fba-runtime-order.mjs`. Domain support
  ownership is checked by `scripts/verify/verify-ai-domain-verticals.mjs`.
  `ai_router_policy_evidence_expanded` is locked by
  `scripts/verify/verify-ai-router-policy.mjs`: every router candidate is
  recorded with its policy decision in the durable run trace.

## Delivery status and next results

| Work item | Status | Completion evidence |
|---|---|---|
| Rig-only inference cutover and provider snapshot | `completed` | Rig is the only inference path and the 0.39 inventory is pinned. The descriptor owns factory binding, target-catalog loading rejects unavailable integrations, and executable factory coverage proves feature parity. `engine::catalog::tests` passes 8/8. |
| Deployment-owned provider targets | `completed` | `ProviderTargetId`, deployment catalog, GraphQL/native/Next selection, migration, egress guards, and safe DTOs are covered by server and GraphQL test gates. |
| Secret boundary | `in_progress` | Resolver policy, rotation invalidation, non-resolving validation, tenant-prefix tests, and secret-safe DTOs are covered by the dedicated secrets gate and server tests. Deployment composition supports env, mounted-file, Vault, Kubernetes, AWS Secrets Manager, GCP Secret Manager, and Azure Key Vault through server-owned resolver JSON. Explicit-JSON precedence, duplicate-alias rejection, and offline/lazy resolver registration are covered; Kubernetes namespace and Azure endpoint validation fail before cluster or credential discovery. Live Kubernetes/Azure identity and cloud-emulator coverage remain. |
| Agent approvals and restart | `completed` | Durable batches, CAS claims, staged outcomes, transactional finalization, recovery, and canonical-history restart are covered by the server test gate. |
| Agent principals and owner workflows | `in_progress` | Persisted principals, model assignments, workflows, stages, approval gates, recovery, dependency promotion, and canonical task-run execution are implemented. Owner descriptors validate every stage input and workflow binding; run/stage writes use lease- and state-aware compare-and-set guards. Principal create/update derives permissions solely from catalogued `TenantRbacCatalog` roles and enforces the owner descriptor permission floor. Native and GraphQL mutations fail closed without that catalog. The module-owned Leptos editor selects an owner descriptor and tenant-RBAC role checkboxes, then calls those typed mutations; it exposes no free-form role, permission, owner, or descriptor fields. Initiator authority is persisted and constrained for stage execution and approval continuation; principals and assignments are deactivated rather than deleted. |
| Streaming/cancellation | `completed` | Cancellation, sequence, terminal suppression, tool-call assembly, usage mapping, and cassettes are covered by server and GraphQL test gates. |
| Generic host contribution | `completed` | `ModuleRuntimeExtensions` now transfer typed deployment handles into `HostRuntimeContext` through a neutral foundation seam. AI publishes its deployment-owned secret registry, egress policy, provider targets, and generic work registration; `apps/server` imports no AI types or configuration. |
| Agent workflow platform contracts | `completed` | `TenantRbacCatalog` and `ModuleWorkScheduler` are available. The scheduler registers source/handler pairs by worker slug, and the generic host invokes module-owned registrations and runs the shared loop without AI persistence or task knowledge. |
| Agent model-assignment transport parity | `completed` | GraphQL and native transport expose the same typed create/update operations. The module-owned Leptos editor selects active tenant principals and active provider profiles, optionally accepts a model override, and limits execution mode to the closed `auto`/`direct`/`mcp_tooling` enum; provider capability validation remains in the service. |
| Agent workflow-run transport parity | `completed` | GraphQL and native transport both accept a workflow owner/slug plus an exact stage binding set. Owner surfaces assemble typed bindings and stage payloads; the generic AI panel deliberately does not expose a raw JSON workflow launcher. The service rejects duplicate, incomplete, cross-owner, inactive, or capability-incompatible bindings. |
| Structured task backend port | `in_progress` | `AiStructuredTaskPort` defines bounded write-like execution, classification-aware health, status, cancellation, typed structured output, attempts, token usage, immutable price/cost evidence, and retry hints without importing Translation. The owner migration creates content-free execution/attempt, stable-key cancellation-intent, tenant-budget, provider-price/concurrency/egress-classification policy, reservation, and dedicated encrypted transient-result tables. Every active tenant provider policy has a non-empty unique classification allowlist. Candidate selection, health, estimate, reservation, and slot acquisition all enforce it; an unpermitted class fails before execution registration or provider egress, and slot acquisition rechecks the live policy after concurrent changes. The egress configuration cannot change while an attempt is in flight, and the immutable price snapshot includes its classification policy. The ledger provides unique `(tenant, owner, idempotency_key)` registration, request-hash conflict detection, execution leases, cancellation by generated id or stable owner/idempotency identity, pre-registration cancellation race closure, bounded status evidence, conservative budget reservation, tenant concurrency, and an exact owner/policy/schema task catalog. Provider attempts acquire/release durable concurrency slots and record immutable price snapshots, reconciled actual tokens, costs, retryability and retry hints. Successful attempt evidence, AES-256-GCM result handoff, reservation settlement, committed cost, provider/tenant slot release, and terminal execution state commit atomically. Tenant-scoped replay verifies authenticated identity/digests/size, supports retained-key rotation, counts replays, fails closed after TTL without re-billing, and has bounded expiry cleanup. Queued cancellation and expired-lease recovery reconcile reservations and provider slots; recovery terminalizes non-retryable and incomplete result-handoff states instead of re-billing them. Tenant operators can provision and inspect budget/provider policies, including their classification allowlists, through permission-checked GraphQL and native contracts, while the result keyring remains deployment-owned. The existing AI scheduler adapter runs queued-cancellation recovery, expired-lease reconciliation, and expired-result cleanup before every claim using idempotent multi-replica-safe operations. The private runtime validates the exact registered descriptor and provider output schema, uses deterministic preferred-then-eligible routing, performs real structured inference/fallback, maps content-free typed failures, enforces the call deadline, and observes durable cancellation. The production-selected distribution bridge publishes a Translation-owned lazy runtime factory without server capability imports, and composed missing-keyring behavior is verified as optional and fail-closed. Deterministic composed evidence covers fallback, invalid output, sanitized failure, exact settlement, request conflict, in-flight cancellation with reservation release, quota rejection before provider execution, egress rejection before registration/provider call, encrypted restart replay without a second call or bill, and typed degraded health for configuration-level provider unavailability. A separate process now recovers and reclaims an expired execution over a file-backed database while preserving reservation and immutable attempt evidence. Live external-provider runtime failure/degradation/restart and production-database multi-replica concurrency evidence remain open. |
| Vector-store schema and RAG UI | `not_started` | Explicitly outside this wave; engine entrypoints are the only deliverable here. |

The current wave has replaced tenant-facing provider settings with a deployment
target selector in the new contract and transport forms. The migration rejects
legacy custom endpoints rather than silently converting them: an operator must
first create the named deployment target. A target owns endpoint and cloud
settings; `SecretRef` remains the only tenant-controlled connection input,
constrained by the server-owned resolver policy. The descriptor-owned typed
integration key is now the factory dispatch source; the remaining registry
work is evidence coverage for each pinned Rig integration.

Runtime materialization repeats target schema, credential-shape, and egress
validation before constructing a Rig client. A deployment configuration change
therefore cannot bypass the checks that were applied when a profile was saved.

Native and GraphQL adapters now both obtain their runtime from the same
module-owned `ai_host_runtime_from_context` factory over the neutral host
context. The factory is the only remaining `AiHostRuntime::new` call and
requires the deployment-owned secret registry, egress policy, and target
catalog from that context; it has no environment/default fallback, and runtime
construction is crate-private so another transport cannot create a second path.
Turning that
value into a process-wide generic runtime extension is implemented through
the foundation-owned `ModuleRuntimeExtensions` transfer seam. `apps/server`
does not import AI configuration or capability types.

AI no longer queries RBAC tables for actor roles. Provider profiles cannot
accept role slugs, and any legacy persisted role restriction is fail-closed
until the platform-owned `TenantRbacCatalog` supplies a typed selection.

The first platform prerequisite is now available: `rustok-api` defines the
generic `TenantRbacCatalog` contract and `rustok-rbac` publishes its built-in
tenant-scoped role/permission provider through `ModuleRuntimeExtensions`.
Agent-principal GraphQL and native create/update now consume that catalog
directly: role slugs are validated, permissions are derived from selected
roles, descriptor permission floors are enforced, and a missing catalog rejects
the mutation. The owner-owned role-selection UI now selects an owner descriptor
and typed tenant-RBAC role checkboxes before calling those mutations; it adds no
free-form role, permission, owner, or descriptor input and no host wiring.
The native bootstrap and GraphQL role/permission catalog queries also fail
explicitly when that generic capability is unavailable; they never disguise a
composition fault as an empty RBAC catalog.

`rustok-ai` now also owns a `ModuleWorkSource`/`ModuleWorkHandler` adapter for
agent workflow stages. It claims the existing `ready` stage through the
canonical lease CAS and delegates execution to the canonical stage executor;
the generic scheduler has no AI persistence or task knowledge. Before every
claim, the adapter discovers its own expired AI leases and requeues them through
the tenant-scoped service, so stale stages do not require a host-specific
recovery loop.

Rig agent recovery never executes unknown, policy-denied, or schema-invalid tool
calls. It persists a synthetic skipped result and lets the model finish the
turn. The host creates the only system message from the owner task policy;
user, RAG, tool-definition description, and MCP-result data is bounded and
explicitly marked as untrusted before provider execution. A sensitive model turn
is represented as one approval batch: non-sensitive allowed results are
persisted immediately, each sensitive call is independently approved or
rejected, and the run is restored only when the batch is complete. The final
policy check reloads the actor/tenant-scoped MCP inventory and validates the
persisted input against the current typed schema before an approved new MCP
invocation. Durable outcomes are replayed without a second external call.
The owner declares every tool's operation class, so a profile cannot downgrade
workspace mutation, publication, destructive-data, trust-policy, static-
promotion, or an unknown external operation below the approval boundary. The
approval snapshot records digests of both the typed tool definition and the
effective policy and is revalidated before a new approved invocation. Before
provider egress, the run records a content-free SHA-256 revision of the exact
trusted system prompt. Provider-reported usage is aggregated into the durable
decision trace while missing and inconsistent usage are retained as explicit
evidence, never silently treated as zero cost. Financial price/budget settlement
for interactive agent runs remains unfinished. Alloy scaffold stage/review/apply
now retain typed owner-issued source lineage separately from redacted tool
output; complete build/release lineage remains unfinished. The structured-task
ledger is not repurposed as an unsafe parallel accounting path.

## Remaining implementation plan

This section is the execution backlog for the unfinished Rig cutover. Completed
cutover work remains documented above and must not be reintroduced as a second
implementation path. Work proceeds in order; a wave moves to `completed` only
after its listed evidence exists. Long compilation and frontend suites belong
to R4 and are intentionally deferred while the implementation restriction is
active.

| Wave | Status | Deliverable | Exit evidence |
|---|---|---|---|
| R0. Static contract repair | `completed` | Provider events are normalized before publication; native DTO conversion is canonical. `ProviderIntegration` owns compiler-exhaustive factory capability binding and target loading rejects unavailable integrations. | `engine::catalog::tests` passes 8/8, including compiled-catalog filtering, target-load rejection, and descriptor/factory parity. |
| R1. Approval recovery and restart | `completed` | Durable approved outcomes, transactional finalization, batch compare-and-set ownership, recovery, and canonical-history restart are implemented. | `cargo test -p rustok-ai --features server --lib` passes 59 tests with one deployment-live probe intentionally ignored. |
| R2. Provider protocol evidence | `completed` | Normalized owner-event fixtures cover five families. Rig 0.46 transport tests cover OpenAI-compatible, Anthropic, and Gemini protocol decoding. Live cloud-auth and deployment-specific verification remain opt-in. | Scoped GraphQL library tests passed (188 passed, three ignored) and `verify-ai-rig-cutover.mjs` passed. |
| R3. Security, migration, and transport parity | `in_progress` | Migration, secret validation, target/egress policy, safe GraphQL/native DTO contracts, and deployment-owned resolver composition are implemented. Explicit-JSON precedence and duplicate aliases are verified for offline/lazy resolver families; live Kubernetes/Azure identity and cloud-emulator coverage remain. | Run the dedicated secret resolver configuration tests, then rerun the existing secrets/server gates. |
| R4. Final verification and evidence | `in_progress` | The generic runtime composition now publishes module extension values and invokes registered durable workers with no AI-specific server construction. The scheduler observes the shared stop signal before every new claim and exits cleanly while already-claimed work completes canonically. The remaining work is targeted static and later full Rust/frontend verification evidence. | Run the full requested gates in the separate verification pass. |

### Verified R4 evidence

- `cargo xtask module validate ai` passes for the registered `runtime = "extension"`
  capability contract.
- `cargo test -p rustok-secrets --lib` passes 12 tests.
- `cargo test -p rustok-ai --features server --lib` passes 126 tests with one
  deployment-live probe intentionally ignored. The last recorded GraphQL
  variant passes 95 tests with the same ignored probe and must be rerun before
  structured-runtime publication.
- `cargo test -p rustok-ai-admin --features ssr --lib` passes 22 tests.
- Next Admin typecheck/lint and `npm run verify:i18n:ui` pass.

### Generic platform composition

Foundation now transfers module runtime-extension values into the neutral host
context and invokes generic durable-work registrations. `rustok-ai` publishes
its deployment handles and worker registration through this seam; `apps/server`
does not construct AI runtime, provider clients, secrets, policies, or GraphQL
roots. Incomplete composition remains fail-closed at the AI factory boundary.

### Optional controls in owner editors

Product copy and Media image tasks already have public owner bindings and AI
admin entrypoints. The delivery task for embedding generation in the owner
editors and checking both clients lives in the [presets plan](../../../../docs/modules/module-presets-plan.md#810-optional-integrations-in-owner-editors).
Use the [optional integration UI contract](../../../../docs/UI/module-package-architecture.md#optional-integrations-inside-module-editors)
for visibility, current tenant grants and behavior when unavailable.

### Explicitly later product work

Product RAG UI, vector-store schema, and remote Alloy transport are not hidden
tasks in R0-R4. The current wave exposes embeddings, reranking, and local
FastEmbed engine entrypoints only. Remote Alloy transport remains owned by the
`rustok-ai-alloy` plan.

### Provider-neutral retrieval

The host may register a `SharedAiRagRetrievalPort`. Tasks explicitly requesting
retrieval must fail if that binding is absent. Ordinary AI operation requires
no graph engine. Keep source identities, revisions, citations and bounded
untrusted context in the public AI contracts. See the
[build boundary](../../../../DECISIONS/2026-12-12-standalone-athanor-build.md).

The provider-neutral layer now also exposes `RagDocument`,
`RagChunkingPolicy`, `RagChunk`, and `chunk_document`. Chunk ids are stable for
the same source/revision and ordinal, chunks are bounded by Unicode character
count with overlap, and each chunk retains UTF-8 byte offsets into the source
document. `RagIngestionCoordinator` validates and prepares those chunks before
calling the provider-owned `RagIngestionPort`; the provider remains responsible
for durable publication and vector indexes. `RagEmbeddingCoordinator` now
validates bounded chunk batches, preserves chunk identity and dimensions, and
delegates to `RagEmbeddingPort`; `RigRagEmbeddingProvider` adapts the existing
Rig embedding entrypoint under the `server` feature. The provider owns
durable publication. Search retains its own FTS and trigram read model.

## Verification

- `npm run verify:ai:admin-boundary`
- `npm run verify:ai:rig-cutover`
- `npm run verify:ai:fba-baseline`
- `node scripts/verify/verify-ai-router-policy.mjs`
- `npm run verify:orchestrator:fba-runtime-order`
- `cargo test -p rustok-ai --features server metrics::tests -- --nocapture`
- `cargo test -p rustok-ai --features server direct::tests -- --nocapture`
- `cargo test -p rustok-ai --features server service::approval_outcome_tests -- --nocapture`
- `cargo test -p rustok-ai --features server service::helpers::tests -- --nocapture`
- `cargo test -p rustok-ai --features server migrations::m20260710_000001_rig_provider_profiles::tests -- --nocapture`
- `cargo test -p rustok-ai --features server migrations::m20260712_000001_provider_targets::tests -- --nocapture`
- `cargo test -p rustok-ai --features server engine::catalog::tests -- --nocapture`
- `cargo test -p rustok-ai --features server engine::agent_driver::tests -- --nocapture`
- `cargo test -p rustok-ai --features server agent_safety::tests -- --nocapture`
- `cargo test -p rustok-ai --features server engine::inference::usage_tests -- --nocapture`
- `cargo test -p rustok-ai --features server engine::inference::live_connectivity_tests -- --ignored probes_each_declared_live_provider_target`
- `cargo test -p rustok-ai --features server -- --ignored executes_declared_live_provider_through_durable_structured_runtime`
- `cargo test -p rustok-ai --features server separate_process_recovers_and_reclaims_an_expired_execution -- --nocapture`
- `cargo test -p rustok-ai --features server streaming::tests -- --nocapture`
- `cargo test -p rustok-ai --features server,graphql graphql::types::stream_usage_tests -- --nocapture`
- `cargo test -p rustok-ai-admin --features ssr model::provider_profile_payload_tests -- --nocapture`
- `cargo test -p rustok-ai-admin contract_tests -- --nocapture`
- `cargo test -p rustok-secrets`
- `cargo test -p rustok-ai --features server,graphql --lib`
- Next admin typecheck/lint and Leptos native/GraphQL target-catalog parity tests

## Phase FS-07 audit and remediation status

- **Scope:** Complete `rustok-ai` capability ecosystem: `rustok-ai` (orchestration, Rig 0.46 runtime, provider profiles, RAG data plane), `rustok-ai-admin` (Leptos admin UI package), `rustok-ai-alloy`, `rustok-ai-athanor`, `rustok-ai-content`, `rustok-ai-media`, `rustok-ai-order`, `rustok-ai-product`, and `rustok-ai-translation`.
- **Cargo metadata:** Workspace standardization applied (`rust-version.workspace = true`, `repository.workspace = true`, `readme = "README.md"`) across all 9 crates.
- **Universal Logic Dimensions:** Verified bounds checks, non-empty secret resolvers, Rig provider descriptor catalogs, structured execution task ports, encryption keyring configuration, and strict permission intersections.
- **Verification evidence:**
  - `cargo test -p rustok-ai` (37 tests passed)
  - `cargo test -p rustok-ai-admin` (26 tests passed)
  - `cargo test -p rustok-ai-alloy` (2 tests passed)
  - `cargo test -p rustok-ai-athanor` (2 tests passed)
  - `cargo test -p rustok-ai-content` (11 tests passed)
  - `cargo test -p rustok-ai-media` (2 tests passed)
  - `cargo test -p rustok-ai-order` (10 tests passed)
  - `cargo test -p rustok-ai-product` (7 tests passed)
  - `cargo test -p rustok-ai-translation` (19 tests passed)
  - `node scripts/verify/verify-ai-admin-boundary.mjs` (passed)
  - `node scripts/verify/verify-ai-alloy-policy.mjs` (passed)
  - `node scripts/verify/verify-ai-content-contract.mjs` (passed)
  - `node scripts/verify/verify-ai-domain-verticals.mjs` (passed)
  - `node scripts/verify/verify-ai-fba-baseline.mjs` (passed)
  - `node scripts/verify/verify-ai-media-fba.mjs` (passed)
  - `node scripts/verify/verify-ai-product-fba.mjs` (passed)
  - `node scripts/verify/verify-ai-rig-cutover.mjs` (passed)
  - `node scripts/verify/verify-ai-router-policy.mjs` (passed)
  - `node scripts/verify/verify-ai-translation-boundary.mjs` (passed)
  - `node scripts/verify/verify-server-ai-optional-dependency.mjs` (passed)

## References

- [Capability README](../README.md)
- [Capability documentation](./README.md)
- [AI capability ADR](../../../../DECISIONS/2026-04-03-rustok-ai-capability-module.md)

## Embedded Order status

The advisory handlers consume the Distribution binding when admitted.
The [conversion checklist](../../../../docs/modules/module-presets-plan.md#87-cutover-checklist-for-each-pair)
tracks installed composition upgrades and the remaining AI pairs.
Keep required writers separate from this optional read path.
