# `rustok-modules` crate API

The Modules owner uses the Events transactional writer. Independently
compiled control-plane processes default to the Outbox publisher and reject a
database with an unretired Iggy journal. Opt into the Events Iggy publisher
with the `iggy-publisher` Cargo feature only for a deployment already admitted
to that route. A host-provided writer remains authoritative.

`rustok-modules` is the platform-owned control plane for module artifact identity,
marketplace publication, admission, installation, lifecycle, static distribution,
and effective tenant policy. This file is the crate-level contract included in
its root Rust documentation. The implementation modules remain private unless
explicitly listed below or re-exported from `src/lib.rs`.

## Public Modules

The explicit public modules are:

- `module` and `migrations`;
- `data_backfill`, `data_copier`, `data_object_migration`,
  `data_post_purge_recovery`, `data_snapshot_intents`,
  `data_snapshot_readiness`, and `data_upgrade`;
- `executor_readiness`, `external_prebuilt_ingress`, `oci_admission`,
  `operations_tool`, `operator`, `queue_drain`, `source_object`, and
  `static_settings_translation_read`.

The `gc` and `wave_rollout` modules, their re-exports, and
`InMemoryArtifactBlobStore` are available only under the `test-support`
feature: they are test doubles/design models, not production services, and
must never be composed as durable owners.

`ModulesModule` is also re-exported at the crate root.

The crate root currently re-exports roughly one thousand names so that
in-workspace consumers (hosts, workers, sibling module crates) can name owner
types without deep module paths. That breadth is a workspace convenience, not
the supported contract. The supported composition surface is
`ModuleControlPlane`, the owner subservices derived from it, the public
modules listed above, and the primary types and operations below. Any other
root re-export is workspace-internal in practice and may be renamed, moved,
or withdrawn when the surface is curated down; consumers must not treat
unlisted re-exports as stable API.

Hosts compose one `ModuleControlPlane` per process/database (typically
behind an `Arc`) and derive owner subservices from it per operation; the
facade itself is a cheap handle over the shared connection pool and
`ControlPlaneInfrastructure`, so per-request construction is unnecessary
and makes injected clock/ID/event-writer infrastructure request-dependent.

## Primary Public Types and Operations

The immutable artifact declaration and validation vocabulary is defined by
[`rustok-modules-ports`](ports/README.md); the native service facade
re-exports those same types for composition. Consumers of declarations alone
should import the defining package. Publication, installation, build and
policy decisions remain with the selected control-plane service.


- `NativeReleaseInstallRegistry::approve` / `revoke` are trusted deployment
  operator operations on one immutable actor/target/build/admission/digest
  review with database-clock expiry and one-way withdrawal; no worker
  grant implies installation permission. `ModuleControlPlane::native_release_installation`
  creates `NativeReleaseInstallService`. Its `prepare` resolves the actual
  admission and durable bundle intent, checks the source/serving base and
  historic build lease identity (not a live builder lease), re-verifies the
  exact signed server, executable layers, build/test evidence and complete
  manifest under the live grant and its conservative database-clock deadline,
  then rechecks the independent grant before yielding a sealed selection.
  An unresponsive verifier cannot hold preflight open after withdrawal or
  expiry. `check_current` takes only
  the sealed selection before additional consumer actions. The serializable
  binding is descriptive. `stage_executables` additionally requires the sealed
  selection and an existing root matching the target UUID. It reads exact
  digest-pinned server/companion bytes through `NativeReleaseExecutableReader`,
  bounds and hashes every download, monitors the live independent grant
  and its database-clock expiry even during a stalled transfer, rechecks
  authority before publishing into the existing deployment cache, and
  revalidates exact cached bytes.
  `materialize_selected_roles` then requires the entire verified cache, the
  same exact target and sealed selection; uses the signed payload digest and
  installation UUID as the existing runtime bundle and operation coordinates,
  and only independently reviewed role artifact digests. It rechecks current
  authority around each local copy and rereads every exact role and journal
  before returning the existing receipts. `probe_prepared_roles` requires all
  the same prepared role artifacts and journals, derives a private snapshot of
  the common server executable and invokes the runtime's bounded offline
  challenge under the live independent grant. The fresh nonce and composition
  identity must match the child and the reverified signed test evidence,
  respectively. Authority withdrawal, timeout, missing bytes or unconfirmed
  child settlement prevents success. `prepare_local_target` composes those
  same three stages under a single sealed selection and returns
  `NativeReleasePreparedTarget` (binding, existing role receipts, exact
  distribution evidence coordinates, fresh process-only observation) only
  after all stages succeed. Its distribution root is the signed bundle's
  OCI manifest digest, not the native local payload namespace; SBOM and
  provenance refer to the same signed combined build-evidence artifact.
  `verify_bootstrap_handoff` verifies the existing independent signed
  bootstrap receipt under the owner DB clock and compares actual source,
  toolchain, target, signed evidence and composition, rechecks the prepared
  target with an offline probe, and fences grant and receipt validity again.
  `verify_imported_bootstrap_handoff` also reads the exact already imported
  bootstrap through the existing static owner on the separately provisioned
  target database, before/after the probe. The owner resolves the current
  release binding and exact signed receipt digest, source/build/admission
  facts and installer instance UUID, sharing the existing import replay
  invariants. No import, rollout or activation occurs in the readback. It creates no
  second journal or lifecycle. No distribution release, rollout or
  activation is performed.

- `NativeServerPublicationService::reserve_publication` persists one exact
  `NativeServerPublicationIntent` with the independently authorized worker,
  assignment, lease, attempt UUID and canonical output inventory.
  `check_publication` rechecks that existing intent and live authority
  without creating a reservation. `record_verified` independently verifies
  all signed inventory and executable bytes, then requires the same saved
  attempt before settlement. Missing, changed or already settled intents
  cannot start signing. An exact signed receipt replay remains read-only
  and independently verified. No installation or serving activation.

- `ModuleControlPlane::native_release_qualification` composes the independent
  `NativeReleaseQualificationAuthorizer` and `NativeReleaseEvidenceVerifier`
  with the owner DB and source CAS. `qualify` accepts only immutable IDs and
  evidence references, reads the durable publication and current candidate,
  checks all evidence and independently selected observed Cargo input-set
  digest and role coverage, and rechecks authority and the live lease. The
  sealed qualification derives the canonical complete bundle payload.
  `prepare_bundle_publication` additionally requires a distinct
  `NativeReleaseBundlePublicationAuthorizer`, durably reserves one exact
  attempt UUID, owner-reviewed authority and canonical complete payload,
  then issues a sealed ephemeral `NativeReleaseBundlePublication`.
  `ensure_bundle_publication_current` fences each subsequent external
  credential/registry/KMS boundary against the same immutable reservation,
  owner-reviewed source, publication, policy and live lease. A different
  attempt cannot prepare, even after the host loses its ticket cache.
  No JSON verdict may issue a permit. `admit` additionally requires
  `NativeReleaseAdmissionAuthorizer` and `NativeReleaseBundleVerifier`,
  the exact fourth signed referrer matching the saved attempt, and current
  authority before recording one immutable native admission receipt. Exact
  replay re-verifies all evidence; no installation or serving mutation.
  `native_build_input_set_digest` defines the exact independently reviewed
  Cargo identity/checksum/features commitment, not automatic review of a
  worker-provided SBOM. `OciNativeServerPublicationVerifier` implements both
  verification ports with digest-pinned strict transport and independent
  signature verification. Production bundle publisher/launcher and installer
  qualification are separate.


