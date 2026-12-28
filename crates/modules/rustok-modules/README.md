# rustok-modules

See [CRATE_API.md](CRATE_API.md) for the formal public API surface, capability bindings, and minimum contract set.


Permission registration and serving selection (source only): the installer
now sends empty declarations to the RBAC admission/projection port as well.
A successful zero-key registration is `registered`; legacy `not_required`
remains a no-grants serving baseline and is not a seal witness. Fresh
activation and direct-predecessor rollback re-read the target's durable
permission registration under the serving fence and compare the observed
status in the activation CAS. Pending or contradictory permission-bearing
targets are rejected. Migration `m20261201_000224_require_sealed_permission_registration` conservatively resets old
`registered` acknowledgements to `pending`; drain old writers and replay
the original immutable admission commands to re-register from their stored
descriptors. Existing active selections, grants, revisions and receipts are
not rewritten. The status is still an owner-port acknowledgement, not
independent proof of grant continuity. Actual stable grant carry and rollback
reconciliation remain unimplemented; no old grant rows are copied by this
change. Regression execution is pending.

## Purpose

`rustok-modules` is the mandatory Core owner of module artifact, marketplace,
installation and tenant-policy contracts. Its persistent control-plane adapters
are being moved here from the server incrementally.

The owner is independently usable without AI, product, commerce, MCP, Alloy,
Leptos, Axum, or Async-GraphQL dependencies. Its standalone Cargo profile uses
the neutral `rustok-api/runtime` feature only; host transports provide adapters
around the owner contracts.

## Tenant grants for optional native modules

