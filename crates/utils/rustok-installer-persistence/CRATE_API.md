# CRATE_API: rustok-installer-persistence

## 1. Architectural Role & Boundary Enforcement

`rustok-installer-persistence` is the SeaORM persistence adapter for the installer subsystem of RusToK:
- **Zero Host Leakage:** SeaORM entities, migration execution, and database schema mappings remain strictly contained within this crate. Neither `apps/server` nor `rustok-installer-cli` maintain private installer database models.
- **Contract Fulfillment:** Implements neutral ports defined by `rustok-installer`:
  - `InstallDatabasePort`, `InstallSchemaPort`, `InstallBootstrapPort`, `InstallPersistencePort`, `InstallSeedPort`, `InstallAdminPort`, `InstallVerificationPort`, `InstallDeploymentPort`.
  - The bootstrap readback uses the existing static-distribution owner, its database clock and instance actor, checking the exact signed receipt digest against the import acknowledgement and full current plan binding before seed and rollout. No second import or lifecycle writer is added.
- **Migration composition:** Explicitly enables the `rustok-migrations`
  `composition` feature required by its owner-schema and remaining-schema ports.
- **Atomic Bootstrap & Provisioning:** Unifies user creation and RBAC assignment in single-transaction primitives (`AuthUserBootstrapDbWriter`, `RbacRoleAssignmentDbWriter`) to prevent orphaned administrator identities upon role binding failures.
- **Decoupled DTOs:** Public consumer surfaces expose clean data transfer objects such as `InstallStepReceiptItem` and `InstallSessionRecord` instead of raw, mutable SeaORM active models.

---

## 2. Public Surface & Data Structures

### Primary Services & Port Adapters

- `backup_target_inventory_sha256(event_delivery)` derives the exact
  canonical export hash from the linked inventory selected by the existing
  installer schema contract.
- `inspect_backup_target` compares the already owner-verified signed
  bootstrap receipt, its current validity, actual host composition and
  the reviewed inventory digest. The signed plan must be
  `sha256:<canonical export SHA-256>`. `BackupTargetReview` is a diagnostic
  projection with execution and serving authorization false; its signed
  data-contract digest is a declaration, not a verified data contract.
  Optional `BackupTargetHistoryInput` binds the separately selected
  archive/manifest/acknowledgement and bounded candidate file to that same
  actual linked registry and canonical inventory. The complete module
  roster, explicit shared-schema contributors and exact exclusions are checked
  by the migration owner against its linked inventory; none of
  the execution/restore/serving flags can be true. The trusted host must
  supply its actual registry, never an archive or caller-supplied roster.
  Neither function connects to a database or creates an admission receipt.
