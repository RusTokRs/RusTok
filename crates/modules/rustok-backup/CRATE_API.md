# Backup recovery operation storage

The owner backend provides a separate PostgreSQL append-only recovery
ledger. Mandatory native `BackupModule` registers the owner with no application
migrations and a bounded, coarse control-database health probe. It never opens the
restored application database or executes offline capture. Trusted execution adapters verify signatures/current
operator authority before calling it. Records are immutable diagnostic
checkpoints, not cutover or serving permission.

- `rustok-backup-ports::BackupReadPort::overview`: host-only bounded catalog
  and schedule observation, typed redacted errors; the embedded provider
  checks canonical request-scoped host authority before reading configuration.
  The GraphQL root and connected `rustok-backup-cli` use the same port; no tenant ID, actor ID, raw database
  error, archive bytes, path or credential is exposed by the overview.
- `rustok-backup-ports::BackupSchedulePort`: independent Manage-only settings
  snapshot and exact revision command. Returns only enrolled vault UUIDs,
  current configuration or immutable request receipt; no actor input,
  physical pin or execution authority. Uses the same owner schedule CAS.
- `rustok-backup-ports::BackupManualCapturePort`: host Manage-only manual
  settings, exact intent, status and cancellation. Serving admission requires
  the explicitly configured enrolled manual vault and installed execution
  schema. Status/cancellation remain available with admission disabled.
  Only the independently configured worker claims the request; no claim,
  source or mount parameters are accepted by connected callers.
- `rustok-backup-ports::BackupRestoreReviewPort`: read-only exact passport
  versus current native host registry; source/target membership and registry
  version diagnostics only. No installed-release, tenant activation,
  migration or restore admission.
- `rustok-backup-ports::BackupRecoveryStatusPort`: host Read or Manage
  lookup by exact nonzero recovery operation UUID; redacted archive digest
  and bounded ordered checkpoint history, never live health or authority.
  The connected GraphQL and CLI use the same strict response contract.
- `ControlDatabaseConfig`: independently configured private control database
  URI and pinned physical identity.
- `RecoveryLedger::initialize`: explicit initialization of a new empty
  control database, never auto-provisioned during a restore.
- `RecoveryLedger::connect`: open the pinned existing control database.
- `RecoveryLedger::initialize_recovery_claims`: explicit additive offline
  upgrade of a pre-claim ledger; refuses duplicate physical target claims
  without changing historical records. Fresh initialization includes the gate.
- `RecoveryLedger::begin`, `record_migrated`, `record_verified`: append exact
  evidence digests with immutable operation binding and predecessor checks.
  Reviewed atomically reserves one physical target database incarnation
  (cluster system identifier + database OID) for one operation forever;
  exact retry returns the earlier record and a competing operation refuses.
  Missing/incorrect claim schema refuses every recovery checkpoint.
  All writes and exact retries validate the complete ordered prefix, not
  just the preceding digest. Existing empty or contradictory claims are
  refused; only an atomically new claim may receive its first checkpoint.
- `RecoveryLedger::status`: read the requested operation's ordered history
  using the same checked-prefix rule and the installed claim invariant.
  No serving authority.

- `RecoveryLedger::initialize_catalog`: explicit additive catalog schema
  initialization including the passport table; refuses replacement.
- `ArchiveFacts` / `register_archive`: trusted verified-stream diagnostic
  projection, immutable by exact digest with stable replay; does not own
  archive bytes, prove capture coordination, or authorize retention.
- `ArchivePassport` / `archive_passport`: exact immutable diagnostic owner
  declaration and journal digest/count projection, not a recovery plan.
  `initialize_catalog_passports` adds the schema for existing catalogs;
  exact verified archive re-registration supplies absent historical passports.
  `require_catalog_passports` checks provisioning before physical capture.
- `archive` / `archives`: exact lookup and bounded digest-keyset listing.

- `initialize_vaults`, `register_vault`, `require_vault`: explicit additive
  physical vault pin; refuse rebinding/aliases.
- `record_copy`, `archive_copy`: immutable exact archive/vault publication
  receipt after trusted durable readback; not a current availability authority.

- `initialize_retention`, `hold`, `release_hold`, `hold_status`, `archive_holds`: explicit
  additive immutable hold identity and release history. Caller authenticates
  current operator; no serving or deletion authority.
- `retention_review`: bounded snapshot with count, registration age, active
  hold, recovery-reference and copy-record guards; no physical deletion.

- `initialize_manual_requests`, `request_manual_capture`,
  `manual_capture_status`, `pending_manual_capture`, `cancel_manual_capture`:
  independent immutable unclaimed manual intent and cancellation/expiry
  resolution, fixed database-clock deadline, exact replay and a single
  pending request under the shared schedule lock. `initialize_manual_claims`
  explicitly upgrades the shared claim table; `claim_manual_capture` binds
  the exact request/vault and worker ID under the same lock as `claim_due`.
  `CaptureClaim` origin is either Scheduled (revision and due epoch) or Manual
  (request UUID), without inventing a schedule firing. No lease takeover or
  unconditional execution authority. The standalone executor uses the
  shared capture/publication and writer reconciliation path.

- `initialize_schedule`, `change_schedule`, `schedule_status`: independent
  append-only UTC interval configuration, request replay and revision CAS.
- `claim_due`, `abandon_claim`: serialized per-slot claim and explicit
  no-running-capture reconciliation, never execution authority or automatic replay.

- `initialize_capture_publication`, `start_capture`, `finish_capture`,
  `capture_publication`: exact immutable source identity/start and terminal
  archive/vault receipt following trusted physical readback. No automatic replay.

- `initialize_writer_drain`, `record_writer_drain_plan`, `record_writer_drain_phase`,
  `writer_drain_status`: independent exact deployment writer intent and
  immutable observed stop/resume checkpoints. Unresolved intent blocks
  schedule abandonment and terminal publication.

- `initialize_writer_reconciliation`, `acquire_writer_operation`,
  `begin_writer_reconciliation`, `finish_writer_reconciliation`: guarded
  explicit interrupted writer recovery, original-state observation, no
  capture publication or automatic replay authority.