`ModuleLifecycleDbWriter` reads and changes a native grant for an explicit
tenant and slug. The grant is independent of persisted enablement intent.
The writer coordinates durable receipts, lifecycle revision and a scoped
policy transition in the owner transaction. Revocation blocks new enabling
and settings edits while preserving the existing intent and document.
Serving reads evaluate the grant before dependency and co-requisite checks.
The [Root Tenant adapter](../../../docs/operations/tenant-runtime-profiles.md#root-tenant-administration)
supplies current authentication and membership. Core and artifact authority
follow their existing owner contracts.

## Functional presets (source only)

The owner exposes `module_preset_catalog` as a read-only selection policy with ten composable root sets, default AI and independent opt-in Iggy Connector/Alloy. All functional presets select Media and Marketplace includes the Online Store root selection. Validation consumes trusted selectable-catalog membership. `ModulePresetSelection` records explicit preset/addition/exclusion intent, `initial_selection` provides editable first-run defaults, and `select_roots` preserves mandatory membership and all root reasons without reapplying defaults. `validate_resolved_selection` rejects excluded dependencies and implicit advanced infrastructure in the actual graph. Additive selection rejects installed exclusions and checks advanced opt-in only for new membership. Exact optional version pins constrain the already resolved versions; they never add a root or relabel an available package. These pure policy operations do not resolve dependency versions or activate modules. The server first-party discovery inventory now includes the preset roots independently of installed composition; verification, native candidate coverage, current AI/Iggy lifecycle and AI domain dependency wiring remain open. Installation, transport/client integration and verification remain pending in the [separate presets plan](../../../docs/modules/module-presets-plan.md).

## Responsibilities

- Define immutable module artifact identity, payload kind and source lineage.
- Verify digest-pinned OCI packages before installation and admit only isolated
  payload kinds to the sandbox.
- Retain and collect admitted CAS bytes through explicit owner retention
  snapshots; execution reads verified CAS only and never retries an OCI
  registry at runtime.
- Enforce descriptor-only brokered persistence; marketplace artifacts cannot
  declare SQL, native migrations, storage paths, or host handles.
- Restrict marketplace UI contributions to a bundled-schema-validated,
  host-rendered declarative contract with exact-locale plain-text catalogs;
  native UI packages remain static-promotion-only.
- Define the owner ports for marketplace publication, installation, activation,
  rollback and policy.
- Own durable transition checkpoints and rollout-window retention holds.
  Activation creates both atomically; direct-predecessor rollback updates the
  checkpoint and serving selection in one transaction; convergence requires a
  revision-guarded, idempotent owner command and emits transactional outbox
  evidence. Tenant lifecycle and settings guards read this state through the
  owner service and fail closed when it is unavailable.
- Expose a transport-neutral marketplace catalog port for host-composed local
  and remote providers, plus an owner lifecycle snapshot for registry owners,
  requests, releases, validation gates, events, moderation policy, and
  available governance actions.
- Record reviewed static-promotion requests and approvals only for exact
  platform-built release, CAS source, dependency, Cargo package, and native
  entry-type evidence; runtime code cannot compile or activate native artifacts
  through this service.
- Queue immutable build-lineage-linked static distribution build intents only
  from complete approved-promotion selections with pinned platform source,
  toolchain and target identities; every item explicitly persists
  `static_native` executor mode and selection never mutates active runtime
  state.
- Lease distribution build intents to separately authorized workers with
  immutable attempts, heartbeat ownership, expired-lease reclaim, and
  digest-pinned terminal publication evidence. Build and attempt lock order
  precedes database-clock lease decisions; renewal never shortens the lease. The static-distribution worker
  alone publishes one complete OCI role bundle and canonical receipt.
- Admit verified role bundles without changing the serving head. The
  production rollout operation freezes the then-serving direct predecessor,
  advances desired state, and activates only after every exact `(node, role)`
  assignment converges healthy.
- Bind every compiled promoted module definition to its exact promotion,
  registry release, distribution release, and native artifact identity before
  lifecycle dispatch; platform-native definitions remain distinct.
- Own topology-bound native rollout state with exact role/failure-domain candidate and
  predecessor assignments, per-role observation revisions, owner-issued agent
  leases with same-agent exact replay and expiry-only reassignment, convergence,
  degradation/recovery, and transactional outbox facts.
  Deployment agents report evidence; this crate never starts a native process
  or mutates the running server.
- Retain, pre-stage, revalidate, and redeploy the exact
  then-serving direct-predecessor role bundle through the normal rollout;
  incident recovery never builds or republishes bytes. The obsolete
  rebuild-on-rollback command and duplicate `rustok-build` rollback authority
  are removed.
- Own artifact-release quarantine and terminal emergency revocation separately
  from registry yanking; security state blocks new execution while preserving
  tenant enablement intent and records exact revisioned outbox evidence. The
  owner invokes the host authorization port inside the transition transaction,
  before replay and the platform slug lock, so credential and RBAC fences stay
  held through commit.
- Supply owner clock and identity ports through one
  `ControlPlaneInfrastructure` context rather than process-global calls.
- Map installed artifacts to neutral sandbox requests and capability grants.
- Accept command and HTTP artifact dispatch through typed
  `ArtifactCommandBindingRequest` and `ArtifactHttpBindingRequest` envelopes so
  release, binding, installation, tenant, payload, and execution context cannot
  drift across host call sites.
- Validate artifact settings, structured data, and every runtime binding payload
  against exact descriptor-bundled schemas through one bounded validator
  implementation.
- Own dynamic artifact-settings recovery separately from structured-data
  deletion: a host-composed KMS cipher and policy port create an exact
  encrypted recovery point before an independently authorized purge writes its
  tombstone; recovery retention is revision-guarded and monotonic (expiry and
  holds may only increase), rewrap is
  KMS-owned, and a crash-resumable collection erases ciphertext but preserves
  terminal evidence. A direct restore pins the target's admission revision;
  restore otherwise creates a fresh non-serving settings instance;
  an intentionally unbound instance can later be one-time bound only to a
  continuity-authorized compatible inactive installation under the same data
  owner and exact registry/repository lineage.
- Resolve secret values only inside a host-composed exact-revision consumer;
  sandbox capabilities receive logical handles and redacted receipts only.
- Create bounded durable artifact-data snapshots with private verified object
  copies, and restore them only into an empty active namespace through owner
  authorization, revision CAS, durable idempotency, and outbox evidence.
- Keep marketplace release, platform installation and tenant enablement separate.
- Resolve effective availability as one serializable owner decision set with a
  deterministic policy revision, typed contributing facts, and stable denial
  reasons. Artifact decisions require an exact active installation, matching
  durable capability-policy revision, a supplied executor-availability input,
  and an available dependency closure. The current lifecycle adapter derives
  that input from executor kind support, not worker health. A channel owner may supply a tenant-safe
  channel snapshot; channel bindings and the channel revision are evaluated in
  the same decision. Operational maintenance can likewise block globally or
  by module through a revisioned snapshot without rewriting tenant intent;
  node-owned readiness must observe the base policy revision before serving and
  is included in the final revision; enabled-module lists remain projections
  of the resulting decision. Outbox consumers use the owner-provided
  `ModulePolicyRevisionGate` to apply predecessor-bound transitions, replay
  duplicates, and reject stale delivery. `SeaOrmModulePolicyRevisionConsumer`
  persists that cursor per tenant and consumer key inside a row-locked
  transaction.

Artifact installation selection resolves tenant/platform precedence per slug
before comparing release identity and rejects an ambiguous winning scope. The
batched read does not provide a repeatable-read snapshot across chunks.
Artifact binding admission and runtime revalidation require an owner policy with
matching artifact release and installation facts. The [server resolver](../../../apps/server/src/services/artifact_runtime.rs)
uses [artifact serving policy](../../../apps/server/src/services/effective_module_policy.rs)
and checks the exact installation before node readiness. A same-slug static
module cannot confer that authority. Lifecycle hooks have separate admission.

## Entry points

- `ModulesModule`
- `ModuleArtifactDescriptor`
- `ArtifactReleaseDraft`
- `ArtifactRelease`
- `ModuleInstaller`
- `ControlPlaneInfrastructure`
- `ArtifactRuntime`
- `ArtifactCommandBindingRequest`
- `ArtifactHttpBindingRequest`
- `ModuleLifecycleDbWriter`
- `ModuleEffectivePolicy`
- `ModuleMarketplaceCatalog`
- `SharedModuleMarketplaceCatalog`
- `ModuleGovernanceLifecycleSnapshot`
- `ModuleDefinitionCatalog::from_static_distribution`
- `SeaOrmModuleStaticDistributionRolloutService`
- `SeaOrmModuleArtifactSecurityService`
- `SeaOrmArtifactSecretUseService`
- `SeaOrmArtifactDataSnapshotService`
- `SeaOrmArtifactDataSnapshotRetentionService`
- `SeaOrmArtifactDataSnapshotCollectionService`
- `SeaOrmModulePromotionService`
- `SeaOrmModuleStaticDistributionReleaseService`
- `OciArtifactReference`
- `OciRegistryTransportPolicy`
- `OciDistributionArtifactRegistry`
- `SeaOrmArtifactInstallationStore`

## Interactions

- Resolves and verifies installed artifacts before executing them through
  `rustok-sandbox` for Rhai, WebAssembly and future sidecar execution.
- Alloy creates and evolves source-backed release drafts through these contracts.
- For continued development, it materializes only an exact active published Rhai
  workspace from its owner projection and verified CAS bytes; it does not own
  Alloy drafts, catalog DTOs, or mutable OCI references.
- `apps/server` bootstraps this Core module without owning marketplace policy.

## Native composition build intake

The Modules owner admits an exact Blog or Forum composition candidate only
after host authorization, verification of its overlay, and comparison with
the locked serving revision and hash. An admitted input pins both CAS
digests and cannot change the active composition or an existing intake record.

## Known Limitations / Pending Implementation

- Dynamic settings recovery has an explicit
  `VaultSettingsRecoveryCipher` implementation of the existing cipher port
  (derived non-exportable AES-256-GCM, exact deployment/key and full recovery
  context, TLS-only bounded calls and fresh mounted credential resolution).
  Creation authenticates the exact decrypted bytes before publishing a durable
  point. Credential and specific-operation policy are now acquired on every
  owner transaction (including exact receipt replay) and rechecked before
  commit, with KMS outside owner locks. The server provides the same
  direct-session/RBAC boundary as structured-data purge. The production host
  still must supply independent retention, secret-continuity, hold, and
  terminal physical work/traffic/write authorization and compose the service.
  Both data and settings purge now use the same durable retirement
  prerequisites: retired generation, no tenant intent, terminal exact-tenant
  delivery ledgers and no overlapping unresolved transition/journal claim.
  Admission is fenced through the queue transaction. Data purge also refuses
  unresolved physical-key reservations for the exact tenant/owner/namespace.
  Direct object/chunk allocation commits under current execution and namespace
  fences before provider I/O; a published replay allocates no new key. Ambiguous
  or interrupted direct writes retain their reservations until separately
  authenticated terminal evidence and observed absence are accepted by the
  host-only `artifact_data_direct_write_reconciliation` command. Its immutable
  receipt and abandonment commit atomically under owner locks; it issues no
  DELETE and no age, compensation or HEAD alone grants authority. The host
  verifier and independently authorized provider cleanup for visible bytes
  are not configured by default. Historical writers, snapshot/restore/provider effects and external process or
  traffic termination remain separate production gates. The server does not enable destructive operations merely
  because a KMS adapter exists. See the [settings recovery guide](docs/README.md#vault-transit-settings-recovery).
- The Modules owner now resolves reviewed dependencies through
  `ModuleControlPlane::review_artifact_dependencies` against a consistent
  snapshot of the exact installation scope. Only active, registered and
  currently trusted artifact releases are eligible; native slug collisions,
  yanked/quarantined/revoked releases, stale policy, and incompatible ABI or
  platform version are denied. The review binds exact immutable identities,
  their already frozen dependency closures, selection/admission/security/
  registry revisions, and the active composition revision/hash. The installer
  requires the review digest for new dependency-bearing admissions; the
  transaction re-solves and checks that digest under the active composition
  and sorted slug fences before persisting the graph, evidence and outbox.
  Exact committed replay still precedes current dependency checks. The
  `ModuleControlPlane::artifact_installer` factory composes the durable store
  with the host's registry, CAS, trust verifier and RBAC owner port. The
  tenant server initial-install entry now uses the authorized owner facade
  through a preview/confirm REST transport. The host-only
  `review_published_artifact_dependencies` derives an active marketplace
  release's exact OCI registry host, repository, manifest, descriptor and
  payload media type from the published contract and its pinned platform
  admission. Registry security/continuity use the executable payload digest,
  not the uploaded source checksum of a platform-built release. A listed
  release requires that exact review even with no dependencies; newly reviewed
  dependencies also bind their published contracts. Commit revalidates the
  same owner facts under the slug fences; unlisted trusted-owner admission is
  a distinct policy path, not a public marketplace fallback. Host egress
  allowlisting, exact deployment-selected trust/capability grants and
  reserved native slug checks are required by that entry. The request-bound
  owner authorizer holds identity before composition/slug fences, current
  role authority afterward and the credential deadline through commit.
  Exact scoped receipt recovery does not require current registry/verifier
  availability. Both host Admin Marketplace tabs now expose this tenant-only
  operator review, with exact confirmation and same-scope retry receipts;
  neither infers activation from admission. The separate host manage REST
  entry explicitly approves platform-scope releases through the same owner
  review and transaction-bound scope/actor authorization, never tenant RBAC
  or a browser-supplied scope. The separate governed platform lifecycle
  requires exact serving approval, complete tenant overlay visibility, preserved
  tenant withdrawals, and every applicable pool's candidate/predecessor smoke.
  Platform lifecycle events invalidate all tenant caches. Private registry
  access and mounted platform-specific verification remain open (see
  consolidation plan §3.2).
- Activation (including governed activation) and both rollback entrypoints
  now revalidate the exact frozen transitive lock under composition and sorted
  slug fences, using recorded owner verification evidence and current
  security. They reject replacement or shadowing that would break active
  dependents, while retaining an unaffected enabled tenant-local provider.
  The authenticated tenant activation/rollback paths now carry a request-bound
  operator authority into the same selection transaction and compare the
  target and every locked dependency with an immutable host deployment
  approval, including actual stored sandbox grants/limits and exact
  trust/capability/grant revisions. Missing policy denies new selection but
  does not suppress exact authorized receipts. Governed staging also checks
  direct authority under its checkpoint write fence and repeats policy at
  final activation. A bounded tenant-visible inventory exposes exact installation and tenant-intent
  revisions and retained predecessor identities without inferring observed
  runtime. Both Admins review governed activation, intent, retirement, inactive
  removal and direct rollback; active inherited platform rows permit tenant
  intent only. All transition writes use current host authorization.
  Deactivation and uninstall now inspect frozen transitive dependent locks
  across the affected platform/tenant scope rather than just the same-scope
  descriptor's direct slugs. Tenant enable/disable and tenant deactivation
  lock both potential serving candidates' graph closures and recheck their
  active identities after the lock wait. Revealing or enabling a candidate
  requires its current exact tenant-effective graph; removal or shadowing
  cannot strand an enabled dependent. A disabled or shadowed dependent
  does not constrain a tenant-only change, and an existing exact fallback
  can preserve a lock without authorizing new cross-scope admission.
  Inactive uninstall still protects the direct rollback predecessor.
  Authenticated tenant enable/disable, deactivation and inactive uninstall
  also lock the current direct operator and recheck its deadline at commit.
  Any newly effective selection (or fresh enable of the effective provider)
  must match current deployment approval for its exact root and dependency
  closure, using the execution owner's tenant-effective sandbox policy.
  Withdrawal without a new provider and inactive uninstall do not require
  deployment approval. Actor-bound exact receipts remain recoverable under
  current operator authority; a new first intent write consumes synthetic
  expected revision 1 by committing revision 2. The server's tenant release policy denies inherited platform fallback by
  default; a deployment operator can explicitly opt in to the exact tenant and
  release using `allow_platform_fallback`, subject to current effective grants.
  This cannot authorize platform-scope admission or activation. Cross-replica policy consistency, physical
  rollout/recovery, co-requisite/native policy and wider PostgreSQL races
  remain open.

- Alloy stage replay preserves the zero-grant sandbox evidence on PostgreSQL
  and SQLite by normalizing the `INTEGER` capability-grant count to the receipt's
  `i64` projection; the live migrated PostgreSQL owner fixture exposed the
  earlier INT4 decoding failure after a successful insert. The same fixture
  exercises the actual durable publication writer with a separate KMS-backed
  validation worker and mTLS verifier, including denied signing, explicit retry
  and exact published-catalog readback (see the registry-validation-worker README).
- External-prebuilt publication distinguishes the metadata attachment, OCI manifest, payload and finalized descriptor identities. Migration 000362 preserves old unbound stages as immutable history, requires complete OCI identity on new stages, and requires a claimed-job, exact reviewed-provenance platform-admission witness before validation passes. Source-unavailable declarations remain review history, not publication authority. The independent pull/verifier and marketplace approval boundaries remain distinct; the worker never turns an external artifact into a platform build attestation. Once an admission commits, its reviewed stage is consumed for new validation jobs. If the original claim expires before result settlement, both request and module lifecycle projections direct the operator to review and stage the same pinned artifact again. The owner rejects a fresh enqueue against the consumed stage, preserves the old admission and claim, and only after a fresh authorized stage permits a new job and independent pull/verification. No external re-publication, re-signing, or new attachment is required. A live job remains pollable, and an exact terminal result remains replayable.
- Registry validation gates require exact stage-owned pass events; stale generic remote attempts are retired under the request revision fence. Existing historical pass rows without that proof are not accepted as proof. The upload boundary exposes the exact current attachment generation from the immutable receipt, including same-digest reuploads (migration 000345). All three staging owners and their publication, validation, admission and promotion readers now require the latest committed stage of that exact generation. Author-signature evidence now binds its immutable fingerprint and replay receipt to the exact attachment generation (migration 000346); historical signatures without a generation cannot satisfy current validation, publication or contract assembly. Build-service attestation and platform admission now require the exact attachment and stage revisions, matching immutable OCI identities and receipt fingerprints (migration 000347). Prior admissions remain immutable and published releases select the admitted contract by its recorded evidence digest. Owner-stage pass events and marketplace approval now bind the exact attachment and committed stage revision; a stale or unbound pass projects as blocked and cannot implicitly waive review. Migration 000348 protects immutable staging receipts and the transaction-local approval. Review replay checks current authority and the original approval digest; historical releases remain readable without treating unbound approvals as fresh receipts. Validation job claim/terminal replay identity and runner-download authority still require review.

- An exact direct-predecessor native Recovery can be prepared without
  interrupting the currently observed process's renewable serving lease.
  Preparation alone cannot stop the incumbent or activate the retained
  artifact. The Modules owner can persist a separate, bounded Recovery stop
  decision bound to the retained artifact and live incumbent PID. Its host
  authorizer defaults to deny. The installer can verify independently
  provisioned operator and retained-artifact rehearsal signatures; it does
  not generate them. The update-only supervisor cannot dispatch this grant.
  Native Recovery dispatch, clean exit, launch, and traffic cutover remain pending.

- In a single-node native monolith update, the observed first-install
  process may renew an existing Active lease while its exact replacement is
  prepared. An initial preparation failure does not withdraw that lease.
  Losing the old process during staging clears observed readiness, not the
  candidate selection. This is not a replacement start or rollback path:
  the drain journal now requires a separate, durable, exact maintenance
  decision (migration 000325) under the current security epoch. Neither
  prepared bytes nor the drain-only credential can create that decision.
  The controller can dispatch an already approved stop once to a separately
  authenticated supervisor, with a non-renewable window of at most 15 seconds.
  The host-side authorizer still defaults to deny; the stock installer has
  no production maintenance evidence provider. Modules now separates
  successor launch authorization (migration 000326) from the stop journal.
  It requires the exact committed stop, unchanged owner state and epoch, and
  verified signed successor evidence. The execution-only native RPC issues
  at most one bounded dispatch for that decision; it cannot be renewed or
  replayed by another supervisor. The stock launcher does not consume the
  dispatch yet; worker and traffic gates remain closed.

- Standalone snapshot restore cleanup now has a durable, separately authorized
  inventory/abandonment decision and explicit resumable provider cleanup with
  an immutable logical absence observation. Production quiescence verification,
  external storage-deployment attestation and physical reclamation guarantees
  remain open. The host verifier now receives the actual runtime before
  deletion; Unix Local exact-path checks and directory sync are implemented.
  Terminal cancellation and exact hold release are implemented behind an
  independently verified, default-deny completion port. No automatic worker
  is enabled.

- Native composition intake has no production host adapter or worker claim.
  It is not a signed build or activation, and the promoted-module worker
  does not read it.

- Direct private object uploads, upload chunks, snapshot copies and restore
  copies now reserve never-reused physical keys before writing bytes. Snapshot
  intents bind immutable source and destination namespace/key identities;
  only their monotonic intent -> staging -> committed lifecycle may change.
  Snapshot collection and object GC retire registered keys before external
  deletion, and only retired identities make a missing object safe to treat as
  a completed delete. Migration 000230 backfills surviving object, operation,
  chunk, GC-candidate, snapshot and copy-intent evidence and aborts on
  conflicting or reused historical keys. Migration 000231 makes copy-intent
  identity append-only and enforces its monotonic lifecycle. Historical keys
  with no surviving metadata evidence cannot be reconstructed and still
  require offline recovery. Namespace object migration reserves and publishes through
  the same ledger (migration 000232); pending copies retain reserved keys and
  require active source identity. Published CAS physical-generation cutover and
  external in-flight writer fencing remain pending.
- Published CAS staging uses create-only writes, validates the exact canonical
  staging identity before publish/discard, and rechecks the bytes buffered by
  file staging. Legacy inventory rejects noncanonical digest paths. Migration
  000233 seals digest revision history and establishes the permanent unique
  active-generation ledger. The explicit owner generation store reserves a
  one-shot stage identity, verifies bytes and publishes/reads through the
  active mapping. Migration 000235 binds its GC marks and claims to exact
  generation UUIDs; the explicit generation reconciliation path retires a
  published key in the claim transaction and retries only that retired key.
  Digest-only deletion and inventory remain rejected in generation mode.
  Legacy GC cannot claim active generations or complete generation claims;
  its stalled digest-path claims still require offline reconciliation.
  Ordinary publication and the production worker remain on the legacy CAS
  composition. Migration 000236 adds permanent per-generation legacy copy
  attempts and a single immutable verified receipt per digest. The explicit
  owner generation store can prepare a digest by copying and rehashing its
  legacy bytes into a fresh reserved key; it cannot publish or collect that
  key. Replay rehashes both source and selected target. A failed create
  remains reserved; never retry the key or treat AlreadyExists as ownership.
  Migration 000237 introduces a permanent storage cutover phase row and an
  explicit owner maintenance command to start an irreversible database drain.
  New publication reservations, GC claims and node claim identities are
  rejected once draining starts; existing durable admissions can settle.
  Only empty persisted admission sets allow database-drained confirmation.
  Migration 000238 adds permanent attempt receipts for owner-composed
  legacy published-key PUT/DELETE. The phase fence admits a fresh UUID before
  dispatch; terminal responses settle the exact receipt, unknown outcomes
  remain unresolved and block database-drained confirmation. The production
  node agent now uses a read-only CAS adapter. Migration 000239 permanently
  binds new effects to a lazily registered owner-composition UUID and its
  pinned legacy epoch. Drain rejects fresh registrations and stale effects;
  only the original composition can settle its exact admitted permit. Older
  receipts remain unattributed and unresolved ones still block drain.
  Migration 000240 adds immutable effect-specific maintenance reconciliation
  receipts bound to the exact drain and worker/epoch identity, with unique
  evidence UUID/digest and attestor UUID. Exact replay is supported; terminal
  return and reconciliation are mutually exclusive. No fabricated provider
  outcome is recorded. The trusted caller must independently verify and retain
  external evidence; no production verifier or transport is wired.
  Migration 000241 adds permanent worker shutdown acknowledgements bound
  to the exact registered worker and drain. A clone-shared local gate closes
  published-key admission, a live permit blocks acknowledgement, and SQL
  requires all worker-attributed effects to settle. The server maintenance
  loop attempts acknowledgement at its graceful exit; failures remain
  unacknowledged. Historical/crashed compositions and other host shutdown
  paths require separate trusted offline attestation with exact registration,
  unique evidence UUID/digest and attestor. No production verifier is wired.
  Counts and keyset
  inventory are separate from SQL admission drain status.
  Migration 000242 adds an immutable deployment credential-fence manifest
  commitment and distinct external attestation for the exact drain. The
  manifest covers all legacy published-key mutation paths across all
  storage targets, shared principals, credential reissuance, presigned
  URLs and generation separation. A receipt is trusted offline evidence,
  not a live provider/OS denial or proof of quiescence. The
  [AWS S3 operator tool](../../utils/rustok-storage/scripts/README.md#aws-s3-cas-credential-fence-maintenance-only)
  supports reviewed explicit policy application, immutable IAM RoleId
  generation-writer fencing and trust-policy readback for supported buckets. The generation owner can use a separate generation
  client without fallback to legacy storage. Other targets, credential
  reissuance, privileged policy changes and independent live verification
  remain deployment gates; no serving activation is wired.
  Migration 000301 adds permanent drain/plan-bound principal identity commitments
  and irreversible local retirement; no credential issuance or provider revocation.
  Migration 000302 adds one-shot generation credential reservations and
  independent no-live-credential settlement facts. Migration 000303 adds an
  owner-only one-shot provider dispatch/return journal and maintenance broker
  port and a concrete offline AWS STS adapter with immutable RoleId/issuer
  readback, same-account S3 owner-scoped 900-second sessions and no retry. No serving composition
  or provider-side exclusive issuer enforcement is wired.
  This is not a fleet census or external quiescence: old binaries with direct
  storage access, direct storage clients and unbound constructors
  are not fenced by this journal. Fleet drain, frozen complete inventory,
  final re-verification, coordinated activation, legacy cleanup and reserved
  orphan reconciliation remain pending. The migration starts in legacy and
  does not invoke the drain. Migration and regression sources are unrun.

Migration preflight now shares `rustok-core::MigrationSafetyAssessment` with
schema tooling. Automatic admission checks that fact, settings protection and
owner denials through one receipt predicate; transition and data-upgrade
consumers cannot override it with a mode projection. The coordinator binds the
receipt to the exact operation/module. Native digest-bound phase authorization,
observed schema evidence and complete production migration/recovery wiring
remain pending; a supplied-operation summary is not that authority.

Owner-level and bounded SQLite/local-storage evidence does not establish
production readiness. The documented implementation and operational gaps include:

- Server SQL capability effects now recheck exact active installation and
  durable grants under the existing platform/tenant activation locks in the
  effect transaction. Exact release quarantine/revocation and security revision
  are also fenced, including implicit clear and quarantine/clear ABA.
  Independent monotonic registry release authority fences publication, yank,
  unyank and availability ABA for the root and entire serving artifact closure.
  Migration 000098 moves PostgreSQL registry fence admission to a BEFORE guard
  with the canonical advisory gate and nonblocking late acquisition; the
  AFTER trigger only advances the witness. Coordinated writer cutover and
  PostgreSQL contention verification remain required.
  Artifact scope selection generations fence lifecycle ABA on the exact
  serving closure. Migration 000095 requires coordinated writer/reader
  cutover. Mixed native/artifact serving closures also fence tenant lifecycle
  revision and optional override intent. The verified active composition
  revision/hash is captured with the serving policy and checked under the
  owner row lock in the SQL effect transaction. Serving closures bind and
  transactionally revalidate converged deployment ledger evidence. Full effective-policy,
  HTTP channel context is now evaluated and fenced by the existing Channel generation.
  Operational artifact serving maintenance now captures and fences the durable
  Modules-owned revision (migration 000097); operator transport/authorization
  composition and native serving are still open.
  Deferred/background channel context, continuous node liveness,
  Cross-owner ordering now aligns the inspected credential/composition/role and lifecycle cursor/slug paths; the full lock audit and external-effect fencing remain open; see the
  [SQL capability authority contract](./docs/README.md#sql-capability-effect-authority).
  Source regressions and compilation/concurrent PostgreSQL evidence remain unrun.

- Sealed artifact subscription intake is now source-wired through the existing durable queue
  with original-envelope dedupe and unchanged root representation. Two new definitions are
  uncompiled/unrun; actual backend exact/wildcard delivery, worker/restart and transport recovery
  remain open. See the [intake API](CRATE_API.md#sealed-artifact-subscription-intake-2026-11-01-source-only).

- The new delivery and settings claim fences require a coordinated stop of old
  workers and static lifecycle/settings writers before migrations `000092` and
  `000093`. Legacy active static claims must be reconciled first. Mixed-version
  operation and automatic downgrade are unsafe. Aggregate claim ownership is
  now explicitly separated between journal and settings; this change and its
  tests remain uncompiled and unverified. Lifecycle aggregate heartbeat and
  advance now lock before evaluating PostgreSQL lease expiry; real lock-wait
  verification is still required. Rust tests and PostgreSQL/RLS, crash and
  concurrent-reclaim verification are still required.
- Scoped OCI admission and executor-readiness identity changes require
  PostgreSQL migration, RLS, and concurrent-admission verification before
  production use.
- Static settings numeric bounds are represented by `f64`; comparisons against
  integer documents do not round the integer. Integer schemas reject bounds with
  absolute value at least 2^53 because those inputs may already have been rounded.
  This conservatively rejects even exactly representable large boundaries; an exact
  schema-boundary representation remains a contract change. Rust tests for the
  current comparison and schema guard need execution.
- Static settings writes conservatively reject detected unresolved transitions
  with a predecessor, but exact release schemas and an atomic fence covering
  static rollouts are missing. Installer seed enables use compiled schemas
  from the selected distribution and fail closed on missing evidence.
  Recovery and retry paths need production evidence.
- Server-composed `platform.data.objects` now uses the SQL capability effect
  fence for object metadata, receipts, upload-session/chunk transitions and
  replay paths; object-read output is revalidated after storage fetch, and
  active namespace migration holds block object reads/writes and upload-session
  transitions. Chunk bytes are staged before opening the owner transaction.
  Physical object-store bytes remain outside SQL transactions, so artifact-data object
  migration and the physical namespace cutover still need production
  fleet/job/write/recovery/retention fences, actual migration-object copy
  publication, PostgreSQL crash/race evidence, a separate full-manifest
  serving cutover, ambiguous-outcome reconciliation and safe orphan collection.
- Structured namespace purge requires a direct operator's transaction-bound
  credential, live RBAC/module policy and admitted grant ceiling, acquired before
  installation locks and receipt reads. Every commit checks the credential
  deadline, including exact replay; retention and operational drain remain open.
- Post-purge recovery and structured copy still need production policy and host
  transport composition, lifecycle outbox facts, whole-operation source
  retention, full-snapshot verification, and production hold/fleet fences.
- Static settings rows do not yet persist the exact schema digest and the
  `not_applicable`/`ready`/`migration_required` state.
- Production secret management/revocation and value-use authorization remain
  open; stateless MCP runtime verification is pending.
- Artifact Schedule materialization uses per-binding bounded misfire pages and
  durable overlap checks. A quarantined or retired winning installation does
  not restore a lower-scope schedule. Queue and Forbid serialize durable
  running claims per exact tenant, installation and binding digest across
  replicas; Allow permits concurrent claims. Forbid also prevents additional
  materialization while durable work is active. None of these guarantees
  physical execution has stopped after lease expiry. UTC-ordered bounded time
  pages preserve repeated-hour slots and omit nonexistent local times.
  Verify guest dispatch and revocation with production workers separately
  from server policy composition.
- Maintenance verification RPCs have bounded client deadlines and do not
  serialize readiness behind verification. A tick can still process several
  slow candidates sequentially. Current-policy reverification trusts the
  configured owner and verifier revisions; no independent durable newest
  policy authority prevents a jointly stale deployment from re-verifying under
  earlier policy evidence. Policy rollback semantics need an owner decision.
- The static distribution build worker owner and mTLS executor service exist,
  but no production host composition of its worker authorizer and dispatch
  loop is registered. The lease owner tests do not establish deployable
  execution authority or production rollout readiness.
- Static release admission/revocation require transaction-bound host authority
  and a final authority check, including idempotent replay. Bootstrap
  admission uses exact signed evidence and a database-clock validity window.
  Production authorizer composition is not established by owner tests.
- Rollout and recovery now use the exact observed serving predecessor frozen
  at transition, not the admission-time lineage hint. Revocation settles an
  in-flight transition whose release snapshot can no longer converge;
  nullable heads cannot reset rollout identity or first-install authority.
  These database fences do not prove physical process quiescence. Reconciliation
  of an interrupted native maintenance/Recovery chain and sustained Recovery
  serving cutover, and reapproval of a stale unselected admission remain
  production safety work.
- Native Update/Recovery stop and launch decisions recheck authorization and
  bounded deadlines at commit, including dispatch and boot settlement.
  Historical exit proof requires the exact authenticated dispatch context,
  but a durable receipt does not itself measure a process or establish
  application readiness.
- Native worker, traffic and ingress decisions likewise recheck authority,
  the exact persisted receipt and live deadline before commit. One-use
  consumption, dispatch and observation settlement deny rewritten receipts
  and expired windows. Native serving authorization, continuity, renewal
  and Update activation now recheck exact durable evidence and original
  lease deadlines after storage/outbox work. The owner now has separate
  healthy Recovery serving, exact host continuity, renewable generations
  and atomic retained-release activation gates over the same durable state,
  with the Recovery journal bound to post-activation continuity. Sustained
  Recovery uses independently signed installer commands, distinct execution
  mTLS and Recovery control-frame/agent supervision. Temporary Recovery
  runtime grants still do not perform activation, and the opt-in Recovery
  serving lease must be acknowledged and renewed before activation.
- Release-safety closure still needs the release-admission installer and update
  coordinator, admission/recovery reconcilers and executor prefetch/readiness,
  authenticated outside-candidate deployment/process supervision, singular
  static publisher/rollout identity, operations-tool fleet coordination, and
  complete retention collection.

The [owner documentation](./docs/README.md) and
[implementation plan](./docs/implementation-plan.md) track the current boundaries
and evidence. These items must not be presented as production-ready until their
owner contracts, runtime composition, and production evidence are complete.

See the [local documentation](./docs/README.md).

Deployment reconciliation and migration checkpoints now share the platform slug
ordering: reconciliation fences all target slugs before readiness state, uses
read-only identity locks compatible with PostgreSQL FK KEY SHARE, and rechecks
all target identities before convergence. Forward assignment work precedes
monitoring claims on the same node; lease issuance, heartbeat and report
settlement verify exact persisted state, authority and original deadlines.
Dynamic claim/replay and heartbeat receipts expose a final database issue
sample and a bounded remaining window for conservative node-local deadlines.
Authorized replacement of a provably stale in-flight desired set now
fences old/new slugs, atomically settles the old failure and records fresh
desired work, preserves the observed predecessor and old claim history, and
allocates monotonically from retained reconciliation history. Stock healthy/
active monitoring now refreshes exact readiness without promoting a phase,
rotates claims and records unavailable checks after a bounded retry. Physical
worker drain and external-effect fencing remain implementation gaps. The initial lock-order remediation is source-only;
registry platform trigger entry is fenced by migration 000098. Migration 000099
also rejects contended late release/request and publication/yank/unyank receipt
FK parent acquisition (PostgreSQL 55P03). Retry from a new transaction; broader
FK/receipt ordering and PostgreSQL runtime verification remain open.

Registry command settlement migration 000351 verifies the original effect
of create, yank/unyank, owner transfer, enqueue and stage-report receipts and
rejects mutation, deletion and replacement of their history. New validation
attempts advance the request revision even in recovery; observation of an
existing job retains the reviewed revision. Legacy enqueue revisions remain
unknown. Reported stage and receipted job identities are retained. SQLite
receipt/REPLACE regression is authored; cumulative PostgreSQL and adapter
runtime verification remain pending.

Registry validation request-first locking and migration 000100 extend the
nonblocking FK admission boundary to review/validation/evidence receipts,
request staging, admissions, release artifacts and owner transfer receipts.
PostgreSQL contention and migration verification remain pending; the broader
Auth/RBAC and cross-owner FK order is not certified.

Security-state operations now acquire platform slug and (for quarantine/revoke)
the exclusive security epoch before reserving a new operation receipt. Exact
replay still requires current host authorization, but does not advance or
lock the epoch. PostgreSQL reserves the epoch relation in ROW EXCLUSIVE NOWAIT
for advancing writers and ROW SHARE NOWAIT for commit readers before the row
lock; this prevents late relation-mode upgrades while preserving normal epoch
row serialization. The PostgreSQL lock-order regression is authored, unrun;
global deadlock freedom is not established.

Migration 000106 adds a PostgreSQL nonwaiting transaction advisory gate for
each global artifact-security receipt UUID, including ordinary INSERT,
UPDATE and DELETE. New reservations take the receipt relation write mode
with NOWAIT after the epoch (if needed); replay reads take ACCESS SHARE
NOWAIT without taking the epoch. A busy key aborts the statement (55P03);
roll back the entire owner transaction before retrying. SQLite keeps its
serialized writer. This does not protect arbitrary explicit tuple locks,
privileged DDL or other receipt tables. Drain old writers for cutover;
source contention regressions are authored, not executed.

Registry continuity witness migration 000101 protects permanent identities and
strict integer successors from direct SQL resets or deletion (including SQLite
replacement). SQLite also rejects release replacement by primary key,
slug/version or explicit rowid, and rejects rowid changes on releases and
witnesses, so implicit deletes cannot bypass the continuity trigger or destroy
receipts. PostgreSQL release triggers fail rather than wait for contended
activation/witness relation locks or an existing witness row. This is a DML
integrity fence, not protection against privileged DDL or database restoration.
Migration `m20261201_000218_require_registry_witness_effect` requires actual platform
fence birth and registry witness advancement to succeed in the same statement
as a release change. PostgreSQL verifies the returned successor and rejects
active RLS on the fence/witness tables; SQLite verifies affected witness rows
and required row existence. Missing live release witnesses block cutover;
no historical repair or reseeding is attempted. Source regressions are unrun.

Migration `m20261201_000220_fence_all_activation_scopes` closes late PostgreSQL activation relation/row waits and
raw tenant fence birth/update outside the platform slug gate. Canonical
advisory serialization remains blocking, but the eventual UPSERT relation
and existing tuple are reserved with NOWAIT and incomplete RLS visibility
denies. Roll back the entire transaction on contention; drain old writers
for rollout. SQLite unchanged. Source regression unrun.

Security epoch migration 000102 protects the existing singleton from ordinary
SQL deletion, replacement, reset, skipped successors and metadata-only changes.
Exact no-op updates remain legal for SQLite writer admission. The baseline is
validated, not recreated; privileged DDL and restore are outside the fence.
SQLite and opt-in PostgreSQL regressions are authored, unrun.

### Lifecycle cursor continuity integrity

The tenant `module.lifecycle` cursor is durable security authority, not
disposable consumer progress. The Modules migration prevents ordinary DML
from deleting, replacing, moving or resetting that cursor, including SQLite
implicit REPLACE deletes through rowid or alternate UUID representations.
New lifecycle cursors start at zero with no digest; existing legacy
sequence-zero digests are preserved. An advance requires the exact next
integer sequence and a different valid digest. Exact no-op writes remain
legal. PostgreSQL TRUNCATE is rejected for the cursor table because it would
bypass per-row history; other consumers retain normal row mutation semantics.
Install with old writers drained, validate existing rows and reject
inconsistent identity/sequence evidence rather than reconstruct history.
Lifecycle cursors persist even after tenant removal; do not reuse tenant IDs.
The owner cursor remains the source of truth. No new generation table.
This does not couple direct tenant_modules edits to the cursor or prove that
a manually supplied successor digest describes the current policy; the
existing content observation remains necessary. Privileged DDL, restores
and pre-cutover lost history are not covered. Source regressions unrun.

### Exact durable security epoch advancement

Security epoch advancement now requires a transaction-capable connection: the owner reserves the exclusive singleton fence, observes the predecessor, and validates both UPDATE RETURNING and the persisted exact successor, reason and storage-normalized timestamp before committing its transaction/savepoint. A suppressed or rewritten effect rolls back the attempted advancement; enclosing quarantine/revocation transactions must still roll back on error. SQLite's shared and exclusive fence reserve the writer with a zero-row UPDATE, avoiding row-trigger effects during validation. PostgreSQL retains READ COMMITTED, complete visibility, NOWAIT relation admission and intentionally blocking canonical singleton row serialization. Source regressions cover SQLite and opt-in PostgreSQL; execution remains pending. This does not prove the registry/activation/RBAC/Outbox cross-owner lock hierarchy.

### Module build delivery settlement

The isolated build dispatcher acknowledges only a persisted terminal result or
an exact completed owner record revalidated against its request and result
digest. A live execution claim is not settlement evidence and leaves the
broker delivery pending. Claim acquisition and completion use the database
wall clock after row admission, preserving fractional lease precision on
SQLite. Expiry never grants another execution; the exact original claim may settle late.
Queue replay, claim and result reads verify the semantic request digest,
project, attempt, idempotency and tenant identity against the stored row.
Terminal replay validates the persisted result, retained settlement claim UUID and exact original revision. Migration 000353 transfers the existing running claim to the completed row, prohibits ordinary rewrites/deletion and rejects PostgreSQL TRUNCATE. The owner rechecks exact persisted state before the completion event. Historical completed rows without the original UUID retain their validated result but cannot certify claim replay.
Tenant predicates are explicit independently of PostgreSQL RLS.
The owner exposes a trusted read-only global obligation inventory with explicit
queued, live-claim, expired-claim, completed and invalid-evidence classifications.
It refuses partial visibility under PostgreSQL RLS and refuses a truncated
result (caller budget 1..=4096 rows). The inventory exposes the matching execution fence digest when available, never the claim token or payload.
The diagnostic is point-in-time only. Separate request-ID keyset pages and exact tenant/request lookup remain available once immutable history exceeds the total settlement budget; the selected operations CLI exposes these reads without worker or broker authority. The separate trusted owner entry point
`verify_global_settlement_in_tx` checks the same exact inventory in 256-row
keyset pages (with one lookahead row) under one transaction-bound write fence.
The offline caller's explicit total budget is 1..=1,000,000 rows, independent
of the 4096-row diagnostic cap; it is never increased automatically.
PostgreSQL EXCLUSIVE NOWAIT relation admission
excludes row-locking readers and writers, then checks READ COMMITTED and full
RLS visibility; SQLite reserves its writer with a zero-row UPDATE. Any
nonterminal or invalid record, lock conflict, or incomplete inventory blocks
settlement. The coordinator must acquire this fence before queue row locks,
retain it through its own commit, avoid subsequent queue mutations, and roll
back on any error. The server offline preflight and historical adoption
manifests use the same owner budget. This grants no independent broker
acknowledgement or WAL checkpoint authority; an actual multi-owner offline
handover still requires end-to-end deployment evidence. Scanning time grows
with history; more than 1,000,000 rows require a separately reviewed strategy.

Modules collection completion now requires HEAD NotFound after an accepted
DELETE for CAS, object GC and snapshot collection. Exact claim authority and
legacy no-retry behavior remain unchanged; see the owner documentation.

Restore logical cleanup now reserves one permanent per-key DELETE effect in
the owner database before dispatch. A missing return blocks observation and
hold release; external reconciliation of uncertain deletes and distributed
version-specific AWS maintenance remain incomplete.

Uncertain logical DELETE operations can now be settled by an independently verified
terminal-effect attestation without recording a provider return or allowing
resubmission. The host verifier remains default-deny and is not composed in
production; distributed physical-version execution remains incomplete.

The Modules owner exposes default-deny admission and independent settlement
for exact AWS physical version effects after logical restore absence.
A permanent global version identity and per-restore pending gate prevent
cooperating executors from resubmitting. Production dispatch integration and
provider evidence authentication remain open.

The owner version broker consumes a reviewed plan and pinned AWS/Python
installation, commits single-use admission, then requests attempt-bound
temporary credentials from a concrete one-shot STS issuer, independently
authorized by a default-deny host policy. Python only inspects;
Rust alone submits the exact version DELETE and validates acknowledgement and
expected absence. Its return is not settlement. The exact STS request digest is committed with admission. The session
policy explicitly denies other actions/resources/versions; bucket metadata
inspection remains bucket-wide, no payload reads. Production verifier,
IAM deployment/administrator isolation and process containment remain open.

Modules now imports the complete independently attested sealed inventory
in one immutable global transaction. Every filename hash consumes its
physical identity even for partial or receipt-only records. New physical
dispatch and S3 finalization fail closed before import. Import never settles
old effects or grants credentials. Production completeness attestation,
owner-only database/credential isolation and provider verification remain
open. Direct CLI apply is removed; old binaries still require IAM exclusion.

The AWS generation and restore maintenance adapters share a Linux-only
bounded subprocess transport using the canonical `rustok-runtime` native
child owner. The original OS handle is retained before async pipe setup;
every invocation has a private process group and a pre-exec parent-death
signal for its direct tool. Expected leader exit is insufficient when
executing group members remain: force cleanup and reject the response.
Leader observation runs concurrently with bounded stdin/stdout so an
inherited open pipe cannot hide group failure until the outer deadline.
Error, cancellation and timeout retain exact ownership for forced
settlement or the prestarted independent abandonment reaper. No forced exit,
late output or uncertain cleanup establishes success. Forked or escaped
descendants and provider effects after abrupt host failure still require
independent deployment containment, credential revocation and provider
evidence.

The concrete restore STS issuer requires the reviewed S3 writer-fence plan.
It binds the exact restore selection, role ARN/ID/trust, additive Denies and
canonical fence digest before admission, then checks the entire live bucket
policy before and after AssumeRole. Bootstrap requires read-only
GetBucketPolicy on the target bucket. Policy drift consumes admission without
dispatch. Canonical fence JSON is restricted to printable ASCII and integers;
unsupported representations fail closed. Readback is not independent proof
of propagation, administrator exclusion or retirement of old credentials.
The independent authorizer remains mandatory.

Storage IAM identity purposes are now globally permanent in the owner DB.
Migration imports existing legacy/generation identity commitments, including
retired registrations, and mirrors subsequent registrations atomically.
Concrete AWS generation issuance claims a distinct generation issuer;
restore admission binds distinct restore cleanup/issuer roles in its
transaction. All use the same canonical account/immutable-role-ID digest.
The registry is a non-serving classification, not provider authorization,
retirement, or revocation. Pre-migration unrecorded issuer identities and
noncanonical historical commitments require independently authenticated
inventory; older binaries and external STS clients must remain fenced.
A recreated role is a new immutable identity, not authorization to replace
an existing reviewed ARN/RoleId fence or to inherit prior permissions.

Before either concrete AWS credential broker may issue a session, the
owner must import one independently authenticated complete historical IAM
inventory. Entries bind canonical account and immutable RoleId, purpose,
and explicit dispatch eligibility; legacy and retired historical roles
must be ineligible. All pre-existing purpose rows must be covered exactly.
The immutable manifest and eligible role map commit atomically with any
missing historical purpose claims. New roles are not automatically allowed.
An offline independently authenticated append-only change can admit a never
classified immutable RoleId before CAS registration or irrevocably revoke
an eligible role. Existing history cannot be overwritten or promoted.
Exact evidence replay reauthorizes but does not reactivate a revoked role. The host authorizer must
verify complete historical deployments, prior issuer sessions and canonical
identity commitments, including roles absent from previous journals.
Noncanonical or conflicting historical records fail closed and require
independent remediation. The generic credential provider entry is test-only;
production uses the concrete AWS adapter. This inventory is not evidence of
provider-side revocation or quiescence. No AWS policies are changed by import.
Historical purpose claims can be reused by an exact later CAS registration;
the mirror rejects different purposes without modifying the original claim.
History import fences concurrent registration and retirement writers, and
dispatch eligibility checks reject subsequently retired CAS identities and
incomplete PostgreSQL row visibility. CAS rechecks both immutable roles
in its durable dispatch and response transactions; a globally denied but
locally valid response is uncertain and its secret is not returned. Restore
rechecks both roles before handing the returned session to its executor.
The append-only change ledger serializes PostgreSQL admission readers
against change writers, and change writers against CAS registration and
retirement. A new admission must insert a new purpose; it cannot adopt a
concurrent claim or reuse the original historical seal's evidence ID.
SQLite owner write transactions fail on stale snapshot upgrades. A separate replacement admission and permanent revoke
do not alter AWS. Already admitted provider requests and delivered sessions
require independent AWS fencing and reconciliation. Replacement roles still
need exact provider plans, drain-bound CAS registration where applicable,
and a deployment-owned independent production verifier.

The owner now provides `AwsStoragePrincipalEvidenceVerifier`, a concrete
Ed25519 decision verifier for both history import and role changes. The
deployment pins the independent attestor UUID, installation UUID and public
key; the private key and AWS review credentials never enter the owner.
The signed compact JSON array is domain-separated by
`rustok.storage.aws-principal-review.v1` and binds deployment, attestor,
evidence ID, operation kind, exact canonical request digest, exact review
bytes digest, issue and expiration Unix seconds. Validity is at most 900
seconds, with no future-time tolerance; verification repeats in the owner
authorization call. Both historical import and incremental changes acquire
the same registry writer fence before invoking independent authorization;
invalid incremental input is rejected before invoking the reviewer. History order is normalized by immutable identity,
whereas any change in role, purpose or eligibility changes the request hash.
The independent reviewer must retain the signed decision and exact review
bytes in its evidence store and sign only after completing the actual
AWS and historical checks. This adapter authenticates that decision, not
live AWS state; a concrete independent AWS evidence collector/reviewer and
deployment trust-root provisioning remain required. No signing key, IAM
readback-only fallback or caller-selected trust root is supplied by the owner.

An independent, read-only current-account IAM observation collector is
available in `rustok-storage/scripts/aws-iam-principal-inventory.py`.
It pins the CLI and reviewer identity, consumes all service pages, verifies
managed policy references and default versions, and rejects observed drift
between two reads. Its exact output is an unsigned evidence input, never an
admission decision. Historical completeness, effective access, external
administration, prior-session exclusion, multi-account coverage and
production signing remain independent review obligations. See the storage
script README for deployment requirements and bounded failure behavior.

Historical STS observations can now be derived offline from explicitly
committed CloudTrail gzip log selections using
`rustok-storage/scripts/aws-cloudtrail-sts-observation.py`. The report
correlates immutable role IDs and hashed access-key identities, rejects
conflicting duplicate events, and records unresolved issuance, observed
use and expiration gaps without exporting session tokens. Local byte
commitments do not establish AWS archive authenticity or complete
historical coverage. Independently verify original AWS digest chains,
trail configuration and account/region/time coverage before any signed
decision; no automatic revocation or admission follows from this report.

The offline ordinary CloudTrail chain verifier
(`rustok-storage/scripts/aws-cloudtrail-digest-chain.py`) checks exact
AWS RSA signatures against independently pinned regional public keys,
predecessor locations/hashes, contiguous delivery intervals and every
referenced uncompressed log hash. Its report binds the exact compressed
log selection for historical STS analysis. The supported scope is one
ordinary continuous account/region/trail chain; starting/restarted chains,
backfill and missing objects fail closed. Original S3 provenance, backfill
and event-time coverage, historical completeness, effective authorization
and session revocation remain independent review requirements. The report
never authorizes admission or proves provider quiescence.
