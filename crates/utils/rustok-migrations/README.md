# rustok-migrations

`verification::observe_postgres_migration_journal` returns a bounded,
read-only snapshot of installed migration names and applied timestamps,
in bytewise name order. Installer Recovery uses it to compare the current
journal with an independently signed retained-artifact rehearsal.

Public surface and contract invariants are documented in [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-migrations` is the neutral platform schema-composition crate.

It combines the platform-owned SeaORM migrations with migration sources
exported by selected domain modules and validates declared cross-module
ordering.

## Responsibilities

- Compose platform and selected module migration sources into one ordered
  `Migrator`.
- Validate declared cross-module migration dependencies.
- Keep schema composition independent from HTTP routing and executable hosts.

The selected Ecommerce Order lifecycle smoke applies the real
`checkout-schema` migration inventory on a uniquely owned PostgreSQL
database from `template0` using the step runner. It exercises the actual
Order service and native Flex donor binding, with real tenant and customer
rows. Run the exact ignored case with `RUSTOK_MIGRATION_SMOKE_ADMIN_URL`
on a disposable server:
```sh
cargo test --locked -p rustok-migrations --no-default-features --features checkout-schema --test ecommerce_schema_smoke order_service_supports_order_lifecycle_on_migrated_schema -- --exact --ignored
```
The other Cart, Commerce, Customer, Fulfillment,
Inventory, Payment and Region cases retain the SQLite test migrator;
their current runtime verification remains pending. All service runtime
features are dev-only; normal composition selects only owner schema features.
The PostgreSQL-only Product variant image attachment step remains in the
production inventory and is explicitly excluded from the portable test plan.

## Interactions

- `rustok-installer-persistence` applies `Migrator` once for the shared
  installation database.
- `rustok-installer-cli`, selected by `rustok-cli`, exposes `migrate up` and
  `migrate status` without importing `apps/server`.
- Domain modules export their own `MigrationSource` implementations; this crate
  aggregates them but does not own their tables or migration logic. Blog,
  Forum and Forms contribute through the `migrations` features of their owner
  packages without enabling `server`, so migration history remains available
  even when their runtimes are omitted. AI provides
  its six historical owner migrations through the `migrations` feature of
  `rustok-ai`, without enabling its server feature. Its three historical
  platform migrations remain unchanged. Alloy contributes all eleven migrations
  directly through `AlloyModule`, with its original DDL helpers. Flex
  contributes directly through `FlexModule` with all nine migrations, dependency
  and safety metadata. Its shared generation DDL remains in the Flex module
  and its historical foundation schema is still required by donor migrations.
- The wired persisted scaffold declares a dedicated `<module>-schema`
  feature depending on `composition-base` and the owner package. Its
  migration source is guarded by that exact feature, the generated server
  `mod-<slug>` feature forwards it, and the historical full `composition`
  includes it. A scoped build can omit the owner without an unresolved
  migration reference. The CLI's full migration inventory retains the added
  owner. Media and Profiles also provide their historical
  inventory via owner-local `migrations` features, without linking Media
  processing, Profiles presentation or their domain runtime adapters.
  The migration plan remains independent of per-tenant
  enablement. The scaffold matrix compares the exported executable inventories
  to verify that the new step follows the existing history.

The `rustok-migrate` binary can also be built with `composition-base` and
the exact owner schema features resolved from the selected host Cargo graph.
The browser smoke workflow uses that graph to install and verify the disposable
database before booting the matching server with automatic migration disabled.
It does not use a full historical migration plan to provision a scoped host.
The full-plan PostgreSQL migration smoke remains separate.

### Independent stock schema boundaries

`moderation-schema` selects Moderation and platform prerequisites only.
Moderation's DDL does not reference Checkout/Fulfillment tables. When
`checkout-schema` is independently selected, the composer uses the owner's
historical Checkout predecessor so the complete historical plan and its
declarations are unchanged. Without Checkout it uses the independent owner
chain; all four migration identities and DDL remain unchanged.

`digital-key-schema` explicitly selects the Digital Key owner migrations.
Digital Case and the full historical composition retain them; Core and Content
omit them. The standard journal binding includes the absent Digital Key owner
and all other omitted schema owners. Old Core/Content databases created with
the previous broader compiled inventory retain their original marker, history
and tables; the narrower build rejects these rather than relabeling the
database, dropping tables or marking migrations applied. Use a fresh
disposable database for new scoped tests; persisted installations require a
separately governed transfer or compatible retained composition.

The exact Content server and CLI dependency graphs are checked by the
installer preparation `--verify-content-boundary` option against the shipped
owner catalogs. Transport-neutral ports are not owner implementations.


The crate does not depend on `apps/server`. The HTTP host owns request runtime
only; operational schema changes are invoked through the platform CLI or the
installer workflow.

## Direct session refresh history

The session evidence integrity migration rejects SQLite replacement by hidden
rowid on both sessions and replay history, and prevents changing a session's
rowid. This protects existing replay evidence even with recursive triggers
disabled. Auth's permanent credential witness separately retains current and
historical session digest claims across session cleanup.

`m20261125_000001_create_session_refresh_history` adds session-owned replay evidence and
backfills the last available rotated digest. The table is portable PostgreSQL/SQLite
storage with a session deletion cascade; rollback drops historical evidence and must
not be used with live new-version sessions. The backfill fixture is declared in the
platform backfill register. Runtime migration checks are pending.

## Account recovery revision

`m20261126_000050_add_user_recovery_revision` adds a nonnegative monotonic
user-row revision and database-specific PostgreSQL/SQLite triggers. Existing
rows start at zero; previous link subjects are rejected by the new Auth
reader rather than backfilled. Stop older binaries before cutover; do not
downgrade with outstanding recovery links. See the
[Auth ADR](../../../DECISIONS/2026-11-26-auth-recovery-revision.md).

## Legacy Email settings scrub

`m20261213_000900_scrub_legacy_email_settings` is owned by the platform
settings schema. It clears only obsolete `platform_settings.email` documents
on PostgreSQL and SQLite, retaining row identity, revision and audit metadata.
It does not inspect, log or copy old payloads. The data cleanup is replay-safe;
the down step does not restore secret values. The backfill register and a
portable predecessor-schema test cover scoped cleanup.

For an existing installation, stop old server binaries before the cutover,
rotate any historically stored SMTP credentials at the provider, and deploy
the new credentials through deployment configuration. Protect existing backups,
replicas and archived WAL under the retention policy; SQL cleanup is not
physical erasure. Never downgrade to the old tenant SMTP write path. Migration
execution and credential rotation require operator evidence.

## SQLite unit-test schema

`identity::migrations()` is available without default features and returns the
same shared tenant/user/session/authorization creation migrations consumed by
the production composition. Scoped fixtures use it to satisfy actual foreign
keys instead of recreating foundation tables. It is a creation prefix, not a
replacement for later owner migrations or the production `Migrator`.

`Migrator` is the only production schema composition path and always includes
every selected migration. `SqliteTestMigrator` is restricted to repository unit
tests that exercise portable service behavior on SQLite. It excludes the
explicitly PostgreSQL-native migrations that depend on PostgreSQL functions,
triggers, enum semantics, or constraints; those migrations remain covered by
PostgreSQL integration tests.
Register new PostgreSQL-only owner steps in the SQLite exclusion list in the
same change. The portable-schema test applies the plan to an empty SQLite
database and checks the migration journal against the selected inventory.

Narrow SQLite component fixtures must use
`sqlite_test_migration_is_compatible` when selecting their own migration
subset. This is a test-environment boundary, not a deployment fallback or a
second production schema contract.

## Planned Module Release Safety Integration

The
[module release and rollback plan](../../../docs/modules/module-release-rollback-plan.md)
keeps this crate as the trusted neutral migration executor.
`rustok-modules` owns update mode, the exact digest-bound migration phase plan,
fences, checkpoints, and recovery outcome; `rustok-migrations` validates and
executes only that authorized phase and returns an idempotent receipt. It does
not choose a rollback target, restore policy, or finalization time.

The initial installer may still apply the complete selected schema. A
production module update must not invoke an unbounded “up to latest” migrator:
it executes only the approved additive, backfill, or separately authorized
finalization phase. Process loss and unknown executor outcomes must reconcile
against the exact migration identity before any retry.

## Entry point

- `rustok_migrations::Migrator`

## PostgreSQL latest-step rollback rehearsal

The fresh PostgreSQL rollback smoke still requires the latest ordinary
migration to roll back exactly one step and reapply. The Modules owner
migration `m20270102_000366_static_settings_schema_identity` deliberately
refuses down: removing the digest would discard persisted schema identity.
For precisely that migration, the smoke seeds a tenant settings document and
its digest-bound archived schema, expects the exact refusal twice, and checks
that owner rows, columns, constraints, indexes and the complete migration
journal (including timestamps) are unchanged, with no pending migrations.
An unrelated error or a successful down is a failure. The production
migration and append-only plan policy are unchanged.

## Shared migration assessment

`schema_diff` and its supplied-operation classifier are available independently
of `composition`, alongside the PostgreSQL observer. They consume the canonical
`rustok_core::MigrationSafetyAssessment`; the module control plane consumes that
same fact type without importing this crate or its domain composition.

Maintenance and unknown assessments cannot become safe through missing reason
text. Locking foreign keys retain diagnostics, opaque raw SQL and empty operation
coverage remain unknown. Adding a column requires maintenance because the
summary does not prove `ACCESS EXCLUSIVE` lock duration or default/rewrite safety;
concurrent index creation requires nontransactional recovery evidence. The assessment is
the source of truth; there is no separate automatic-eligibility boolean on
`MigrationDryRunReceipt`. Schema/plan summary hashes encode array boundaries.
The target schema digest is still a projection, not an observed database digest.
These summaries grant neither deployment nor consolidation admission.

```powershell
cargo test --locked -p rustok-migrations --no-default-features --lib schema_diff
```

## Migration consolidation design

The [consolidation decision](../../../DECISIONS/2026-11-03-migration-consolidation.md)
extends this crate's existing composition and execution responsibility with
PostgreSQL catalog observation and isolated reference/candidate verification.
Domain owners retain migration code, data transformations and independent
invariant assertions. Release tooling owns immutable publication evidence.

The developer workflow is implemented in Rust behind `cargo xtask migrations`.
`xtask` orchestrates source snapshots, candidate files and reports, while this
crate owns database observation, schema/data comparison and migration execution.
Use scoped owner tools through a process boundary to keep `xtask` independent
from this crate's complete domain-module dependency set.

The [canonical guide](../../../docs/guides/safe-database-migrations-and-squashing.md)
records the agreed stable-release policy, current tooling limitations and the
ordered implementation gates. The PostgreSQL observer and fresh-install runner
are implemented; release sealing and full replacement admission remain pending.
Existing `schema_diff` operation summaries and projected target
digests do not observe a PostgreSQL database or certify consolidation safety.

Implementation must reuse the real `Migrator`, installer bootstrap entrypoints,
`MigrationSource` dependency/safety metadata and PostgreSQL fixture harness.
The current composed exporter covers the crate's compiled module set. Separate
distribution/profile selection needs executable wiring and its own evidence.

### Installer schema boundary

`apply_installer_owner_schema` selects the tenant, installer session and attempt
generation, registry publication, and static-distribution migrations from the
composed plan. It checks that the selection contains its declared prerequisites
and supports transactional execution. It validates the shared journal against the
complete composition and applies pending steps from the selection in one
transaction. On PostgreSQL it takes the stepwise runner's writer lock for that
transaction. Previously applied platform and module steps can coexist with an
older installer schema. Unknown journal identities reject the bootstrap.

`apply_installer_remaining_schema` applies the rest of the composition after the
installer's base-distribution import or revalidation has succeeded. On
PostgreSQL it requires the owner steps in the shared journal. It uses the same
writer lock and resolves pending migrations against the complete plan inside
each transaction. Each remaining step commits with its journal entry so an
interrupted install resumes with its previously committed steps intact.

With `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` set to an isolated PostgreSQL instance,
exercise the two schema stages and installer retry with:

```shell
cargo test --locked -p rustok-migrations --test postgres_zero_migration_smoke postgres_installer_schema_preserves_the_owner_boundary -- --ignored --exact
```

### Iggy schema candidate

Build the migration tools with the opt-in `iggy-schema` Cargo feature to
rehearse this plan on disposable databases. A default build rejects that
schema, including when it encounters a journal bound by a rehearsal build.
With the feature enabled, `apply_installer_owner_schema_for` can bind a fresh
PostgreSQL database to `InstallationSchema::Iggy`. The first migration journal
entry identifies the Iggy plan, and commits with the other owner steps.
The remaining installer phase and plain `rustok-migrate status` and `up`
select the plan from that journal. An existing standard journal rejects an
explicit Iggy request. `rustok-migrate up --schema iggy` also exercises the
fresh plan directly in a disposable database.

The Iggy plan keeps the shared owner receipts and Forum guards. The existing
standard inventory continues to supply `sys_events` for Outbox. Release
admission and the installer request binding are tracked in the
[Events plan](../../libs/rustok-events/docs/implementation-plan.md#before-the-first-stable-release).

### Verification tool

`export-migration-plan --output FILE` exports the same validated composition
used by `Migrator`. Its `schema_version: 1` and ordered `migrations` name list
remain available to append-only and backfill checks. Ordered `entries` add
the platform/module owner, declared `after` edges, optional owner safety/phase
metadata, and the exact `use_transaction` declaration (`null`, `true`, or
`false`). Both projections come from one retained executable inventory;
module ownership comes from `RusToKModule::slug()`, without another registry.
`ModuleMigrationSource::new` derives that slug by static dispatch and retains
only the narrow `MigrationSource` port. The operational inventory does not store
full module lifecycle/runtime-extension vtables. This does not remove the
composition's Cargo dependency tree; binary-size effects remain unmeasured.

The [plan comparator](../../../scripts/verify/verify-migration-plan-compatibility.mjs)
uses both projections in its `--protected-prefix` mode to verify declared
owner, dependency, safety and transaction immutability against a supplied
nonempty prefix. The guide describes the remaining release authentication and
source verification requirements.

Composition rejects duplicate identities/owners, foreign or absent declaration
subjects, duplicate safety/dependency declarations and edges, missing dependency
targets, and cycles. Cross-owner dependency targets remain supported. Missing
safety metadata is explicit `null`, never additive-safe evidence. The exporter
and operations CLI propagate typed composition errors before database work.
The SeaORM database entrypoints validate the composition before creating the
journal or reading migration status. Read-only status keeps the database intact.
Consumers that need the executable list and its errors use `Migrator::inventory`
and receive the same inventory used by database execution.
Ownership identifies the contributing migration source; it does not infer
table ownership, confine SQL effects, or confer module authority.

This is a diagnostic declaration inventory. It does not hash source inputs,
resolve transitive build provenance, certify observed safety, or seal a release.
The existing `xtask migrations verify-fresh` consumer binds the exported bytes
and runner/exporter digests to its source snapshot, lockfile, configuration and
normalized Cargo normal/build resolution. Source collection stays in `xtask`;
the exporter does not assert its own Git/build provenance. Workspace feature
unification and external/generated/native inputs remain explicitly incomplete
in that partial report. See the [orchestration contract](../../../xtask/README.md#migration-consolidation-commands).
The existing migration infrastructure approval check also protects the extracted
inventory implementation and its regression source, alongside the exporter.

The neutral library check (`cargo test --locked --offline -p rustok-migrations
--no-default-features --lib`) passed 24 tests, including all eight inventory
regressions. The isolated PostgreSQL observer test remained ignored.

After the Rig 0.46 adapter update, the default composition passed 11
inventory-related tests and four targeted owner coverage and RBAC repair tests.
The saved pre-cutover export and the new `export-migration-plan` output match
all 581 names in exact execution order. The new entries cover 38 platform
migrations and 543 migrations from 43 modules. The exporter was built with
`rustok-outbox/test-transport-fallback` to reuse the test build's feature graph.
This verifies inventory identity and order. PostgreSQL equivalence and release
admission require their own evidence.

The default `composition` feature preserves the complete existing `Migrator`,
installer entrypoints and exports. Build the independent observer without that
domain dependency tree:

```bash
cargo build --locked -p rustok-migrations --no-default-features --bin verify-migrations
```

`verification::observe_database` observes PostgreSQL 16 through one repeatable
read transaction and the matching exported `pg_dump` snapshot. It retains schema
definitions, ownership and privileges, database/role settings, internal trigger
states, index readiness, supported extension definitions, sequences, and exact
ordered table row multisets. Text representations preserve numeric precision,
SQL NULL, duplicates and JSON source values. Each journal must match its own
executable plan; consolidated journal identities may differ.

The PostgreSQL observation regression uses two exclusively acquired
`template0` databases in the shared group supervisor. A partial creation
failure cannot authorize removing the colliding database. Bounded opaque
observer processes must settle successfully before fixture cleanup is allowed;
an uncertain process/reader failure retains the owned group for recovery.
The production verification algorithm and role/template-specific harness
remain unchanged.

The observer requires complete read privileges and quiescent fixture writers.
Fixture URLs explicitly name their host, user and database and currently do not
accept query options or fragments. IPv6 and percent-encoded identities are
supported; connection fields are passed through a cleared libpq environment.
It fails on inaccessible/RLS-filtered data, unsupported extension state, foreign
tables, large objects, subscriptions, incomplete indexes, missing journals, tool
failures or limits. Current limits are 100,000 rows and 64 MiB across fixture
tables, 1 MiB per row, 64 MiB schema output, 30-second SQL statements and a
120-second dump process. Supported extensions are `plpgsql` and `pg_trgm`.

`verify-migrations fresh` runs each `rustok-migrate up/status` binary from its
source root against a newly created fixture database and login. It observes and
removes the original fixture before creating the candidate fixture. Both use
the same generated names so ownership and grants can be compared directly.
`up` uses `execution::StepRunner`, which loads the plan once and accepts only a
duplicate-free journal matching a prefix of that plan. It applies one migration
at a time and checks the complete committed journal prefix before emitting a
confirmation. A dedicated single-connection PostgreSQL pool holds the session
advisory lock on the execution backend itself. Connection replacement is
forbidden: session loss cannot leave a migration running on an unlocked backend
or silently reconnect midway through a step. A failed or cancelled step poisons
the runner; callers close it before reconciling through a new session.
Plans containing nontransactional steps are rejected before connecting until
their owner-proven recovery contract is supported. No step is implicitly made
transactional.

The fresh comparison checks the expected Channel and RBAC invalidation
generations against each applied journal. PostgreSQL advances Channel's
generation by six during the lifecycle repair and RBAC's by one for each
of the artifact-grant and static-relation guard migrations. The timestamp
exception requires matching generations and a valid install window on each side.

### Bounded execution

`StepRunner::connect_phase(url, complete_plan, ExecutionPhase)` restricts that
same executor to a nonempty, contiguous phase. The request names the complete
ordered `expected_prefix` and the exact ordered `steps`; their concatenation
must match the beginning of the full compiled composition. The journal must
end inside the phase, including its prerequisite and completed boundaries.
Missing prerequisites and history beyond the end are rejected before journal
installation. Pending steps and execution stop at the terminal boundary even
when later steps exist. Restart revalidates the same phase and committed prefix.
Nontransactional steps outside the selected phase are not executed and do not
prevent this phase from running.

The CLI uses this same path:

```json
{"expected_prefix":["create"],"steps":["backfill"]}
```

```powershell
rustok-migrate up --phase phase.json
```

Names above are illustrative; use the exact compiled identities. Both fields
are required, unknown fields are rejected, and the file is limited to 1 MiB.
Phase completion does not mean that the full schema is current; use `status`
for that check. Bare `up` preserves full-plan installation/verification behavior.
See the [bounded execution decision](../../../DECISIONS/2026-11-05-bounded-migration-execution.md).

This request restricts execution; it grants no release or module authority.
Production updates still require owner admission, observed-schema/source/build
binding, fences and durable operation receipts. SQL side effects remain owned
by each migration. The installer's sparse bootstrap entrypoints remain separate.

### Isolated restored-history execution

The [restored journal migration phase ADR](../../../DECISIONS/2026-12-26-restored-journal-migration-phase.md)
adds a **distinct** typed recovery boundary, not a relaxed ordinary prefix
or CLI command. `plan_restored_migrations` takes the actual target
MigrationInventory, original applied name/timestamp/contributor rows and
explicit excluded owner set, retains absent excluded history, checks active
contributor/prerequisite and transactional eligibility and derives the exact
pending steps in canonical target order. An independent earlier migration
may be pending without rewriting a historical applied row.

`StepRunner::connect_restored_phase` rederives the exact list and uses its
same non-reconnecting session, advisory lock and migration commit path.
It checks the explicitly named isolated database, its non-superuser owner,
PUBLIC CONNECT denial and original journal rows/timestamps plus exact
committed new prefix. It never creates or edits a journal to satisfy a
restore plan. Recovering from a failed phase requires a fresh connection
and reconciliation of the same reviewed plan. A phase is not an admission
receipt: owner-authenticated code/schema, archive and target trust, source
data ownership, external effects, tenant/RBAC and serving authorization
remain separate. [Platform Backup Roundtrip run 51969143925](https://github.com/RusTokRs/RusTok/actions/runs/51969143925)
on `b037b4f8` passed the physical fixture using the actual target composer
and isolated restored-phase runner: one excluded historical row was kept,
two active pending steps committed, and the original captured timestamps
remained exact. Failure/restart preserved a committed pending prefix and
replay did not execute again; conflicting contributors, unmet prerequisite,
wrong target/order, changed timestamp and ordinary-prefix execution were
refused. No production partial serving is mounted.

The target executable exposes the explicit offline command
`rustok-migrate restore-phase --schema standard|iggy --isolated-target --acknowledge SHA request.json`.
The request is prepared from a verified archive and private full or partial
reviewed import receipt by the backup CLI. Both modes share the same request
and runner; the full mode requires every captured owner and no exclusions.
The request carries the general `import_acknowledgement_sha256` field;
reprepare transient requests generated before this change. The adapter requires its exact digest
acknowledgement and compares the SHA-256 of the actual linked inventory's
canonical export bytes before connecting. It selects the explicit compiled
schema instead of guessing from sparse history; full and phase `up`
continue to use ordinary admission. The same restored-phase runner
rechecks the target and executes only the verified pending boundary.
This operation is restricted to an isolated operator-controlled database,
not a production authorization or serving receipt.
[Run 51970685540](https://github.com/RusTokRs/RusTok/actions/runs/51970685540)
on `21967c28` passed twelve exact unit invocations, both physical fixtures,
scoped formatting and `cargo check --locked -p rustok-migrations
--no-default-features --features composition-base --bin rustok-migrate`.
The physical fixture exercised the real backup CLI handoff and shared
adapter with synthetic executable owners; changed acknowledgement,
compiled inventory and scope marker were refused. This is not an
executed stock cross-scope restore.

The Standard scope-binding marker is a separate installer admission fact
currently represented in the journal, not a domain migration. Its existing
feature-derived name and fresh-only implementation are kept together in
`src/standard_binding.rs` so local compiled-source discovery can attribute
the exact historical marker without including unrelated or disabled
composition source. The migration name, SQL, ordering and guard are unchanged.
This pre-release source relocation changes the file-path fingerprint; an
older manually fingerprinted marker must not be treated as matching merely
because its name matches. No archived evidence is rewritten. A different
scope marker or Iggy marker fails this path explicitly. Moving scope
binding into separately admitted installation composition state, or
another owner-proven non-destructive rebinding contract, is required before
arbitrary differently scoped stock builds can serve restored data; no marker
is deleted, forged or re-executed on a populated database.

The recovery planner and archive preview now share one read-only binding
classifier: unmarked, scoped Standard and Iggy declarations; exact same,
Standard scope change, or unsupported layout change. Ambiguous, malformed
or foreign-owner reserved markers fail closed. An unmarked declaration
alone proves no layout. The separate admission design is recorded in the
[restored journal ADR](../../../DECISIONS/2026-12-26-restored-journal-migration-phase.md#standard-composition-change-and-layout-admission).
[Run 51975747318](https://github.com/RusTokRs/RusTok/actions/runs/51975747318)
on `e8ef75ba` passed thirteen exact unit invocations, both physical
fixtures, formatting and stock composition-base CLI build; ambiguous
and foreign-owner markers were refused. No ordinary host, installer or
update behavior changes. [Run 51979751467](https://github.com/RusTokRs/RusTok/actions/runs/51979751467)
on `6f4d2733` passed fourteen exact unit invocations, both physical
fixtures, scoped formatting and the stock binary compile check.
The full reviewed handoff applied interleaved pending steps on synthetic
owners, retained exact history and replayed without writes.
The installer can now compare its linked inventory's canonical digest
with the independently signed target release and reviewed target digest;
[Installer CLI run 51981334643](https://github.com/RusTokRs/RusTok/actions/runs/51981334643)
passed the actual Core binary and sixteen exact installer invocations;
[archive regression 51981334633](https://github.com/RusTokRs/RusTok/actions/runs/51981334633)
was also green. Cross-scope execution remains closed.

The reviewed restored-phase request now requires the observed PostgreSQL
cluster system identifier and database OID as well as its isolated name.
The same catalog query is used by the importer and migration owner; the
locked non-reconnecting session revalidates the identity, primary and
isolation facts before and after every migration. Wrong same-name database
or a different incarnation cannot satisfy the binding. The restore operator
must already have read access to `pg_control_system()`; the runner does
not grant permissions. This is a physical identity observation, not an
authenticated endpoint, archive, current operator or serving receipt.
Old transient requests require a newly reviewed import.
[Run 51985886227](https://github.com/RusTokRs/RusTok/actions/runs/51985886227)
on `d92e15fd` passed fifteen exact unit invocations, both physical
fixtures, formatting and stock CLI compilation; denied catalog permission,
wrong OID and same-name foreign cluster were refused.

The existing `export-migration-plan` binary is available with
`composition-base` as well as the full composition. It exports the actual
selected inventory without enabling unrelated modules merely for export.

For a changed Standard composition, `review-standard-scope` is a
separate read-only command consuming the reviewed archive's candidate
request. It reuses the canonical restored planner and exact linked
inventory digest. Only a changed Standard declaration is eligible;
the prior platform marker is retained as history, the target marker is
deferred, and no domain migration may depend on the deferred marker.
The result exposes pending data steps and explicit false execution/serving
authorization. Neither marker is applied by the command. The ordinary
restored-phase runner continues to reject this candidate. Targeted synthetic
handoff and stock Core CLI planning passed in
[run 51987664635](https://github.com/RusTokRs/RusTok/actions/runs/51987664635)
on `a1ab15e0` (fifteen exact unit invocations, both physical fixtures,
formatting and actual stock Core exporter plus read-only command).
The ordinary write path refused the scope candidate.

### Signed isolated Standard scope execution

A separate command is available on the target executable for independently
authorized isolated DDL. The reviewed archive digest is not permission.
The authorization contract `rustok.backup.standard_scope_execution.v1`
uses canonical JSON, Ed25519 and the preconfigured recovery authority key;
it binds the exact request acknowledgement, actor/operation/policy,
signed target release receipt, reviewed source compatibility/target schema
evidence digests and validity (at most one hour). The external authority
must verify these facts/current policy before signing. The migration tool
does not issue permits, resolve release revocation or verify opaque evidence
references independently.

```sh
RUSTOK_RESTORE_AUTHORITY_PUBLIC_KEY=<trusted-key-base64> \
  DATABASE_URL=<isolated-target-url> rustok-migrate restore-standard-scope \
  --isolated-target --acknowledge <request-sha256> \
  --authorization <signed-permit.json> --completion <new-private-receipt.json> scope-review.json
```

The target uses the same linked inventory, non-reconnecting writer lock,
database identity and exact captured/pending boundary; it executes only
domain steps, never installs the new binding marker or rewrites the old
one. Authorization must remain valid when starting each new migration;
a committed step from the valid window is reconciled before further
work. Renew a valid permit for the identical request to resume. No
ordinary installation, worker, traffic or serving path changes.
The standalone ordinary `restore-phase` command still refuses a
changed Standard scope. [Run 51989425801](https://github.com/RusTokRs/RusTok/actions/runs/51989425801)
on `d6b8901c` passed fifteen targeted unit invocations, both physical
fixtures, stock Core CLI checks and formatting. The real signed synthetic
scope change committed only two domain steps, rolled back a deliberately
failed step, resumed/no-op replayed and kept the captured rows/timestamps.
Invalid/foreign/stale signatures and missing trust key refused. Production
issuance and serving admission are not implemented.

### Scope completion evidence

The signed scope executor now records a typed, digest-bound receipt
`rustok.backup.standard_scope_completion.v1` from the actual terminal
journal on its same locked connection. It includes the signed permit
digest, operation/actor, exact archive/request/inventory/release receipt,
database name/cluster/OID, original journal digest, retained/deferred
bindings, exclusions, completed data identities, and exact terminal
journal rows with timestamps and matching digest. No receipt is produced
for partial or interrupted execution. Exact replay with the same permit
and journal produces identical evidence. The CLI requires a new private
path, publishes via synced no-clobber file creation, and never overwrites
a prior receipt. If publication fails after committed migrations, retain
the existing target and replay the identical reviewed request with valid
authority and a new path.

The receipt is not signed, current or serving admission; the recipient
must reverify the signed permit and current owner/schema/Storage/effects.
The receipt's digest detects accidental changes; recomputing a hash is not
a signature. Active schema, Storage and serving are always false.
[Run 51991354474](https://github.com/RusTokRs/RusTok/actions/runs/51991354474) on `ebd93a8a`
passed fifteen exact unit invocations, both physical fixtures, stock Core CLI
checks and formatting. The signed fixture refused incomplete or tampered
completion (including recomputed hashes), preserved captured timestamps,
observed identical terminal evidence on replay and refused overwrites.
The stock CLI refused missing authority and an existing completion path
before contacting the database. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51991354474/artifacts/17928868771).

Use a separate read-only observation, with the same reviewed request,
original signed permit, independently trusted public key and receipt:

```sh
RUSTOK_RESTORE_AUTHORITY_PUBLIC_KEY=<trusted-base64-key> \
  DATABASE_URL=<isolated-target-url> rustok-migrate verify-standard-scope-completion \
  --isolated-target --acknowledge <reviewed-sha256> \
  --authorization permit.json --completion receipt.json request.json
```

The verifier reconstructs the receipt from the exact reviewed linked
inventory and historical signature before connecting. It takes the same
migration writer fence on a fresh non-reconnecting session, then compares
the complete journal (including new-step timestamps) and physical database
identity in a read-only repeatable-read transaction. It neither creates a
journal nor changes rows, files, or DDL. A concurrent writer, divergent
journal, changed receipt, foreign target or wrong key fails closed.
Historical signature verification accepts a well-formed expired permit for
diagnostics only; it does not prove the time or authorization of execution,
current operator policy, or release revocation. The digest-bound unsigned
receipt is not an authenticated operation ledger. An exact live journal
is not verification of active schema, Storage, external effects or serving.
[Run 51993308434](https://github.com/RusTokRs/RusTok/actions/runs/51993308434)
on `4a9b5b76` passed fifteen exact unit invocations, both physical fixtures,
stock CLI checks and formatting. The fixture verified the separate live
journal check, writer conflict, foreign target, rehashed forged receipt and
live row drift refusal without repair; expired historical signatures could
be inspected but continued to block DDL. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51993308434/artifacts/17929738571).

### Independent reference schema definition evidence

Prepare an independent isolated PostgreSQL 16 reference with the exact target
owner schema and role/privilege definitions, including any explicitly retained
omitted-owner schema. Keep writers drained and use the trusted PostgreSQL 16
tool installed for the operator. Observe its definitions before issuing the
signed execution permit:

```sh
DATABASE_URL=<independent-private-reference-url> rustok-migrate \
  observe-standard-scope-schema --writers-drained --pg-dump /path/to/pg_dump > schema.json
```

The receipt includes the reference's physical identity, the linked target
inventory digest and an exact digest of the normalized schema-only dump,
server/tool versions and internal trigger/index states. It reads no
application table rows. The independent authority reviews the reference's
actual owner provenance and attests the canonical `sha256:` manifest digest
of this typed evidence in `target_schema_evidence_digest`. A schema observed
from an arbitrary database, or an archive's self-supplied reference, is not
authority. The reference and restored target cannot be the same physical DB.

```sh
RUSTOK_RESTORE_AUTHORITY_PUBLIC_KEY=<trusted-base64-key> \
  DATABASE_URL=<isolated-target-url> rustok-migrate verify-standard-scope-schema \
  --isolated-target --writers-drained --acknowledge <reviewed-sha256> \
  --authorization permit.json --completion receipt.json --schema-evidence schema.json \
  --pg-dump /path/to/pg_dump request.json
```

The verifier compares the exact journal and schema definitions in the same
read-only snapshot under the migration fence. A changed schema with the
same migration journal, invalid indexes, different reference digest or
self-reference is refused. Comparison is intentionally exact, not a
semantic equivalence algorithm; differences in versions, owners, ACLs or
dump order cause a conservative refusal. The diagnostic does not certify
all extension internals, role memberships, reference provenance, schema
compatibility, database owner data, Storage, external effects or serving.
An independent current authority still needs to validate those boundaries;
no ordinary startup or migration prefix checks are relaxed. Targeted schema
reference observation evidence: [Run 51995770883](https://github.com/RusTokRs/RusTok/actions/runs/51995770883)
on `99c1311d` passed fifteen exact unit invocations, both physical fixtures,
stock Core CLI checks and formatting. The independently replayed owner
schema matched the isolated restored schema; removing NOT NULL without
changing the journal was refused and left the changed structure untouched.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/51995770883/artifacts/17930212719).

### Review an exact restored owner coverage bundle

The owner diagnostics for Media and Translation produce
`recovery_observation` only for isolated PostgreSQL on a verified Unix Local
Storage root. Each uses the Core migration observation contract in its own
read-only snapshot and holds the same migration writer fence. Collect these
nested objects from their actual reports while all database, Storage and
mount writers are independently fenced. Prepare a private coverage document:

```json
{
  "reviewed_request_sha256": "<reviewed request digest>",
  "root_device": 1,
  "root_inode": 2,
  "required": [{"owner": "media", "tenant_id": "<tenant UUID>"}],
  "storage": "<insert entire verify-local-storage JSON object>",
  "observations": ["<insert each actual recovery_observation JSON object>"]
}
```

The roster above is illustrative, not a complete installed owner list.
An independent authority must derive the required owner/tenant scopes and
actual selected root, including retained data and custom owners. Replace
the string placeholders with the actual JSON objects.

[Run 52002944410](https://github.com/RusTokRs/RusTok/actions/runs/52002944410) on `0830b083` passed the twenty targeted
invocations, actual Media/Translation PostgreSQL owner checks, stock CLI and
formatting. Physical aggregate evidence matched the exact root and terminal
journal, refused missing/duplicate/foreign/failed nominated reports, and
proved direct async library restore and verification in an existing runtime.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52002944410/artifacts/17933761706).

The combined verifier requires a separate independently reviewed,
current-policy signed `rustok.backup.standard_scope_verification.v1`
attestation. It binds the operation/reviewer, configured policy revision,
exact reviewed request, signed execution permit, completion, release,
schema evidence and canonical coverage bundle digests, plus independently
reviewed roster and endpoint/mount evidence digests. A distinct Ed25519
verification key, provisioned independently from the execution key, is
mandatory. The validity window is at most one hour; expiry and configured
policy mismatch fail before any database access. The signature is rechecked
after live verification. No signing key is supplied by the archive.

```sh
RUSTOK_RESTORE_AUTHORITY_PUBLIC_KEY=<execution-key> \
  RUSTOK_RESTORE_VERIFICATION_PUBLIC_KEY=<distinct-verifier-key> \
  RUSTOK_RESTORE_VERIFICATION_POLICY_REVISION=<trusted-current-revision> \
  DATABASE_URL=<isolated-target-url> rustok-migrate verify-standard-scope-recovery \
  --isolated-target --writers-drained --acknowledge <reviewed-sha256> \
  --authorization permit.json --completion receipt.json --schema-evidence schema.json \
  --pg-dump /path/to/pg_dump --coverage coverage.json --attestation verification.json request.json
```

The verifier rejects different archive/root/journal, missing/duplicate/
unexpected owner scope and failed observations, then requires the signed
exact packet and independently rechecks live journal and schema. The result
states that the supplied owner coverage was attested and live schema/journal
matched; it does not recreate owner/storage reads or itself verify the
attesting issuer's evidence, revocation, exhaustive roster, external effects
or serving authority. Production issuer and durable authenticated operation
admission are separate. Targeted independent verification attestation
evidence: [Run 52004750002](https://github.com/RusTokRs/RusTok/actions/runs/52004750002) on `4e5bb099`
passed all twenty targeted invocations, including independent signed
coverage with live recheck, policy/expiry/key/smaller-roster refusal and
stock CLI independent trust-key denial. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52004750002/artifacts/17934676794).

The signed changed-Standard execution and combined verification CLI now
require an existing independently pinned [Backup recovery control ledger](../../modules/rustok-backup/README.md).
The DDL adapter records the exact reviewed request before starting any
migration and the terminal receipt digest after it commits; the combined
verification records the exact attested report digest before returning
success. A failed checkpoint requires reconciliation of the isolated
target, not a claim of completion. The separate diagnostic schema/journal
commands remain usable without any control store. Signed execution/library
primitives have no serving authority and do not themselves persist the
CLI control ledger; authorized callers must compose that boundary.
[Run 52008424888](https://github.com/RusTokRs/RusTok/actions/runs/52008424888) passed 21 exact targeted invocations and formatting, including actual signed three-cluster recovery, durable checkpoint replay and conflict refusal. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52008424888/artifacts/17934694816).

### Verification evidence

The seeded Modules phase test compares one uninterrupted run with a fresh
migration session at each committed boundary. Both databases start as copies
of the same PostgreSQL predecessor containing the declared backfill fixtures.
Fixture setup runs in one transaction. Setup SQL must leave transaction
control to the runner so that a failed setup rolls back earlier fixture writes.
The resumed run also rejects the final migration's journal insert after the
UI projection is populated. It checks the exact pre-step snapshot after
rollback and completes the same phase in a new session after removing the
injected constraint.
Set `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` to an isolated PostgreSQL 16 instance
and `RUSTOK_MIGRATION_VERIFY_TEST_PG_DUMP` to its `pg_dump` executable.

```sh
cargo test --locked -p rustok-migrations --test postgres_zero_migration_smoke postgres_seeded_module_phase_matches_after_recovery -- --ignored --exact
```

The bounded-phase implementation has scoped execution evidence on PostgreSQL
16.13: `stepwise_recovery` passed all four tests with `--include-ignored`.
The fixture exercises exact terminal stops, committed-prefix restart, completed
retry, missing prerequisites without journal creation, history beyond the phase,
transaction failure, cancellation, backend/process loss, competing writers and
journal drift. It also asserts that unselected suffix effects remain absent.
The independent library passed 16 tests (one observer test ignored), and the CLI
passed three parser/input-bound tests. These finite scenarios do not certify
every production migration or module transition.

`cargo clippy --locked -p rustok-migrations --no-default-features --lib --test
stepwise_recovery -- -D warnings` and the composed CLI check with `--no-deps`
passed. An earlier composed dependency-lint run failed on Commerce and Forum
diagnostics before subsequent main integration. The owner checks above do not
claim a fresh lint result for every dependency.

On 2026-11-06, the built CLI was exercised against an isolated PostgreSQL
16.13 cluster using the exported 581-identity composition from
`main@74ab78c207383612a1e7103140496644a456a329`. Two successive one-step phases
applied exactly the first two identities. A completed retry emitted no step
confirmation, `status` still reported pending migrations, and the third step's
`sessions` table remained absent. Missing prerequisites were rejected without
creating the journal; a journal beyond the requested end was also rejected.
The exact final journal contained only the selected two identities. The fixture
database was removed and the temporary cluster was stopped. This is a bounded
CLI integration check, not a fresh replay of all 581 migrations or a production
admission/recovery certification.

`status` reads the journal without creating it. Fresh verification requires
the ordered confirmations from both runners and checks each final journal
against its executable plan.

Fresh reports apply the [bootstrap clock disposition](../../../DECISIONS/2026-11-03-migration-consolidation.md#data-and-behavioral-comparison)
to eight named singleton rows. The verifier checks the exact column layout, key,
counters, references and other seed values, and requires each timestamp to fall
within its own PostgreSQL-measured install window. The report records accepted
differences as `clock_only_difference` and retains both raw snapshot digests.
An invalid observed singleton fails fresh comparison even when the two rows
match. `compare --quiescent` continues to compare timestamps exactly.
Recreating the login with a new password also discards original role settings
before the candidate runs. Migration children
receive their fixture URL and a bounded OS environment. `compare --quiescent`
compares two already prepared fixture endpoints without creating or deleting
databases. Use `--reference-through MIGRATION` and `--candidate-through MIGRATION`
together to compare intermediate checkpoints using the original plan exports.
Each named migration is included in its side's expected journal. The observation
must match that journal exactly, so any missing or later step fails verification.
The report records both checkpoint names, prefix lengths and full plan file
digests. Omitting the flags compares the complete plans.

The `fresh` cleanup drops only successfully created fixture resources.
Run `verify-migrations --help` for explicit arguments. Reports contain
digests and difference categories rather than fixture row values. A successful
comparison is scoped evidence; `replacement_admission` always remains blocked.

The PostgreSQL smoke test uses this same executor. Both modes apply individual
steps; incremental mode additionally closes and recreates the executor after
every committed step to exercise journal-based resumption. Backfill setup stays
on the predecessor, before the pending range. Every selected fixture must target
a pending migration. Its assertion runs in a read-only, repeatable-read
transaction immediately after that migration and again at the end of the range.
Missing, NULL, nonboolean or multiple assertion results fail verification.
This is not yet complete owner-assertion or crash-recovery coverage of the chain.

For a local run, set `RUSTOK_MIGRATION_SMOKE_BACKFILL_FIXTURES` to a version 1
fixture JSON file and use `RUSTOK_MIGRATION_SMOKE_REUSE_DB=1` with a disposable
predecessor. The file's `fixtures` array can target one migration multiple
times with distinct fixture IDs. Use compatible setup statements for the shared
predecessor. The smoke test removes the database unless
`RUSTOK_MIGRATION_SMOKE_KEEP_DB=1`.

The smoke script and direct tests require `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` to
point to an isolated PostgreSQL instance. Fresh runs create a new database and fail
if its name already exists. `RUSTOK_MIGRATION_SMOKE_ROLLBACK_LATEST=1` checks
that the last applied migration is the only pending migration after rollback,
then reapplies it and checks the schema again.

The ignored PostgreSQL regression is explicit about its required environment:

```powershell
$env:RUSTOK_MIGRATION_VERIFY_TEST_ADMIN_URL = 'postgres://verifier@localhost:5432/postgres'
$env:RUSTOK_MIGRATION_VERIFY_TEST_PG_DUMP = 'C:/Program Files/PostgreSQL/16/bin/pg_dump.exe'
cargo test --locked -p rustok-migrations --no-default-features --lib postgres_detects_schema_data_privilege_and_enforcement_changes -- --ignored
cargo test --locked -p rustok-migrations --no-default-features --bin verify-migrations -- --include-ignored
cargo test --locked -p rustok-migrations --no-default-features --test stepwise_recovery -- --include-ignored
```

See [the database architecture](../../../docs/architecture/database.md) and the
[Axum runtime and operations CLI boundary](../../../DECISIONS/2026-07-02-axum-runtime-and-ops-cli-boundary.md).

### Known Limitations / Pending Implementation

The [base source list](src/lib.rs) includes [nine Digital Keys migrations](../../modules/rustok-digital-key/src/migrations/mod.rs)
even for Core. The pilot inventory's feature filter can miss a package with
an empty feature set. During [profile verification](../../../docs/modules/module-presets-plan.md#module-interaction-review),
compare the executable source list with the actual PostgreSQL journal and
relations on clean Core and Digital Case installs. Check for retained
dependents before scoping new installations. Preserve applied history and
test upgrade and restore separately.

The executable inventory contains owner declarations only; most migrations
currently have no safety metadata. Trusted immutable source/build coverage,
stable release seals and production authorization remain unimplemented.

The stepwise runner currently supports PostgreSQL transactional execution only;
selected phase steps must all support its recovery policy.
Nontransactional recovery, complete owner assertions at every retained boundary,
released-prefix/installer coverage and trusted replacement admission remain
pending in the [canonical plan](../../../docs/guides/safe-database-migrations-and-squashing.md).
Fresh-session restart tests cover committed boundaries; they do not establish
process-crash recovery for every production migration or external side effect.


The ignored `execution::tests::postgres_installer_retries_with_the_shared_writer_lock`
scenario uses the shared exclusive disposable PostgreSQL supervisor and the
explicit `RUSTOK_MIGRATION_VERIFY_TEST_ADMIN_URL`. It retains the separate
session-bound StepRunner and advisory writer-lock assertions; the scoped Test
utilities CI runs that exact owner test without the full composition.

### Review restored history before import

A Backup-generated `RestoredHistoryCandidate` can be reviewed against the
trusted target executable's actual inventory without opening a database:

```sh
rustok-migrate review-restored-history --schema standard \
  --archive-sha256 <selected-archive-sha256> \
  --target-manifest-sha256 <selected-target-manifest-sha256> \
  --acknowledge <candidate-acknowledgement-sha256> history-candidate.json
```

Use `iggy` only when it is the explicitly selected matching schema.
The command re-derives the inventory digest and the existing canonical
restored-history plan. It refuses changed source owners, unapplied
prerequisites of already recorded migrations, omitted owners still selected
for migration, mismatched steps, contradictory acknowledgement or substituted
archive/target identity. The diagnostic output distinguishes retained
excluded history and pending steps; execution, restore and serving flags are
false. This is not a signed release inspection or source authentication,
not an isolated database identity or the separate signed Standard scope
execution operation. The candidate binds the exact observed source and
target installation declarations. The linked review recomputes them, then
uses the ordinary plan for unchanged bindings or the existing read-only
Standard scope planner for the explicitly selected scope candidate.
Changed Standard review reports retained historical marker and deferred
target fresh-only marker, never adds either to pending data steps, and
refuses layout conversion, forged declarations or deferred prerequisites.
The post-import execution request must still be derived from the actual
isolated import receipt and checked against the runner.

[Roundtrip 52242961796](https://github.com/RusTokRs/RusTok/actions/runs/52242961796) on `220a5fe` passed all 38 exact targeted invocations and scoped formatting, including the real isolated PostgreSQL forward-roundtrip: full/named partial history review before import, preserved omitted-owner history, selected identity/ordered step/dependency refusal and equality to the later receipt-bound phase. The stock migration binary compiled; this profile exercises the linked planner and archive command, not a separate invocation of the new stock migration CLI subcommand. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52242961796/artifacts/18027939630).

The candidate and linked review now retain the complete observed target
module roster (slug, actual version and always-on classification) and exact
named exclusions. A missing migration contributor or a contradictory
exclusion is refused. The
[installer's signed target inspection](../rustok-installer-cli/README.md#bind-a-reviewed-archive-history-to-the-signed-target)
independently checks the complete roster against the actual native registry
bound by the signed release, including owners that contribute no migrations.
The migration-only command does not authenticate that registry. A schema
contributor that is not a registered module must be resolved by the target
composition/data-ownership contract, not silently treated as a partial
restore exception.

The export names explicitly permitted shared schema contributors in
`schema_only_contributors`, included in the canonical signed inventory
digest. Flex's historical shared schema is such a contributor. This is a
migration-composition declaration, not a module lifecycle grant. The
pre-import review derives the exact schema-only roster from the linked
inventory and complete runtime roster. An unregistered owner not expressly
declared is refused; a listed contributor absent from the canonical inventory
is invalid. All retained source contributors still need exact owner,
migration identity and dependency evidence. Schema-only contributors
cannot be named optional-runtime exclusions.

[Roundtrip 52307134424](https://github.com/RusTokRs/RusTok/actions/runs/52307134424) on `34c0707` passed all 38 exact targeted invocations and scoped formatting. The disposable PostgreSQL fixture captured the original scope marker through the real fresh StepRunner; archive pre-import review preserved that row and timestamp, deferred the new marker, derived two pending data steps, checked named partial and wrong-mode/forged binding/steps refusal, and matched the later receipt-bound unmarked-to-scoped plan without creating a database during review. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52307134424/artifacts/18055553434).