- `InstallerPersistenceService`: SeaORM-backed persistence manager for installer jobs, sessions, and step receipts.
  - `new(db: DatabaseConnection) -> Self`
  - `create_http_job(job_id: Uuid, session_id: Uuid, submitted_at: DateTime<Utc>) -> Result<install_http_job::Model, DbErr>`
  - `get_http_job(job_id: Uuid) -> Result<Option<install_http_job::Model>, DbErr>`
  - `latest_http_job() -> Result<Option<install_http_job::Model>, DbErr>`
  - `has_succeeded_http_job() -> Result<bool, DbErr>` (historical successful host job, including remote target sessions)
  - `has_running_http_job() -> Result<bool, DbErr>` (legacy narrow query)
  - `has_unresolved_http_job() -> Result<bool, DbErr>` (running or recovery-required)
  - `heartbeat_http_job(job_id: Uuid) -> Result<bool, DbErr>`
  - `reconcile_stale_http_jobs(stale_before) -> Result<u64, DbErr>`
  - `finish_http_job_recovery_required(job_id: Uuid) -> Result<install_http_job::Model, DbErr>`
  - `finish_http_job_succeeded(...) -> Result<install_http_job::Model, DbErr>` (compare-and-set on `status = running`)
  - `finish_http_job_failed(...) -> Result<install_http_job::Model, DbErr>` (compare-and-set with bounded error message)
  - `finish_unstarted_http_job_failed(job_id, session_id, submitted_at) -> Result<bool, DbErr>` (exact identity + `running` CAS, for a host that has not entered execution)
  - `create_session(plan: &InstallPlan, tenant_id: Option<Uuid>, created_by: Option<Uuid>) -> Result<install_session::Model, DbErr>`
  - `record_receipt(session: &InstallSessionRecord, receipt: &InstallReceipt) -> Result<install_step_receipt::Model, DbErr>`
  - `acquire_lock(session: install_session::Model, owner: &str, ttl: Duration) -> Result<install_session::Model, DbErr>`
  - `set_state(session: &InstallSessionRecord, state: InstallState) -> Result<install_session::Model, DbErr>`
  - `set_tenant_id(session: &InstallSessionRecord, tenant_id: Uuid) -> Result<install_session::Model, DbErr>`
  - `get_session(session_id: Uuid) -> Result<Option<install_session::Model>, DbErr>`
  - `latest_session() -> Result<Option<install_session::Model>, DbErr>`
  - `has_completed_session() -> Result<bool, DbErr>`
  - `list_receipts(session_id: Uuid) -> Result<Vec<InstallStepReceiptItem>, DbErr>`
- `SeaOrmInstallerPorts`: Default SeaORM implementation of database, schema, and durable installer-state ports. `event_delivery_available` projects the owning migrator's compiled schema support. The plan-specific schema port verifies the actual Events writer and requested migration layout; Iggy needs a pre-admitted PostgreSQL target.
- `InstallerDeployment` wraps a trusted host's `InstallDeploymentPort<DatabaseConnection>`
  and `InstallerOperationsTools`. It checks the signed operations release,
  the owner protocol and the exact provisioned package/controller/reconciler/agent
  bytes. Both preparation and rollout then require a fresh mTLS probe from
  the configured `GrpcInstallerController` matching the exact verified
  operations release. Identity does not prove staging, recovery, role
  activation, or readiness. The default still advertises deployment unavailable.
- `InstallerDeployment::prepared_core` opts in to first install only. It
  verifies the supervisor signature, rehashes the staged monolith and the
  retained restore-tested archive, matches the normalized plan and exact
  existing PostgreSQL target, then rechecks the actual migration connection
  and both files before the first owner write. Before target reservation and
  again before rollout it uses the shared private native startup probe on
  the exact staged monolith, compares its fresh nonce and actual linked
  composition to the signed topology, and settles the child if either the
  supervisor preparation or the signed operations-tool release expires.
  The later issuance and earlier expiry bind all preparation/cache stages and
  the Modules owner's transaction-clock rollout authorization; accepting a
  rollout does not itself activate the role. The probe has no database
  credentials or serving authority. Once the shared executor commits the exact signed instance
  layout, target confirmation stages the verified monolith through the
  existing bounded no-replace native deployment cache publisher; identical
  bytes may be reused, conflicting entries are never repaired. It rechecks
  target reservation and authority before the first owner write and requires
  the unchanged cache before authorizing rollout. This only supplies inert
  bytes: the independent agent claims, materializes and reports Prepared
  through the Modules owner. A desired or Prepared row is not a successful
  install; convergence with exact role health is required.
- `SeaOrmInstallerApplyPorts<'a>`: Standalone installer executor adapter independent of HTTP host state.
  - `new(registry: &'a ModuleRegistry) -> Self`
  - `with_deployment(deployment: InstallerDeployment) -> Self`