- `DatabaseActiveModuleCompositionReader::shared` binds the internal
  `ActiveModuleCompositionReader` contract. An AI integration receives only
  the selected AI/target/retired identities and its inherited default from
  one verified active composition, not the manifest or a tenant availability
  decision. Missing or invalid composition does not bootstrap a replacement.

- `SeaOrmArtifactDataSnapshotService::authorize_restore_cleanup` accepts an
  exact drained standalone restore and a host-only
  `ArtifactDataRestoreCleanupAuthorizer` verifying independently retained
  `ArtifactDataRestoreCleanupEvidence`. Its immutable
  `ArtifactDataRestoreCleanupAuthorization` records the manifest-bound
  inventory and terminal reserved allocations, not provider deletion or hold
  release. `execute_restore_cleanup` resumes only that authorized inventory,
  confirms logical ObjectStore absence and returns an immutable
  `ArtifactDataRestoreCleanupAbsence`. Replays recheck absence. No production
  verifier or automatic worker is provided. `finalize_restore_cleanup`
  requires an independently authenticated completion digest (default-deny
  host port), fresh logical absence and the exact immutable decision.
  It atomically records the terminal cancellation and releases only its hold;
  exact terminal replay survives source snapshot collection.

- `module_preset_catalog` exposes the first-party functional root selections and independent optional defaults through `ModulePresetCatalog`. Its `validate_against` checks the complete trusted catalog's slug/required facts. `ModulePresetSelection`, `initial_selection`, `select_roots`, `ModulePresetReason` and `validate_resolved_selection` implement explicit, deterministic selection intent, root provenance and exclusion/advanced opt-in policy before and after the existing manifest resolver. The `validate_additive_selection` policy distinguishes retained and new membership, rejects installed exclusions and checks advanced opt-in only for additions. The selection also carries optional exact version pins; `validate_version_pins` compares them against resolved semantic versions without adding roots or relabeling packages. These operations do not resolve versions, authorize installation, report runtime availability or change state.

- `ModulesModule` implements the platform module and migration-source contracts
  and registers the artifact-event and schedule-delivery workers.
- `ModuleArtifactDescriptor`, `ArtifactReleaseDraft`, `ArtifactRelease`, and
  `OciArtifactReference` carry immutable artifact identity and release lineage.
- `ModuleInstaller`, `ArtifactRuntime`, `ArtifactCommandBindingRequest`, and
  `ArtifactHttpBindingRequest` admit and dispatch exact installed artifacts.
- `ArtifactSettingsRecoveryAuthorizer` supplies current transaction-bound
  credential authority for an exact `ArtifactSettingsRecoveryCommand`.
  `ArtifactSettingsRecoveryPolicy` independently checks operation privilege,
  locked recovery/source facts and collection policy on the same transaction;
  both must revalidate deadlines before commit, including receipt replay.
  KMS work is outside the transaction; fresh authority and exact retention
  evidence are required afterward. No default policy is installed.
