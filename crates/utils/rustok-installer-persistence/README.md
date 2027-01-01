# rustok-installer-persistence

Public surface and contract invariants are documented in [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-installer-persistence` is the SeaORM adapter for installer database
readiness, schema application, durable sessions, step receipts, and reusable
bootstrap persistence. It owns the entity mappings and persistence service for
the schema created by `rustok-migrations`.

## Responsibilities

- Persist installer sessions, state changes, tenant association, and locks.
- Heartbeat running HTTP jobs, atomically quarantine stale rows as
  `recovery_required`, and keep both states inside the global single-job
  admission fence. A stale or ambiguous job is never reset to `failed`.
- Claim installer sessions once and fail closed while an unreconciled session
  (including `recovery_required`) remains; lease expiry alone does not release
  global admission.
- Persist and read redacted step receipts. Within an attempt, each step has one
  immutable receipt. The current fenced owner can replay matching evidence,
  including after the attempt is terminal, without changing timestamps or
  appending another row. Conflicting evidence and ambiguous existing receipts
  fail closed.
- Prepare PostgreSQL/SQLite targets and apply the composed platform migrator.
- Compose tenant, identity, RBAC, and module lifecycle writers for typed seed
  profiles and administrator provisioning without duplicating them in HTTP or
  CLI hosts. The tenant seed adapter resolves the transactional publisher
  from the target database through Events. A broker-bound journal selects Iggy.
  An initialized journal awaiting broker admission blocks seeding.
  The installer validates its requested delivery against the selected
  migration inventory and authoritative database writer before schema/session
  mutation, explicitly applies the requested owner-schema plan, and checks
  the writer again before seed. Iggy requires open journal admission and
  durable subscription evidence; Outbox is the default installation intent.
- Provision the initial active `default` channel through the Channel owner
  after the tenant exists, including for no-demo installations. HTTP and CLI
  use the same path. A retry can finish an interrupted first install without
  duplicating the channel or changing any existing channel or default choice.
  Compositions without Channel do not attempt its storage operations.
- Replay seed module toggles with the original owner-journal revision and reject
  a replay when the currently observed enablement intent has changed. For
  fresh seed enables, pass the compiled release evidence and its
  [settings schemas](../../libs/rustok-settings/docs/README.md) to Modules.
  A fresh enable requires available evidence, including for an empty schema.
- Provide the standalone SeaORM stage adapters for tenant,
  administrator, and effective module set from the installer seed defaults and
  persisted tenant overrides. The shared executor checks the selected seed
  enable/disable outcomes against that observed policy before finalizing.
  The standalone projection still uses seed defaults; it does not certify
  the serving host's active-composition policy.
  The standalone executor uses the rollout port selected by its trusted host.
  The stock CLI currently starts without that binding and blocks apply.
- Share the host-selected `InstallerDeployment` between CLI and HTTP.
  Provision the signed operations release and exact package and component
  bytes outside the candidate role, under trust-controlled local filesystem
  permissions. The installer verifies those bytes and authenticates the
  running controller via its dedicated mTLS identity probe before preparation
  and again before rollout handoff. That probe makes no claim about agent
  identity, staging, recovery, or role readiness.
  Preflight and apply project availability from the same port type. Preparation
  and rollout use the selected provider.
- The opt-in prepared Core provider verifies a separate supervisor-signed
  record containing the exact redacted plan, placement, topology, numeric
  PostgreSQL endpoint and cluster/database identities, staged role digest and
  retained recovery archive digest, and a restore-rehearsal reference. It
  verifies the supplied files, holds a database-local read-only advisory
  reservation against concurrent Core attempts and checks the empty target
  again on the migration connection. Once the shared executor has prepared
  the exact signed instance layout, confirmation uses the existing bounded
  no-replace native cache publisher to stage the verified monolith (or reuse
  exact cached bytes) before the first owner schema write. The authenticated
  operations release and supervisor preparation form one effective authority
  window (later issuance, earlier expiry); private startup probes, the cache
  transfer/publication and the owner transaction enforce it. An expired
  operations release cannot be extended by longer-lived supervisor evidence.
  A missing or invalid cache entry after confirmation blocks rollout; it is not repaired
  after schema writes. The provider submits only one first-install rollout to
  the Modules owner. The native agent separately claims, materializes and
  reports its assignment. This provider does not create a database, perform a
  restore, start a role, or claim health. Its in-memory preparation gate is
  not automatic crash recovery.
- Keep SeaORM and database concerns outside the neutral `rustok-installer`
  contracts and outside HTTP hosts.

## Entry points

- `InstallerPersistenceService`
- `InstallerDeployment`
- `SeaOrmInstallerPorts`
- `SeaOrmInstallerBootstrapPorts`
- `SeaOrmInstallerApplyPorts`
- `backup_target_inventory_sha256` and `inspect_backup_target`: read-only
  target release/inventory comparison through the existing migration and
  signed receipt owners, optionally joined to a bounded reviewed archive
  history and full actual linked module roster; not database or serving admission.
- `entities::install_session`
- `entities::install_step_receipt`

`apps/server` and the platform CLI are adapters over this crate; neither owns a
second mapping or persistence implementation.

## Known Limitations / Pending Implementation

The standard installation schema includes Outbox. An explicit Iggy plan
requires a previously prepared PostgreSQL target with the Iggy schema and
bound writer; this adapter does not provision a broker or replication slot,
create subscriptions or start the publisher. Its gate verifies durable
database admission, not live delivery readiness. The
[Events implementation plan](../../modules/rustok-events-module/docs/implementation-plan.md)
tracks remaining automated provisioning and mandatory startup enforcement.

## PostgreSQL bootstrap test

The signed base-distribution test uses the installer receipt loader, the real
schema ports, and the Modules release and rollout ledgers. A simulated
monolith agent drives the real owner claim/report path and the test verifies
that only the active rollout can produce an installer observation. It does
not launch a native process. Set
`RUSTOK_MIGRATION_SMOKE_ADMIN_URL` to an isolated PostgreSQL instance with
permission to create and drop a fixture database before running the test.

```sh
cargo test --locked -p rustok-installer-persistence --test postgres_base_distribution_import postgres_signed_base_distribution_survives_install_schema -- --ignored --exact
```

## Interactions

- `rustok-installer` owns the neutral plan, state, receipt, seed, and port
  contracts implemented here with SeaORM.
- `rustok-migrations` supplies the globally composed `Migrator`; this adapter
  applies it once for the shared installation database.
- `apps/server` and `rustok-installer-cli` compose this adapter with their
  selected `rustok-distribution` registry and must not duplicate its database
  mappings or bootstrap writers.


Installer seeding refuses an already inactive tenant before applying channel
or seed changes. Final verification requires an active tenant; the shared
executor also checks the verified tenant/admin IDs against the identities
returned by seed and admin provisioning before writing a successful receipt.

Both installer transports check the slug and active tenant together with its
administrator's active Auth identity, system SuperAdmin membership, and
required persisted grants on one database read snapshot. This reports drift
without repairing it or preventing later state changes. Effective module
policy is read separately.

Installer bootstrap assigns SuperAdmin only to an account created during the
same transaction. An existing active SuperAdmin can be reused after
verification without changing credentials or grants. If an ordinary account
already owns the configured email, choose an unused installer email or
complete an explicit RBAC recovery separately; seeding never upgrades it.

### Signed evidence for a native successor

Before a successor can be prepared, `CoreUpdatePreparation::stage` verifies a
distinct `rustok.core_update_preparation` signature with the host-provisioned
trust anchor. It checks the existing instance marker and the signed primary
PostgreSQL identity, admitted bundle, staged monolith hash, recovery archive
and rehearsal attestation, and live operations controller. Modules rechecks
the owner revisions, signed predecessor and live local lease before writing
one idempotent Preparing rollout. The observed release remains unchanged. The rollout authorizer is transaction-bound and rechecks
the exact signed validity window by the database wall clock before commit;
slow topology resolution, lock waits and retries cannot extend the approval.
This decision grants no maintenance, migration, launch, or serving authority.

After the candidate reaches Prepared, the operator can inspect the
credential-free exact drain plan via the same host provisioning. A separate
`rustok.core_update_maintenance` approval signs the plan digest, both
process artifact identities, target, instance, recovery evidence, operator
and a bounded window. The Modules owner rechecks the exact plan and its
database-clock expiry. A drain-only agent may claim one stop window capped
by the maintenance deadline and the predecessor's live lease. A database
constraint also prevents an older controller from writing a longer window.
Legacy undispatched approvals are marked expired without changing their
history and cannot be newly dispatched. Apply Modules migration
`m20261214_000333_native_drain_decision_expiry` before using this command on
an existing installation; authorization never applies schema itself.
Recording the exact, already-dispatched clean exit remains possible after
the window. The installer never reports it from the approval receipt.

Before it contacts the owner, the stock adapter also requires a compatible
`rustok.core_update_rollback_rehearsal` signed by a separately pinned key,
bound to this maintenance decision, the same backup, both exact artifacts and
a physically distinct database. The signed rehearsal identifies the
expanded journal and read/write evidence and must cover the entire approval
window. No commands, migration history changes or database restoration
are authorized by supplying it.

Recovery maintenance uses separate `rustok.core_recovery_maintenance` and
`rustok.core_recovery_target_rehearsal` signatures. The rehearsal must test
the exact retained candidate on a distinct restored database, and the owner
approval callback compares its signed journal digest with the current primary.
Recovery maintenance, worker, traffic and ingress adapters submit verified
commands to Modules; the Modules owner opens and fences the actual
authorization transaction and passes it to the authorizer callback. The
operator-facing adapter does not accept an unrelated caller transaction.
This adapter records a decision only; it never dispatches or restores.
`CoreRecoveryServing` signs the exact healthy reviewed ingress cutover
and authorizes a separate Recovery serving lease. `CoreUpdateActivation`'s
explicit Recovery entry point validates the distinct
`rustok.core_recovery_activation` signature domain and forbids degraded
activation. Both delegate the rechecked decision transaction to Modules;
neither can substitute Update or the read-only Recovery cutover signature.

`CoreUpdateLaunch::verify_for_launch` accepts only the distinct
`rustok.core_update_launch` contract, signed by the independently configured
supervisor. It compares the current Modules plan and recorded stop with the
exact node, rollout, artifact, operator, instance placement, measured PostgreSQL
identity and signed operations-tool release. Signed schema/recovery evidence
is mandatory. It produces only the command for a separately authorized
Modules transaction. The dedicated paused successor host rechecks it against
the measured PostgreSQL and live owner dispatch, then acknowledges its boot
without starting workers or HTTP. The separate update CLI authorizes this
decision through Modules after checking the clean-exit record, stage,
schema and recovery evidence, and live operations tools. It returns an
exact local handoff, not a worker or traffic lease. The opted-in agent can
use it to start one paused successor. The separate worker decision verifies
`rustok.core_update_workers` against its own supervisor key, measured target
and exact owner PID/digest. It authorizes a single local delivery; only the
successor can consume it. The diagnostic readiness check does not enable
business traffic. The optional traffic adapter separately verifies the exact signed readiness
plan, live controller, installed placement and measured PostgreSQL. It
records only a short private loopback decision; publishing ingress is a
different authority. The separate ingress adapter signs the consumed V, exact owner plan,
backend PID and distinct loopback port. In this short window it verifies
the operations-release signature and live mTLS controller identity without
re-reading packages already checked before launch; it does not run a
local tool or bind a port. The renewable serving adapter accepts a distinct signature over the
exact acknowledged ingress receipt, node, target and bounded horizon.
It resolves the authenticated executor from the owner record and returns
an initial lease hint, never an activation or a renewal. The separate
activation adapter verifies the exact generation, artifact, node,
observation digest, target and degraded-readiness decision against its
own signed evidence. Modules rechecks the generation and deadline under
its locks and commits activation with the existing transactional Events
writer. No event transport or schema is provisioned by authorization.
A signed first-install `install apply` cannot update an
installed database: it stops before schema, session or rollout writes, even
when the original evidence is still valid. The stock fixture exercises that
refusal while the existing rollout remains Active and serving.

The ignored signed-base and prepared Core PostgreSQL fixtures use the shared
exclusive supervisor for their one or two independently acquired databases.
Archive, restore and controller/CLI processes are registered before waiting;
native owner-managed work requires verified drain or successful settlement
before it can release the fixture's database retention obligation. The
externally supplied managed Core pilot remains borrowed, not destroyed.
The scoped Test utilities workflow compiles the fixture without running
the heavy native/TLS/backup/restore scenarios.

For the bounded prepared-only Core acceptance, provide an actual independently
built Core `rustok-server` as `RUSTOK_NATIVE_STARTUP_PROBE_TEST_BINARY` without
`RUSTOK_STOCK_INSTALL_CLI_BINARY`. Select `modules.browser-smoke.toml` and
the exact pilot Core features (`redis-cache,mod-translation`), without default
features. Supply the existing disposable PostgreSQL fixture administrator URL
(`RUSTOK_PREPARED_CORE_TEST_ADMIN_URL`), PostgreSQL tools directory
(`RUSTOK_PREPARED_CORE_TEST_PG_BIN`), built artifact controller
(`RUSTOK_PREPARED_CORE_TEST_CONTROLLER`) and isolated mTLS identities
(`RUSTOK_INSTALLER_CONTROLLER_TEST_TLS_DIR`). This directory must contain
the test CA and server identities plus distinct `allowed.*` installer and
`executor.*` agent client certificates and fingerprints.

```sh
cargo test --locked -p rustok-installer-persistence --no-default-features \
  --test postgres_base_distribution_import \
  prepared_core_submits_only_for_the_verified_postgres_target -- --ignored --exact --nocapture
```

The test copies the supplied monolith into private staging before its
intentional tampering tests, signs its actual startup identity, verifies the
same existing provider and checks one owner rollout for the signed image.
It independently expires the supervisor preparation and the operations release
while the exact private child is alive, confirms termination before any
database schema or instance layout, and verifies the supervisor remains valid
in the latter case. It verifies the installer alone populated the canonical native cache, refuses
an unprepared layout or conflicting existing cache and refuses missing or
tampered cache before rollout. The independent native agent then claims that
same assignment over mTLS, materializes the exact bytes and performs its
offline startup probe, durably reporting Prepared. Health and serving are
still unobserved. A supplied binary is never overwritten. The process-only
shell fixture remains the lightweight test
when no image is supplied. The separate stock CLI branch is the managed
serving pilot, not part of the bounded preparation proof. It starts with an
empty digest-addressed artifact cache; the independent supervisor never
copies the selected image into it. The real stock CLI must stage the exact
signed bytes and the agent must materialize the same digest before the owner
can report Active. The pilot verifies the cache, materialization, durable
health/deploy receipt, HTTP and authenticated administrator, and repeat-apply
refusal while the incumbent remains serving. Agent-only fixtures explicitly
stage their own bytes at their own call sites. The pilot initializes Backup's
real independent control ledger in a separate physical PostgreSQL cluster
through the ignored `initialize_native_pilot_backup_control` fixture; the
stock apply never initializes it and there is no synthetic health substitute.

## Fixed installation identity

`installed_tenant_id` returns the unique non-nil UUID across completed
sessions. Repeated completions for the same tenant agree. No completed
session returns `None` so setup can finish. Null, nil or conflicting IDs
are errors. The Tenant owner checks that this workspace is still active.