- `SeaOrmInstallerBootstrapPorts<'a>`: Reusable seed and bootstrap adapter composing tenant, user, RBAC, and module lifecycle writers.
  - `new(db: DatabaseConnection, registry: &'a ModuleRegistry, defaults: Vec<String>) -> Self`
  - `apply_seed_profile(plan: &InstallPlan, actor: &str) -> Result<InstallSeedOutcome, InstallExecutionError>`
  - `provision_admin(plan: &InstallPlan, tenant_id: Uuid, password: &str) -> Result<InstallAdminOutcome, InstallExecutionError>`

### Entities & Decoupled DTOs
- `entities::install_session::Model`: Database entity representing an installer session (`id`, `status`, `profile`, `plan_snapshot`, `lock_owner`, `lock_expires_at`, `completed_at`).
- `entities::install_step_receipt::Model`: Step-level receipt entity tracking inputs, checksums, and diagnostics.
- `entities::install_http_job::Model`: Asynchronous HTTP install job tracking submit, start, completion, and sanitized errors.
- `InstallStepReceiptItem`: Decoupled serializable DTO for installer receipts.

---

## 3. Error Contracts & Edge Case Guarantees

- **Bounded & Sanitized Error Disclosures:** `bounded_http_job_error_message` prevents connection strings, raw passwords, and internal infrastructure exceptions from being stored in public job records.
- **Job Output Size Capping:** HTTP installer job outputs exceeding 256 KB (`MAX_HTTP_INSTALL_JOB_OUTPUT_BYTES`) omit bulky payloads to protect the persistence store.
- **Lock Owner Validation:** Empty or whitespace-only lock owners are rejected with an explicit validation error.
- **Lease TTL Validation:** Lock TTL must be 1–86,400 seconds; zero, negative, and over-limit durations are rejected. Timestamp addition is checked and returns an error instead of panicking on overflow.
- **Postgres Database Provisioning Validation:** URL scheme verification (`postgres` / `postgresql`), non-empty database names, non-empty usernames, and strict SQL identifier quoting (`quote_ident`, `quote_literal`).
- **Production Environment Seed Guard:** Rejects `SeedProfile::Dev` when `plan.environment.is_production()`.
- **Seed lifecycle replay:** The deterministic tenant/module/direction/actor key
  reuses the owner journal's original revision. Missing historical revision,
  conflicting command identity, and a later observed change to the requested
  intent fail explicitly; the final intent read does not lock out later writes.
  Fresh enables fail before journal admission when the admitted release cannot
  supply its schema. Current releases do not yet supply it, so new seed enables
  remain blocked; exact completed-command replay and disable remain available.

---

## 4. Concurrency & Concurrency Models

- **Compare-and-Set Job State:** success, failure, and `recovery_required` transitions only update a `running` row. Heartbeats also update only `running`; late heartbeats and terminal writes cannot revive or overwrite a quarantined job.
- **HTTP Job Liveness:** the host refreshes `updated_at` every 30 seconds. A compare-and-set reconciliation moves rows older than five minutes from `running` to `recovery_required`; the unique expression index gives both statuses the same admission key.
- **Serializable Lock Acquisition:** PostgreSQL and MySQL begin lock acquisition in a `Serializable` transaction. SQLite uses the conditional session-claim update as its write fence.
- **Fail-Closed Global Admission:** A session is claimed only from `draft` with `lock_owner IS NULL`, and cannot be claimed twice. Any other unreconciled session with a recorded owner blocks a new apply even after its lease expires. `recovery_required` blocks admission even if its owner has been cleared; completed, safely failed, and freshly cleaned sessions release the gate.
- **No Lease-Expiry Takeover:** Expiry is not proof that the old process stopped. Stale sessions require explicit reconciliation before another apply can start.
- **Owner Enforcement Boundary:** Adapters generate unique per-attempt owner values, and `record_receipt`, `set_state`, and `set_tenant_id` compare the current owner and attempt generation under a database transaction. This does not authorize expired-lease takeover, resume a crashed executor, or reconcile already begun external effects; those remain separate recovery work.
- **Atomic Administrator Provisioning:** Admin identity creation (`ensure_user_on`) and SuperAdmin role assignment (`assign_role_permissions_on`) occur inside a single database transaction. Any failure triggers rollback, ensuring zero orphaned identities without roles.
- **Terminal Session Permanence:** Completed installer sessions permanently record `completed_at`, and `has_completed_session()` remains `true` even in the presence of subsequent failed recovery attempts.