- `VaultSettingsRecoveryCipher::new` implements the existing
  `ArtifactSettingsRecoveryCipher` port with a deployment-pinned HTTPS Vault
  origin, exclusive CA bundle, exact Transit key name and stable deployment
  UUID, and a fixed host-owned credential resolver/key. It validates the
  non-exportable derived AES-256-GCM key before each operation, authenticates
  all recovery context fields via key derivation, checks the canonical provider
  ciphertext/version and binds the stored version label to the authority.
  No caller chooses an endpoint, key, or credential. The adapter does not
  grant purge/restore authority; the host must supply the independent policy
  port. See the [operator contract](docs/README.md#vault-transit-settings-recovery).
- `SeaOrmArtifactSettingsRecoveryService::collect` returns a bounded
  `ArtifactSettingsRecoveryCollectionResult` with an optional `next` scan
  cursor. Supply it as the next request's `after` for the same tenant and
  policy snapshot, or start a new round with None after reaching the end.
  A cursor grants no authority; the owner checks collection policy and locked
  retention state for each candidate.
- Separate data/settings purge share one redacted database-retirement
  prerequisite in preview and fresh apply: retired work generation, no
  remaining tenant intent, no nonterminal or claimed exact-tenant queue
  rows and no unresolved overlapping transition or journal claim. Queue
  admission is fenced through commit against the exclusive lifecycle
  admission rows. Data purge additionally denies unclosed physical-key
  reservations in the exact namespace. Direct object/chunk allocation and
  replay are checked under current execution and namespace fences before
  provider dispatch; quota/revision checks repeat at publication. Ambiguous
  reservations require independent reconciliation. `ModuleControlPlane::
  artifact_data_direct_write_reconciliation(storage, authorizer)` provides
  the host-only `reconcile_absent` operation. It accepts an exact existing
  direct allocation and independently verified terminal evidence, observes
  absence outside the owner transaction, then rechecks authority/identity
  and commits one immutable receipt plus one-way abandonment. Migration
  000364 can be rolled back only with a globally empty direct receipt ledger
  under the transactional allocation/receipt fence; it restores the
  preceding restore-only guard without modifying any physical identity.
  A recorded direct receipt permanently refuses schema rollback. Targeted
  SQLite and PostgreSQL 17.12 rollback/reapply tests passed (2/2): existing
  and newly abandoned restore keys stay terminal, empty direct ledger can
  roll back, a direct receipt refuses rollback, and PostgreSQL rejects
  a stale snapshot or concurrent writer. It never deletes bytes or accepts
  restore/migration keys, and has no default host
  verifier. These checks do not prove external process/traffic/provider
  quiescence or replace independent hold/continuity policy.
- `ModuleControlPlane::queue_drain(authorizer)` owns a bounded,
  transaction-authorized tenant/installation batch. The required
  `ArtifactQueueDrainAuthorizer` also checks authority at commit; the
  durable receipt returns the original counts on exact replay. Remaining
  pending work is a snapshot, not quiescence evidence.
- `ModuleOperatorService` supplies internal scoped snapshots, not
  transition admission. A platform affected-tenant count is None until
  shared consumers can be enumerated through the Tenant owner; automatic
  platform preview is not authorized by this projection. Status exposes
  separate release security, registry and tenant-enable facts.
- `OperationsToolService` publishes an exact signed release; durable
  timestamps must preserve microsecond-precision signed bytes. Supervisor
  reports must echo the assignment's recovery attempt as well as desired
  digest, even if component bytes are reused across generations.
- `ModuleEffectivePolicy` and `SharedModuleEffectivePolicyReader` provide the
  owner-issued, redacted availability decision.
- `ModuleControlPlane::artifact_data_purge` requires an
  `ArtifactDataPurgeAuthorizer` with a transaction-held `LockedAuthority`;
  it admits the operator before receipt lookup or installation locks, validates
  the exact owner for new effects, and rechecks authority before every commit.
- `ModuleControlPlane::artifact_storage_cutover` returns the trusted
  maintenance-only `ArtifactStorageCutoverService`. Its `status` reports
  the permanent phase/revision/drain UUID/timestamps and persisted reservation,
  deleting-GC, active-node-claim and unresolved legacy-effect counts.
  `begin_drain(drain_id)` closes
  new durable admissions irreversibly; `confirm_database_drained(drain_id)`
  requires empty persisted admission sets. The same UUID replays current
  status; a different UUID cannot replace it. Database-drained is not an
  external quiescence, frozen inventory, or activation certificate.
  Do not invoke against the serving fleet before the complete maintenance
  procedure. No browser/tenant command is exposed.
- `ModuleControlPlane::artifact_blob_store` and its ordinary reconciler
  register each published legacy PUT/DELETE under the cutover phase fence.
  Each owner composition lazily registers a permanent worker UUID pinned to
  legacy revision zero, shared across clones and adapters. SQL rejects new
  effects without a matching registered current epoch. The originating
  composition can settle its exact admitted permit during drain; a different
  composition cannot. Historical unattributed receipts remain evidence.
  Trusted maintenance can inspect an exact identity with
  `legacy_effect_identity`, enumerate unresolved effects using
  `unresolved_legacy_effects_after` (exclusive UUID cursor, 1..=1000),
  and record `reconcile_legacy_effect` with the exact identity, drain UUID,
  attestor UUID and unique evidence UUID/SHA-256. The caller must prove
  no future dispatch/provider effect is possible and retain the evidence
  externally. Exact replay returns the original receipt; the API does not
  authenticate external evidence or expose a production transport.
  `acknowledge_legacy_worker_shutdown(drain_id)` permanently closes the
  originating composition's shared published-key admission gate and
  returns its immutable worker/drain receipt only with no held permits
  and no unresolved worker-attributed effects. The graceful host helper
  `acknowledge_legacy_worker_shutdown_if_draining` closes local admission
  even outside cutover but only records a receipt for a matching drain.
  `unacknowledged_legacy_workers_after` lists pending registered identities
  (exclusive UUID cursor, 1..=1000); status reports separate worker counts.
  `attest_legacy_worker_shutdown` is trusted offline maintenance only:
  exact registration/drain, unique evidence UUID/digest and attestor UUID.
  Local and externally attested receipts have distinct sources; exact
  replay is supported, replacement is forbidden. Evidence authentication
  and retention are external responsibilities. These methods do not
  independently prove process exit or revoke provider credentials.
  `declare_legacy_credential_fence` records an exact drain/plan UUID and
  non-secret manifest digest with planner UUID; `legacy_credential_fence_plan`
  reads it. `attest_legacy_credential_fence` records a distinct evidence
  digest, evidence UUID and attestor UUID against the exact manifest;
  `legacy_credential_fence_evidence` reads the immutable receipt. Both
  commands support exact replay only. Status exposes plan identity and
  attestation presence separately from unresolved effects and workers.
  The trusted offline caller retains and authenticates the package and
  independently establishes provider/OS deny enforcement and generation
  isolation. The API does not revoke credentials or verify live policy.
  Terminal responses settle exact attempt evidence; unresolved attempts
  block drain confirmation. The digest-path collector continues after a
  provider delete or readback failure without completing or replaying that
  claim. It returns the first such failure after visiting other independently
  authorized digests, stopping at a second unconfirmed effect to limit stalled
  claims during a provider outage. Owner, policy, and journal errors still
  stop the pass immediately.
  Staging remains a separate namespace.
  `StorageArtifactBlobStore::for_assignment_reads` is the read-only agent
  composition. Unbound low-level constructors do not supply owner fencing
  and must not be used for production legacy mutation.
- `ModuleControlPlane::artifact_blob_generation_store` returns a same-client
  generation-bound CAS composition for isolated verification and compatibility.
  `artifact_blob_generation_store_with_separate_storage(legacy_and_staging, generation)`
  is the explicit maintenance alternative: separate client handles of the
  same backend kind, legacy reads/staging on the first, generation reads,
  publication, copy targets and GC on the second, no fallback. It does not
  independently verify IAM roles, physical placement or effective permissions.
  Its `reconcile_generation_blobs` operation
  requires a retention policy, scans owner ledger identities, commits the
  bound claim and irreversible retirement before external deletion, and
  completes only the same generation and revision after observing absence.
  Per-generation storage failures keep the claim pending and do not prevent
  other authorized generations from progressing. The pass returns the first
  storage error after processing the inventory unless an authority error
  stops it sooner. This maintenance path
  does not activate the production digest-path worker or publication cutover;
  drain old effects, reconcile legacy claims, migrate verified bytes, and
  verify both backends and storage providers before switching the fleet.
  `prepare_legacy_blob_generation(digest)` creates or re-verifies one
  non-serving reserved copy and returns `LegacyBlobCopyReceipt` (digest,
  generation UUID, size and verification time). A receipt is copy evidence
  only; it cannot authorize publication, legacy deletion or fleet activation.
  A selected copy with missing/corrupt source or target fails closed.
- `ModuleControlPlane::artifact_data_object_gc` returns the owner GC service.
  Its `tenants_with_candidates_after(after, limit)` method returns a bounded
  ascending UUID keyset page using an exclusive cursor; callers should wrap
  after a short or empty page. The inventory is live, not snapshot-isolated.
- `ArtifactAdmissionReverificationService::list_stale_candidates_after`
  returns stale admissions plus the exclusive installation-ID cursor after the
  last row examined. It preserves scan progress across the bounded 8,192-row
  examination budget, including pages with no stale candidates.
- `DatabaseStaticModuleSettingsReader` accepts either native or text tenant
  UUID storage on SQLite, including transactional reads. All four UUID text
  forms accepted by the Rust UUID parser are matched without regard to letter
  case; the exact stored parent key is
  still required for child rows. It rejects ambiguous
  parent identities through the tenant-owned SQLite key projection, mixed
  representations, and orphaned matching rows.
- The same reader implements `granted_settings` and `granted_settings_in_tx`.
  They distinguish an absent row, explicit grant denial and granted settings,
  independently of enablement intent. Only granted rows return feature data.
  Transactional reads use the same PostgreSQL gate even for a missing row.
  Ordinary `settings` snapshots keep their existing effective enablement projection.
- `postgres_discovery_tenants` publishes a PostgreSQL read for static module
  discovery. It accepts validated declaration identifiers and projects tenant
  IDs whose lifecycle intent is explicitly enabled and whose setting is the
  JSON boolean true. Consumers can use this read within their query snapshot.
- The lifecycle policy and its transaction-bound consumer share one bounded
  tenant-override reader. SQLite validates both possible UUID representations
  against a unique tenant parent and rejects mixed or orphaned rows, including
  settings-only rows; bounded operator snapshots apply the same rule before
  returning a page.
- Static lifecycle snapshots and writes validate SQLite tenant identities and
  recognize both valid key representations. Aggregate claim, heartbeat,
  revision advance, and release resolve the unique parent in each statement;
  watchdog reconciliation uses the same transaction snapshot. Override writes
  match the prior row and enablement intent before applying an update.
- SQLite journal insertion and idempotency lookup validate the unique tenant
  parent in the same statement. Native and supported text tenant keys can be
  replayed when operation and idempotency keys are native; unsupported key
  encodings or conflicting identities fail closed. After migration, the
  normalized SQLite index prevents native/canonical-text duplicates, including from
  older concurrent writers. Existing duplicate receipts block that migration.
- SQLite owner lookups use tenant-owned and module-owned
  indexes installed by migrations `m20261103_000003_tenant_identity_index`
  and `m20261103_000091_tenant_identity_indexes` respectively. The latter also
  prevents logically duplicate journal idempotency keys and policy revision
  cursors across UUID forms; existing collisions block migration and require
  reconciliation. Cursor reads and updates preserve the existing physical
  tenant key and fail if multiple representations exist for one consumer.
- `ModuleLifecycleDbWriter::update_static_settings_with_requirements` checks
  host-declared prerequisites only for changed fields in a normalized static
  settings write. This keeps dormant settings intact and performs the check
  after handling completed operation receipts, without moving section ownership
  into the generic settings lifecycle.
- `ModuleLifecycleDbWriter::prepare_static_settings` matches an existing
  receipt against the exact archived schema and its original request. A
  completed result returns before active package resolution. New writes go
  through `update_prepared_static_settings`, which binds the schema digest to
  the receipt and checks the captured distribution revision under the owner
  transaction lock. Contextual validation may transform the persisted value.
  The receipt identity uses the schema-normalized command before that step.
  The validated document stores the same schema digest in the owner transaction.
  Native enablement reads the digest beside the value. A tracked document that
  changes under active-schema normalization requires an explicit settings edit
  before activation. Ordinary runtime reads keep the existing settings port.
- `ModuleLifecycleDbWriter::with_static_settings_schema` supplies the active
  host-resolved schema for one static module. Enables with this schema validate
  retained settings under the lifecycle claim and persist the normalized value
  with the lifecycle state. Enable-direction static compensation requires it;
  all other static enable consumers must also compose it to obtain preflight.
- `ModuleLifecycleDbWriter::with_static_settings_schema_result` carries either
  the host schema or its resolution error into the owner. The owner checks an
  exact existing journal entry before rejecting a new enable whose schema could
  not be resolved. The host must not treat an unknown or missing schema as an
  empty one. This does not establish release-bound schema provenance.
- `ModuleLifecycleDbWriter::original_toggle_revision` retrieves the original
  revision for an exact tenant, module, direction, actor and idempotency key.
  Missing receipts return `None`; mismatched or revisionless receipts fail closed.
  Callers must still handle concurrent admission and validate any current-state
  guarantees they require after replay.
- `ModuleLifecycleDbWriter::tenant_override_enabled` reads explicit tenant
  intent through the owner. Missing and inherited intent return `None`; the read
  is not a fence against concurrent writes.
- Post-hook recovery requires the original hook settings digest and rejects
  changed settings or historical operations without evidence. Recovery replay
  identity binds the exact source operation. Successful retry and original
  failure resolution are committed together.
- `ModuleMarketplaceCatalog` and `ModuleGovernanceLifecycleSnapshot` expose
  transport-neutral marketplace and governance reads. List, detail, lifecycle
  and exact request status each compose registry-owned facts in a committed
  transaction snapshot. The detail projection adds lifecycle on the same
  connection, not a subsequent standalone read. The runtime-only
  `ModuleMarketplaceViewer` carries typed prospective session facts, not
  authorization. The host verifies live direct scope and passes an owner actor
  only for private lifecycle; metadata reads stay independent. Registry
  version/artifact projection binds candidate slugs in bounded SQL pages.
  Status transport must enforce
  management authority from that snapshot and a live direct user session;
  actor-less status is internal. Snapshots do not authorize later writes.
  `preview_owner_transfer` checks current UUID principal, exact binding and
  optional reviewed revision before host target IO.
  `owner_transfer_preflight_replay` separates an immutable exact replay
  from a fresh currently authorized command; it performs no mutation and
  does not replace the canonical locked transfer.
- `ModulePublishRequestDecisionResult` confirms the original review or final
  publication request identity, resulting status and exact revision successor.
  Review replays validate the persisted receipt count/status/revision under
  the current request/owner lock; final publication replays validate the
  exact release and pinned approval. Fresh settlement reads the durable
  receipt back before commit. Migration 000350 makes decision receipts and
  canonical request identity immutable and prevents duplicate outcomes.
  The caller reads status separately for subsequent commands.
- Migration 000351 fences creation, yank/unyank, owner transfer, validation
  enqueue and manual stage-report receipts against their exact durable effect.
  A newly queued validation attempt always advances the request revision,
  including recovery of a validating request; observing existing work retains
  the reviewed revision. Historical enqueue receipts lack a revision and
  return None, never an inferred successor. Stage reports return
  `ModuleValidationStageReportResult` with original stage identity, status
  and resulting request revision. Receipt replays verify identity, uniqueness
  and monotonic witnesses; affected stage/job identities are retained.
  `SeaOrmModuleGovernanceService::upload_publish_artifact_bytes` is the shared
  upload entrypoint: owner-issued key, create-only unattached slot,
  bounded byte verification and exact attachment receipt on every attempt.
- `ModuleBuildResultReader`, `ModuleAuthoringBuildCommand`, and
  `ModuleAuthoringPublishCommand` bind authoring and publication to immutable
  build evidence.
- `SeaOrmModuleBuildService::inspect_global_obligations` is a trusted, bounded
  all-tenant diagnostic. It rejects incomplete visibility or row-budget
  overflow, classifies each immutable record and claim at statement time, and
  returns no execution token. It grants no settlement or checkpoint authority.
- `SeaOrmModuleBuildService::verify_global_settlement_in_tx` is the trusted
  transaction-bound owner check. It excludes concurrent queue writers and
  row-locking readers on PostgreSQL, refuses stale or filtered visibility,
  and rejects every nonterminal or invalid obligation. It scans 256-row
  pages under one fence with an explicit total budget up to
  `MAX_BUILD_SETTLEMENT_ROWS` (1,000,000), independently of the public
  diagnostic page limit. SQLite reserves the writer. The caller must retain the same transaction through commit and
  roll back on any error; this grants no independent checkpoint authority.
- `SeaOrmModuleStaticDistributionRolloutService`,
  `SeaOrmModuleArtifactSecurityService`, `SeaOrmArtifactSecretUseService`,
  `SeaOrmArtifactDataSnapshotService`, `SeaOrmModulePromotionService`, and
  `SeaOrmModuleStaticDistributionReleaseService` own their respective durable
  state transitions.
- `ModuleControlPlane::artifact_node_reconciliation()` owns dynamic node
  desired sets, observations and convergence; its authorizer receives the
  owner transaction before locks and at settlement. Topology resolution is
  outside that transaction. A fresh authorized request can settle a
  provably stale in-flight desired set as Failed, append its status event
  and create the next Preparing set in the same transaction under the
  old/new installation slug fences. Its receipt advances both state
  revisions; no historical claim or observed predecessor is discarded.
  Filtered absence and malformed installation evidence deny replacement.
  The narrow authenticated
  `artifact_node_agent()` port prioritizes pending/prepared work over
  healthy/active observation claims on the same node. Observation claims
  rotate by oldest report; a leased Healthy refresh retains the recorded
  Healthy/Active phase and increments the evidence revision, never authorizes
  Active or repairs a Failed assignment. Every claim, heartbeat and report
  is bound to the exact assignment, original deadline, durable payload
  locator and persisted receipt. Work and heartbeat receipts carry
  `lease_issued_at` (final database clock sample) and `lease_expires_at`;
  `remaining_window()` rejects nonpositive or over-TTL windows. Replay
  returns the remaining original lease, not a fresh grant.
  No new deployment or traffic
  authority is implied by a physical-cache or health observation alone.
- `ModuleControlPlane::static_distribution_agent()` exposes the
  `ModuleStaticDistributionAgentPort` projection of the same durable owner:
  claim, renew and report one exact native role assignment. Trusted transports
  derive the principal before calling it. The projection cannot author
  topology, request a rollout, or request recovery.
- The static rollout owner exposes trusted host-side `inspect_native_drain_plan`
  and `authorize_native_drain`. A prepared monolith and drain-only mTLS
  credential are not maintenance permission. The host authorizer (default
  deny) verifies persisted operator and maintenance evidence for the exact
  plan. The stored decision binds the node, releases, topology, observation
  revisions, live predecessor claim identity, rollout state revision and
  global security epoch. Renewal of the same claim does not change the plan.
  The drain-only agent projection dispatches that decision once for its exact
  running predecessor, binding the authenticated actor and supervisor's key
  to a non-renewable window of up to 15 seconds. The owner revalidates the
  decision on each replay; no execution-lease credential is returned. The
  host authority and live predecessor are checked again before admission
  commits; the owner reads back the exact stored decision and dispatch,
  rechecking expiry after storage using the database wall clock. Legacy decisions without a deadline cannot redeliver
  stop authority. Clean exit uses that same dispatch key, authenticated
  principal and exact trace/correlation, even if proof arrives after the
  window; only the authenticated agent port records exit. Neither dispatch
  nor exit receipt permits successor launch or traffic.
- The separately authorized host methods `inspect_native_launch_plan`,
  `authorize_native_launch`, and `verify_native_launch_decision` bind the
  successor and its current security epoch to a committed matching stop
  receipt and independent signed launch evidence. The host authorizer
  defaults to deny and must verify the signer, operator and exact evidence on
  the same transaction, including authority and deadline revalidation before
  commit and exact context matching on authorization replay. The stored
  authorization expires within five minutes. With the independently verified
  evidence digest, the native execution
  principal can claim one exact successor dispatch bound to its node and
  actor. It lasts at most 15 seconds, does not renew or transfer, and does
  not grant the normal rollout assignment, worker startup, public traffic,
  or recovery. `record_native_launch_boot` binds that exact live dispatch and
  the independently verified plan to one process PID in the same fenced
  owner transaction. Dispatch and boot expiry are rechecked after the guarded
  writes. The launch-only reply is no longer replayable after boot is
  committed. Boot acknowledgement is not application readiness.
  `inspect_native_worker_plan` binds a separate decision to that confirmed
  boot and the current launch plan. `authorize_native_workers` defaults to
  deny unless the host verifies independent approval before owner locks and
  again at commit, including the exact persisted context and signed expiry.
  `consume_native_worker_admission` requires the exact one-use key and evidence
  from the trusted measured host, revalidates the current owner state, and
  cannot renew or start another PID. Consumption reads back the exact receipt
  and checks the database-clock deadline after the update. It does not change assignment or traffic
  state. The managed successor host consumes it via its private control pipe;
  stock orchestration does not issue or deliver these decisions yet.
  `inspect_native_traffic_plan` binds a fresh loopback observation to that
  same confirmed PID, consumed worker decision, exact release and current
  security epoch. `authorize_native_traffic` requires a separate trusted
  attestation and traffic operator, and persists an immutable short-lived
  decision with a second authority and expiry check before commit. The trusted
  host consumes it exactly once using its matching
  PID, worker key, attestation and port, and may revalidate while the
  original window is live. Consumption checks the exact persisted receipt
  after storage; revalidation does not extend the decision or observation age.
  Neither method publishes ingress or moves the rollout to Active. The
  independent ingress publication decision names a different loopback port
  and references the consumed local traffic decision. Its exact execution
  principal alone can claim and revalidate one non-renewable dispatch.
  Authorization, dispatch and observation settlement check the exact
  persisted receipt, parent authority and fresh database-clock deadline.
  Publication creates no normal worker, serving or Active assignment.
  `record_native_ingress` accepts one fresh, exact observation per dispatch
  from the authenticated execution actor. It rejects pre-dispatch evidence,
  changed PID or ports, and readiness worse than originally authorized.
  Receipt replay cannot grant new authority or move the rollout phase.
  `authorize_native_serving` requires a separate operator decision and
  an exact, still-fresh ingress receipt. It issues a five-second lease with
  an explicit authorization horizon. The signed authority, exact operator
  context, persisted lease and ingress evidence are checked after storage.
  The exact executor may renew only a live generation using a newer ingress
  measurement; both the preceding and new generations must be live at
  write settlement. Reads and renewal use the persisted issue time as a
  lower bound on their DB-clock sample. Neither a replay nor
  a read extends it. Expiry, revoked epoch or a changed owner plan deny
  renewal. The pre-Active phase remains part of the admission fence until
  the separate owner-only `activate_native_serving` transaction. That
  default-deny operator boundary requires a fresh renewal under the exact
  lease generation, never the generation-one offer alone. A bridge
  originally allowed to serve while degraded requires a separate explicit
  degraded-activation approval. It
  requires explicit post-Active protocol support recorded by the exact
  successor at its generation-one handoff (migration 000335), using the
  exact live consumed traffic authority and a confirmed persisted receipt.
  It commits the release, observed rollout and Active assignment with an
  immutable continuity record and the transactional outbox events. Before
  commit the owner rechecks independent authority, original command
  context, exact persisted activation and observation revisions, serving
  lease and freshness. This preserves only the exact current serving lease; no new ordinary claim
  or expiry extension is minted. Installer completion refuses expired or
  invalidated marked observations. The stock activation CLI submits this
  independently signed command; the executor cannot grant it.
  `authorize_native_recovery_serving` recomputes the exact still-live,
  healthy Recovery cutover plan and requires separate operator authority
  for its reviewed digest and bounded renewable horizon. It reuses the
  serving lease store without changing either head. Only the Recovery
  host's `confirm_native_recovery_serving_continuity` can acknowledge the
  exact consumed traffic grant before temporary ingress expires; the
  Recovery agent port rejects renewal before that acknowledgement. The
  separate `inspect_native_recovery_activation` and
  `activate_native_recovery_serving` owner APIs require a fresh renewed
  generation, a second independent approval and the frozen direct
  predecessor. The transaction reselects the retained release, advances
  the observed rollout and assignment, and emits Recovery convergence
  with the immutable authority and migration journal continuity proof.
  Recovery and Update read, renew, handoff and activation paths are
  non-interchangeable. The stock Recovery CLI, execution mTLS RPCs and
  private host frame consume these owner/host ports through an explicitly
  configured renewable agent bridge. Read-only cutover preflight cannot
  authorize the lease or activation.
- `SeaOrmModuleTransitionService` (via `ModuleControlPlane::transitions()`)
  owns durable transition checkpoints and the governed artifact transition:
  `start_governed_automatic_artifact_transition` accepts a
  `GovernedArtifactTransitionCommand`, derives preflight from owner state,
  requires passing smoke readiness on every required executor pool, and
  activates only Automatic-mode candidates. Maintenance-classified
  data/settings changes fail closed until a dedicated guarded migration
  owner exists.
- `ExecutorReadinessService` (via `ModuleControlPlane::executor_readiness`)
  prefetches, rehashes, and smoke-verifies candidate and predecessor payloads
  per executor pool and generation. `SeaOrmExecutorPoolRegistry` (via
  `ModuleControlPlane::executor_pool_registry`) durably registers each
  host-composed pool identity (`ExecutorPoolIdentity`,
  `ExecutorPoolRegistration`); the monotonic pool generation advances
  whenever the runtime fingerprint, placement, or placement attestation
  changes, and smoke evidence never carries across generations.
- `ArtifactExecutionAdmission` is the opaque execution token minted only by
  `ModuleEffectivePolicy::admit_artifact_execution`. Binding dispatches carry
  it; executors must refuse a binding whose admission does not authorize the
  resolved installation, and non-lifecycle execution still re-checks fresh
  effective policy before running.
- `RetentionHoldStore` owns the retention holds that pin artifact payloads
  and OCI manifests against garbage collection across observation windows
  and predecessor-recovery periods.

## Invariants

- Artifact `(slug, version)` identity is immutable; content and release evidence
  are digest-pinned and verified before admission or execution.
- Registry publication, platform installation, and tenant enablement are
  separate owner decisions.
- Lifecycle, policy, security, promotion, and retention mutations use typed
  authorization, revision/CAS, and idempotency contracts where required; durable
  state and outbox evidence are committed atomically.
- `ModuleDefinitionCatalog` construction and wire decoding share the same
  validated insertion path. Duplicate keys, mismatched key/slug identity,
  locally invalid definitions, self-dependencies and dependency cycles among
  known definitions are rejected; absent dependencies remain effective-policy
  denials rather than catalog errors. Decoding is structural validation, not
  proof of the source's authority.
- Lifecycle selection validates the admitted descriptor against its persisted
  slug, version, installation payload digest and admission payload digest.
  Activation checks both candidate and predecessor; rollback checks the target.
  Tenant intent reads/writes, pending permission-registration recovery and
  the active dependent scan use the same gate. Corruption fails closed before
  new selection, revision, receipt, event or permission effects. A raced
  admission must also match the committed reference and descriptor before
  permission registration; exact already-committed lifecycle receipt replay
  remains independent of current state.
- Governed transition observation windows are positive and at most seven days
  at the service, activation and coordinator boundaries. Checkpoint revision
  advances reject invalid or exhausted positive database revisions without
  mutating the checkpoint.
- Dependency resolution is bounded and skips malformed provider-owned release
  candidates with stable diagnostics; malformed requests and provider failures
  remain typed errors. Distinct constraint admission is bounded before queueing.
  PubGrub receives exact admitted-version sets matched with the same SemVer
  requirement parser as catalog eligibility; build metadata remains release
  identity, not requirement precedence. Prerelease candidates and constraints
  remain unsupported by this resolver.
- Stamped effective-policy cache hits and fills hold the process-local
  generation read fence through entry access, so an observed invalidation
  cannot be followed by a pre-invalidation fill. This fence does not make the
  TTL cache distributed or transactionally authoritative.
- Runtime execution uses admitted, verified content and an isolated sandbox; it
  does not fetch mutable registry references at execution time.
- Secret values and private authorization material do not cross artifact
  capability or browser-facing contracts.
- Artifact HTTP binding paths are literal segments only in v1 (no path
  parameters such as `{id}`); parameterized routes require a descriptor
  schema revision, not a validation relaxation.
- Artifact schedules fire at most once per minute in v1: six-field crons
  must name one fixed second; sub-minute cadences are rejected at
  admission.

## Authorization Posture

Owner commands carry the host-authenticated actor identity in
`ModuleCommandContext`; the owner validates that context (an invalid context
is a typed `InvalidCommandContext` failure, never a generic store error) and
retains it in durable receipts and outbox evidence, but never sees transport
credentials. Two enforcement shapes exist:

- Commands that declare a capability fact are enforced in-service and fail
  closed when the fact is absent: the governed artifact transition
  (`GovernedArtifactTransitionCommand.actor_can_manage_modules`) and the
  registry governance ownership, evidence, and staging commands
  (`governance_actor_can_*`). Registry publication additionally enforces
  the validation-stage/approval-override gate inside the owner; host
  projections only mirror that decision.
- All other owner commands are host-authorized; the owner never derives
  authorization from artifact payloads, descriptors, or caller-supplied
  identity strings. Artifact security transitions invoke the host authorizer
  inside the owner transaction, before idempotency replay and before the
  platform slug activation lock. The host must acquire and retain direct
  credential and current RBAC fences through the state, receipt, and outbox
  commit. An exact receipt replay is not an authorization bypass.
- Registry governance review actions (reject, request changes, hold, resume)
  carry the host-authenticated actor and `actor_can_manage_modules` fact.
  Under the request lock the owner requires that fact or a matching current
  persisted owner binding (locked for the transaction), including on replay.
  Receipt lookup precedes the reviewed-revision CAS; no server snapshot may
  replace the caller's reviewed revision.

Validation enqueue carries the authenticated platform capability and the
caller-reviewed revision. Non-platform actors must still match the live
owner binding, or the original requester/publisher when no binding exists;
the owner checks this under the request lock before replay. Retry of rejected
requests requires explicit retry intent and durable automated validation
failure evidence without manual rejection. A reason string is not authority.

Final publication requires an independent authenticated platform module manager
and the caller-reviewed aggregate revision and effective publisher identity. A changed publisher conflicts even if the request revision did not advance. The owner derives the effective
publisher and override evidence under the request and owner-binding locks;
stable principal identity prevents self-approval even when display metadata
changes. The marketplace approval fact and exact evidence reference are
written only in the final release transaction, with its operation receipt and
single revision increment. Replay uses the original normalized override inputs
without reconstructing mutable stage evidence or rebinding ownership.

Release yank/unyank use the permanent release authority witness as their
reviewed CAS revision, lock current permission before replay, and verify the
successful status transition advanced the witness exactly once. The action
and reviewed revision are immutable receipt identity; a release UUID cannot
be reused for the opposite action. Owner transfer uses a monotonic binding
revision, protected against deletion, reset and non-incrementing changes;
an exact original-actor receipt replay after relinquishing ownership is
read-only and does not transfer again. Migration 000344 preserves historical
receipts without inventing unavailable reviewed revisions; those keys conflict.

Computing capability facts from an authenticated principal is always the
host's responsibility; the owner only enforces the facts it is given.

## Platform Capability Bindings

Migration preflight consumes `rustok_core::MigrationSafetyAssessment` alongside
source/target schema and exact plan digests. `MigrationPreflightReceipt` exposes
`is_automatic_eligible()`; governed transition admission, coordinator admission
and data-upgrade evaluation use that predicate. It rejects maintenance/unknown
facts, missing settings protection, a maintenance mode or any owner denial.
Coordinator admission also requires the same operation UUID and module slug.
There is no boolean-to-safe compatibility adapter. Native phase authorization
and observed-schema/production recovery evidence remain separate pending gates.

This crate consumes the following platform-owned capabilities through their
contracts:

- `rustok-api` — host/runtime context, typed ports, tenant and actor context,
  and transport-neutral API errors;
- `rustok-core` — module lifecycle, migration-source, and core domain contracts;
- `rustok-events` — canonical event envelopes and event-contract validation;
- `rustok-outbox` — transactional event writing for owner commands;
- `rustok-runtime` — host runtime composition and worker registrations;
- `rustok-sandbox` — isolated artifact execution and capability-broker contracts;
- `rustok-secrets` — host-composed secret resolution and handle contracts;
- `rustok-storage` — owner-scoped durable object storage.

The deterministic source-archive implementation is supplied by
`rustok-build-source`; it is a supporting library rather than a second module
control plane.

## Domain Collaborations

- `alloy` uses the owner build-result and publication-evidence contracts to
  materialize and publish source-backed releases; it does not own registry
  identity, catalog projections, or mutable OCI references.
- `apps/server` is the composition host. It supplies persistence, storage,
  authorization, and transport adapters and mounts owner contracts; it does not
  own marketplace or tenant-policy decisions.
- Artifact execution delegates to `rustok-sandbox`; worker processes use the
  owner-issued build, verification, distribution, and delivery contracts rather
  than querying private module-control-plane tables.

## Minimum Contract Set

### Input DTOs/Commands

Public command and request families include `OciReleaseAdmissionCommand`,
`ModuleStaticPromotionRequestCommand`, `ModuleTransitionFinalizeCommand`,
`ArtifactCommandBindingRequest`, `ArtifactHttpBindingRequest`,
`ModuleAuthoringBuildCommand`, and `ModuleAuthoringPublishCommand`. Read surfaces
include `ModuleEffectivePolicyReader` and `ModuleMarketplaceCatalog`.

### Domain Invariants

Admission and execution are bound to exact artifact, release, installation,
tenant, and capability evidence. Tenant policy is an owner decision, not a
projection reconstructed from tenant rows. Retention holds, transition
checkpoints, and recovery receipts preserve exact identity and revision across
retries and recovery.

### Events / Outbox Side Effects

Commands that require durable event effects use the transactional event writer
provided through `ControlPlaneInfrastructure` in the same transaction as their
state and evidence. The native database writer is supplied by
`rustok-events-embedded`, not the Events module runtime. The admitted database
profile and the owner transaction remain authoritative. `ModulesModule` registers the canonical artifact-event and
schedule-delivery workers. There is no module-local event bus or synthetic
success event path.

### Errors / Failure Codes

Failures remain typed at their owning boundary. Public examples include
`ModuleControlPlaneError`, `ModuleArtifactError`, `ModuleInstallationError`,
`ModuleEffectivePolicyError`, `ModuleGovernanceError`,
`ModuleBuildProtocolError`, `OciReleaseAdmissionError`, `ArtifactDataError`,
`ModuleStaticDistributionError`, `ModuleTransitionServiceError`,
`GovernedArtifactTransitionError`, `ExecutorReadinessError`, and
`ExecutorPoolRegistryError`. Adapters preserve source errors rather than
collapsing operational, persisted-evidence, policy, or validation failures into
one generic result; in particular, an invalid `ModuleCommandContext` surfaces
as its own typed validation failure with the offending field named, never as
an idempotency or storage error.

## Sealed artifact subscription intake (2026-11-01; source only)

`SeaOrmArtifactEventSubscriptionProjector::project_contract` validates the registered sealed
envelope and routes exact/wildcard subscriptions through the existing durable queue and shared
source projection. It retains the original event UUID/type/version/tenant and complete canonical
sealed payload; unchanged root representation still goes through the established root path.
`ArtifactEventProjectionTransport::publish_contract` awaits durable projection before forwarding
an unchanged frame. Failures propagate to the existing Outbox retry path; duplicate intake uses
original-source identity, not a newly fabricated event. This is not a raw-table relay or another
bus. Two new regression definitions are uncompiled/unrun; real backend subscription/worker/
restart evidence remains open. See the [Inventory packet](../rustok-inventory/contracts/evidence/reservation-events-source.json).

- `ModuleArtifactSecurityAuthorizer::ensure_authority_at_commit` is invoked
  immediately before both new-transition and exact-replay commits. Host
  adapters use it to recheck time-bounded credentials after owner lock waits;
  expiry rolls back the state, receipt and outbox writes.


## Native composition intake

- `ModuleControlPlane::native_candidate_build_admission` composes the owner
  with a read-only source CAS and the host's required approval policy.
- `NativeCandidateBuildAdmissionAuthorizer` must authorize the platform actor
  and exact reviewed code digest while holding its authority until commit.
- `admit` pins both verified digests against the current serving base and
  locked build. A conflicting build ID or idempotency key cannot alter lineage.
  It does not expose a worker claim, sign, publish, or activate a release.
- `ModuleControlPlane::native_candidate_source_reader` lets an independently
  authorized worker retrieve the exact admitted code digest, overlay, and
  hash-bound execution plan for preparation. The reader fences the current
  serving base, revalidates the durable build, and reopens the exact overlay.
  Freshness is point-in-time; this read does not claim work or authorize a
  worker to sign or activate a release.
- `ModuleControlPlane::native_candidate_leases` issues a 15-minute work lease
  with the checked input for a specific admitted build. The host supplies the
  authenticated worker identity, and issuance rechecks authority, serving
  base, and input after CAS verification. The worker's exact active retry
  returns the same lease without extending it; after expiry only a fresh
  request can claim. Claim and renewal recheck the database deadline before
  committing, including exact replay. Claim history is append-only. This is
  not a completion receipt or authority to sign, publish, or activate.
- Static distribution release admission and revocation require a host
  `ModuleStaticDistributionReleaseAuthorizer` on the owner transaction,
  including its explicit commit-time authority checks. External build
  verification runs outside the owner transaction; admission reacquires
  authority afterward. The signed bootstrap importer alone may admit a
  bootstrap build; it checks the signed validity window against the
  database wall clock after acquiring both state fences and before commit.
  Exact bootstrap replay requires matching persisted signed material and
  a still-fresh target. Neither path activates a running release.
- `ModuleStaticDistributionRolloutAuthorizer` receives the owner transaction
  for command/request, staging, recovery and assignment authorization.
  Implementations acquire authority before owner locks and revalidate it on
  the same transaction before commit, including replay; topology resolution
  is outside the transaction. The exact observed serving rollout, not the
  release-admission predecessor hint, is rollback lineage. Assignment leases
  and observed release state are database authority only, not physical
  process supervision.

### Transaction-bound serving static policy

`SeaOrmModulePolicyRevisionConsumer::lock_active_static_policy_in_transaction`
locks the verified active composition before the canonical `module.lifecycle`
cursor, then resolves effective policy on the caller's transaction. The host
adapts the locked manifest into registry-specific defaults and package
co-requisites. Earlier tenant/identity fences and the final mutation/outbox
commit remain the caller's responsibility.
The narrower `lock_enabled_static_module_in_transaction` also requires the
named module to be selected by the locked serving composition. If that entry
declares a version, a different compiled owner version is a configuration
error and the caller must not perform the write.

- Collection completion for Modules-owned CAS and artifact-data/snapshot GC
  requires observed HEAD NotFound after accepted DELETE; visibility or probe
  failure leaves the claim unresolved. This is not a physical deletion proof.
  Snapshot collection and copy-intent reconciliation maintain separate
  tenant-local, revision-checked live scan checkpoints across calls. A
  checkpoint has no destructive authority; existing holds and claims still
  govern admission. Short pages wrap and retained/error rows are revisited.

Registry publish-artifact download snapshots require the exact canonical
checksum-derived object key and a bounded recorded size; inconsistent or
incomplete locators are not returned. The trusted host receives the recorded
size and checksum for delivery verification, not through public status DTOs.

- `SeaOrmArtifactDataSnapshotService::cancel_restore_before_copy` cancels a
  standalone restore only when no copy intent has ever been reserved for the
  exact operation. It returns an immutable cancellation receipt, requires
  the explicit transaction-local `authorize_cancel_restore_on` port (default
  deny), and never deletes bytes or cancels a post-purge recovery.

Restore cleanup authorization and execution now pass the actual
`StorageRuntime` to the host-only `authorize_cleanup_on` port. Its evidence
must bind the independently verified original deployment before DELETE, not
only before finalization. Nonempty native Local cleanup performs exact-path
preflight; terminal finalization explicitly syncs surviving directories before
committing. The production host still owns independent writer/mount/provider
verification.

`read_verified_publish_artifact` is the owner read helper for already-authorized
registry publication receipts. It enforces the existing publish-bundle byte
limit, exact response size and SHA-256 before returning the body. It does not
resolve authorization or provide general object-store access.


## Native storage maintenance transport

Linux-only AWS/Python maintenance adapters use the shared
`rustok-runtime::native_process::OwnedNativeChild` for local subprocess
ownership. They return bounded output only on expected leader status and
observed cooperative-group quiescence. Setup failure, live residual
members, unexpected exit, cancellation and timeout cannot authorize a
credential or settle a provider effect. Existing owner admission, deadline,
credential and external settlement rules remain authoritative.


### Dynamic module build execution

The immutable queued event must match tenant, request, project and attempt.
Only the queued-to-running owner CAS grants execution. The
`ModuleBuildExecutionFence` binds the original claim UUID and revision to
that request; its domain-separated digest binds worker launcher evidence.
A running claim is never replaced on lease expiry. Redelivery calls the
worker's separate read-only recovery port; only an exact terminal result can
settle the original claim, including after expiry. No result means unresolved
evidence, not a retry permit. Migration 000352 prevents old claim replacement
and destructive reset paths. Provider quiescence and operator resolution
remain explicit deployment requirements.


### Retained build settlement evidence

The completed owner row retains the exact original private claim UUID.
Claim-bearing replay checks both that UUID and the original revision plus
validated result; historical completed rows with no retained UUID cannot
certify a claim replay. Diagnostic `ModuleBuildObligation.execution_fence_digest`
correlates live, expired and known completed fences without exposing their
private UUID or granting execution authority. Owner loading and transaction-
bound promotion share the completed lifecycle/evidence decoder.


`inspect_build_obligation_page(after_request_id, max_rows)` returns an
independent bounded snapshot and optional next request-ID cursor.
`inspect_build_obligation(tenant_id, request_id)` reads an exact owner row
under the same complete-visibility maintenance requirement. Valid records
expose the observed attempt and lifecycle times; invalid records do not
certify those values. Neither result grants settlement authority, and the
complete fenced settlement read continues to fail above its total budget.


### Native worker owner authority

`NativeOwnerAuthorityRegistry` is a deployment-owner-only database
registry for `NativeOwnerPeerBinding`, immutable
`NativeOwnerAssignmentIdentity` and mutable compare-and-set
`NativeOwnerGrants` (lease, server receipt, qualification, bundle
publication, admission). No historical-format compatibility, automatic
grants or backfill. The actual lease/publication/qualification/admission
authorizer is `NativeOwnerAssignmentAuthorizer`, created by preliminary
authenticated fingerprint resolution, and independently rechecks the
current peer and exact assigned request/context/policy, DB-clock expiry
and specific grants in the supplied owner transaction while retaining
row locks through settlement. PostgreSQL and SQLite are explicit
supported backends. Revocation and rotation are separate trusted
operator operations; a provision replay cannot modify existing grants.
This boundary creates no installation or serving authority.