---

## 5. Audit History & Verification Evidence

- **Installer HTTP job quarantine (2026-11-24):**
  - Added a 30-second host-job heartbeat and a five-minute stale threshold.
  - Stale jobs become `recovery_required`; an expression index enforces one
    unresolved job across `running` and `recovery_required`.
  - Recovery is fail-closed only; no automatic resume, lease takeover, or
    remote target-effect reconciliation is claimed.
  - Verification was not run at the user's request.
- **Installer lease hardening (2026-11-18):**
  - Added one-time draft-session claims and a fail-closed global admission gate that
    retains unfinished and `recovery_required` sessions after lease expiry.
  - Extended serializable acquisition to MySQL and retained PostgreSQL; SQLite
    obtains a write fence through the conditional claim update.
  - Bounded TTLs to 1–86,400 seconds and guarded timestamp addition against overflow.
  - Added regression coverage for same-session re-claim, expired-lease blocking,
    recovery-required blocking, final-state release, and TTL bounds.
  - Verification was not run in this task at the user's request; see the server
    implementation plan for exact commands.

- **Phase FS-09 Component Audit (2026-10-31):**
  - Standardized `Cargo.toml` with workspace metadata (`repository.workspace = true`, `rust-version.workspace = true`, `readme = "README.md"`, `rustok-migrations.workspace = true`, `[package.metadata.docs.rs]`).
  - Audited 6 Universal Logic Dimensions across session records, step receipts, serializable lock acquisition, atomic principal provisioning, and state transitions.
  - Fixed cross-crate migration dependency gap in `rustok-commerce` where outdated cart migration `m20260325_000102_create_cart_tables` was referenced instead of canonical `m20261029_000101_create_cart_schema`.
  - Added comprehensive `contract_tests.rs` verifying session persistence, state transitions, lock competition rejection, whitespace owner validation, and receipt roundtrip conversion.
  - Verified 6/6 unit tests and 5/5 integration tests:
    - `cargo test -p rustok-installer-persistence --lib`: 6 tests passed.
    - `cargo test -p rustok-installer-persistence --test completion_guard`: 2 tests passed.
    - `cargo test -p rustok-installer-persistence --test admin_provisioning_atomicity`: 3 tests passed.
  - Clippy verification: 0 warnings with `-D warnings`.



The installer and managed Core startup share
`CoreInstallPreparation::verify_trusted_signature`. The trusted caller selects
the verification key; the verified envelope is not permission to serve.
`CoreInstallTarget::require_endpoint` rejects redirected connection URLs;
`CoreInstallTarget::inspect` measures the connected primary, not the URL.


### Settings evidence for fresh module enablement

Hosts supply `InstallerStaticModuleSettings` from their compiled distribution
and use the exact reviewed composition identity. It is not a request DTO.
The portable executor verifies and imports the admitted distribution before
seeding. The seed adapter rejects mismatched identities and passes the
owner-validated schema to the lifecycle writer so missing defaults are
normalized transactionally. Unknown schema evidence still fails closed for a
new enablement; existing immutable receipt replay retains its former behavior.

`observe_backup_composition` takes the actual host-linked composition
identity, registry and selected event-delivery profile and emits
`BackupCompositionObservation` with exact data-free archive evidence bytes
and digests. The offline page snapshot is domain-separated from tenant
queries. It shares the native roster/owner accounting with
`inspect_backup_target`, whose signed review now reports the recomputed
registry digest and schema-only contributor list. Neither is a release or
source attestation on its own, or permits database access or serving.
