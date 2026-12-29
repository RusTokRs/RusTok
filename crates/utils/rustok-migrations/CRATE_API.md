# CRATE_API: rustok-migrations

## 1. Architectural Role & Boundary Enforcement

`rustok-migrations` is the neutral platform schema-composition and migration orchestration authority for RusToK:
- **Centralized Schema Composition:** Aggregates core platform migrations (tenants, users, sessions, RBAC, platform settings, flex, AI control plane, installer tables) with domain-module migration sources exported via the `MigrationSource` contract across 30+ domain modules.
- **Topological Dependency Resolution:** Enforces that all cross-module table dependencies (e.g. catalog -> taxonomy, checkout -> cart/order/payment) are declared via `MigrationDependencyDescriptor` and topologically sorted prior to schema application.
- **Environment Boundary Separation:**
  - `Migrator`: The authoritative production migrator. Fully PostgreSQL-native, applying all platform migrations and triggers in strict chronological/dependency order.
  - `SqliteTestMigrator`: Scoped strictly for portable SQLite unit and component tests. Explicitly excludes PostgreSQL-native triggers, enums, and constraint migrations listed in `SQLITE_INCOMPATIBLE_MIGRATIONS`.
- **Zero Host Leakage:** Independent from `apps/server` and HTTP frameworks; operational schema changes are driven through platform CLI tools (`rustok-migrate`, `export-migration-plan`) or installer persistence ports.

---

## 2. Public Surface & Data Structures

### Primary Migrators & Migration Control
- `Migrator::inventory() -> Result<MigrationInventory, MigrationInventoryError>`:
  the fallible compiled production composition. Execution consumes its retained
  migration objects; export derives the ordered name and entry projections.
- `MigrationInventory::compose(platform, modules)`: neutral composition from
  platform migration objects and registered module migration ports. `migrations()`
  and `entries()` expose immutable projections; `into_migrations()` transfers
  the same executable objects. Serialization preserves the version-1 name-list
  contract and adds ordered entries.
- `ModuleMigrationSource::new<M: RusToKModule>(&M)`: derives the canonical slug
  through static dispatch, then retains only `&dyn MigrationSource`. Private
  registration fields bind the slug/source pair without retaining a full module
  lifecycle/runtime-extension vtable. This narrows linking reachability, not the
  Cargo dependency graph; binary-size impact has not been measured.
- `ModuleMigrationSource::from_source(slug, &dyn MigrationSource)`: registers
  an owner-issued slug with a schema contribution, without enabling its runtime.
  Inventory composition still rejects invalid or duplicate owners. Blog,
  Forum, Forms and AI use the `migrations` features of their existing owner
  packages. All retain their existing names,
  metadata and owner slugs. Alloy and Flex use `ModuleMigrationSource::new`
  with their module descriptors; Flex retains dependency and safety declarations
  and shared cache-generation DDL.
  Moderation explicitly selects the independent or Checkout-history source
  according to the compiled checkout schema; its four migrations stay intact.
  Digital Key registers only under `digital-key-schema`; scoped journal
  bindings reject a different historical owner set.
- `MigrationEntry`, `MigrationOwner`: platform/module ownership, declared
  dependency edges, optional `MigrationSafetyMetadata`, and exact optional
  transaction policy. Missing safety is unknown; declarations are not safety
  assessments, source seals, or release authorization.
- `MigrationInventoryError`: typed failures for ambiguous identities/owners,
  foreign/absent or duplicate declarations, duplicate edges, missing dependency
  targets, cycles, and invalid order. Construction and export execute no SQL.
- `execution::RestoredHistoryCandidate` / `RestoredHistoryRequest`: bounded,
  checksum-bound pre-import candidate without an isolated database identity
  or authority. `review_restored_history_candidate` checks separately selected
  archive/manifest identities and the exact linked inventory through
  `plan_restored_migrations` or the read-only `review_standard_scope_migrations`
  according to the exact re-derived installation binding declaration, returning
  `RestoredHistoryReview` with all
  execution/restore/serving flags false.
- `execution::StepRunner` (also with `--no-default-features`): owns a single,
  non-reconnecting PostgreSQL session and its migration writer lock.
  `connect(url, migrations)` validates a nonempty unique transactional plan and
  the committed journal prefix; `apply_next()` executes at most one step and
  verifies its exact committed prefix before returning its identity. Callers
  may run independent checks through `database()` before the following step.
  `pending_migrations()` exposes the validated pending range; `close()` releases
  resources on both success and failure paths. Errors/cancellation invalidate
  further execution in that instance. Plans containing nontransactional steps
  fail admission until owner-defined recovery is supported. No replacement
  authority is granted.
- `execution::ExecutionPhase { expected_prefix, steps }`: strict serializable
  execution restriction. `StepRunner::connect_phase(url, full_plan, phase)`
  requires their exact concatenation to match a composition prefix and accepts
  only journals ending within that phase. Pending/executed steps stop at its
  end; completed retries cannot advance into the suffix. A missing prerequisite
  or journal beyond the end fails before journal installation. Recovery policy
  is checked on selected steps. This type is not production authorization or
  source/schema identity evidence. Installer bootstrap is unchanged.
- `execution::ExecutionError`: distinguishes invalid plans/journals, unsupported
  recovery, invalid phases, out-of-phase journals, a competing writer, an
  interrupted runner, database/step failures and combined execution/cleanup errors.
- `Migrator`: Authoritative global migrator implementing `sea_orm_migration::MigratorTrait`.
  - `Migrator::migrations() -> Vec<Box<dyn MigrationTrait>>`
  - `Migrator::inventory() -> Result<MigrationInventory, MigrationInventoryError>` gives callers the validated executable plan and its composition errors.
- `SqliteTestMigrator`: Test-only portable schema migrator implementing `sea_orm_migration::MigratorTrait`.
  - `SqliteTestMigrator::migrations() -> Vec<Box<dyn MigrationTrait>>`
- `sqlite_test_migration_is_compatible(name: &str) -> bool`: Predicate querying whether a migration is part of the portable SQLite test schema.
- `verify_installed_journal_read_only(db: &DatabaseConnection) -> Result<(), DbErr>`:
  For PostgreSQL candidate preflight. Reads the existing journal and checks
  essential Core relations in one read-only repeatable-read transaction.
  The bound journal must exactly match its compiled schema inventory; this
  neither installs a journal nor verifies full schema equivalence.
- `apply_installer_owner_schema(db: &DatabaseConnection) -> Result<(), DbErr>`: Applies only the selected pending owner migrations before base distribution import. It checks the shared journal against the full composed inventory.
- `apply_installer_remaining_schema(db: &DatabaseConnection) -> Result<(), DbErr>`: Completes full platform schema execution after base distribution admission.

`identity::migrations() -> Vec<Box<dyn MigrationTrait>>` is available without
`composition`. It supplies canonical platform identity creation migrations for
scoped component schemas; `Migrator` consumes the same source. Callers remain
responsible for subsequent owner changes and declared migration prerequisites.

### Schema Diff & Safety Classification (`schema_diff`)

`schema_diff`, `execution` and `verification` are available with
`--no-default-features`, without composing the domain modules. `Migrator` and
installer entrypoints retain the default `composition` feature.

- `observe_database(db, database_url, pg_dump) -> Result<DatabaseSnapshot, VerificationError>`:
  PostgreSQL 16 schema/enforcement/data observation on a quiescent fixture.
- `compare(reference, candidate, reference_plan, candidate_plan) -> Result<ComparisonReport, VerificationError>`:
  exact observed comparison with separate journal validation for each executable
  plan. An equivalent result preserves blocked replacement admission.
- `validate_journal(actual, expected)`: requires a nonempty, duplicate-free
  expected plan and exactly its migration identities in the observed journal.
- `DatabaseSnapshot`, `TableObservation`, `RelationName`, `SequenceObservation`:
  structured observation values; row values retain their exact text forms.
- `ComparisonReport`, `VerificationError`: scoped evidence and explicit failure
  semantics. The `verify-migrations` binary exposes fresh and prepared-fixture
  comparison through a process boundary. See [README.md](README.md#verification-tool)
  for fixture limits and invocation.
- `bootstrap::diagnose`, `InstallWindow`, `BootstrapReport`: independent fresh
  installation assertions for eight clock-bearing singleton rows. Reports bind
  both PostgreSQL installation windows and distinguish missing rows, schema or
  value drift, and invalid timestamps. These diagnostics preserve the strict
  comparison result and its raw snapshot digests.

`schema_diff` remains a supplied-operation classifier rather than a database
observer:

- `SchemaOperation`: Enumeration of granular DDL operations (`CreateTable`, `AddColumn`, `AddIndex`, `AddForeignKey`, `DropTable`, `DropColumn`, `AlterColumnType`, `AddNotNullConstraintWithoutDefault`, `RenameColumn`, `RenameTable`, `RawSql`).
- `ColumnSummary`: Structural summary of column definitions (`name`, `column_type`, `is_nullable`, `has_default`, `is_primary_key`).
- `LockClassification`: summary lock severity (`None`, `RowLevel`, `ShareUpdateExclusive`, `TableExclusive`, `AccessExclusive`).
- `rustok_core::MigrationSafetyAssessment`: canonical `AdditiveSafe`, `MaintenanceRequired` and `Unknown` facts. This crate defines no parallel classification enum. Supplied operations cannot establish observed N/N+1 compatibility or authorize production execution.
- `MigrationDryRunReceipt`: diagnostic plan summary (`source_schema_digest`, projected `target_schema_digest`, `migration_plan_digest`, `operations`, `classification`, `lock_summary`). The assessment is authoritative; no separate automatic-eligibility boolean is stored.
- `classify_operation` / `classify_operations`: return `(MigrationSafetyAssessment, LockClassification)`. Empty coverage and opaque SQL are unknown; missing/duplicate/empty migration identities cannot produce an additive-safe receipt. Locking foreign keys retain reasons; concurrent index creation requires owner-proven nontransactional recovery. Raw destructive SQL retains its destructive fact.
- `compute_migration_plan_digest(target_migrations: &[String], operations: &[SchemaOperation]) -> serde_json::Result<String>`
- `compute_schema_state_digest(tables: &[String], columns: &[String]) -> serde_json::Result<String>`
- `generate_migration_dry_run_receipt(...) -> serde_json::Result<MigrationDryRunReceipt>`

### Descriptors
- `MigrationDescriptor`: Owned ordering projection of
  `rustok_core::MigrationDependencyDescriptor`, constructed with `new` or `From`.
  The module source owns declarations; exported entries derive their `after`
  fields from those declarations. This sorter representation is not serialized.

---

## 3. Error Contracts & Edge Case Guarantees

- **Cycle Detection:** Topological sort detects circular dependencies among migrations and returns an explicit, typed error (`migration dependency cycle or unsatisfied dependency`).
- **Missing Dependency Validation:** Any descriptor referencing a non-existent migration or unsatisfied dependency immediately fails validation rather than partially applying schema.
- **Duplicate Descriptor Rejection:** Duplicate dependency declarations for the same migration are strictly rejected.
- **Non-Destructive CLI Operation:** The `rustok-migrate` operational binary strictly permits only `up` and `status` commands; destructive operations (`down`, `fresh`, `reset`, `refresh`) are forbidden at the CLI argument parser.
- **Explicit CLI Phase:** `up --phase <json-file>` uses the same bounded runner.
  Requests require both phase fields, reject unknown fields and exceed neither
  1 MiB nor the compiled composition. Its completion message certifies only the
  phase boundary; bare `up` and read-only `status` retain their behavior.

---

## 4. Concurrency & Concurrency Models

- **Durable Single Running Job Constraint:** Migration `m20261028_000001_enforce_single_running_install_http_job` enforces database-level uniqueness on running HTTP installer jobs (`WHERE status = 'running'`), preventing concurrent installer apply execution.
- **Immutable Dry-Run Digests:** `compute_migration_plan_digest` and `compute_schema_state_digest` use domain-separated SHA-256 prefixes (`rustok:migration_plan:v1:`, `rustok:schema_state:v1:`) guaranteeing reproducible, tamper-evident plan identity.
- **Installer bootstrap transaction.** On PostgreSQL, `apply_installer_owner_schema` takes the stepwise runner's advisory writer lock for the transaction that checks the journal and applies the selected migrations.

---

## 5. Audit History & Verification Evidence

- **Phase FS-09 Component Audit (2026-10-31):**
  - Standardized `Cargo.toml` with workspace metadata (`version.workspace = true`, `edition.workspace = true`, `license.workspace = true`, `rust-version.workspace = true`, `repository.workspace = true`, `readme = "README.md"`, and `[package.metadata.docs.rs]`).
  - Audited all 40+ migration definitions and verified 6 Universal Logic Dimensions across dependency sorting, cycle detection, portable SQLite filtering, and schema diff classification.
  - Authored comprehensive `contract_tests.rs` verifying migrator ordering, SQLite compatibility filtering, schema safety classification (safe vs maintenance-required), deterministic hash digests, dry-run receipts, and descriptor roundtrips.
  - Verified 42/42 unit tests (38 original + 4 contract tests) and 23/23 integration tests:
    - `cargo test -p rustok-migrations --lib`: 42 passed, 0 failed.
    - `cargo test -p rustok-migrations --test ecommerce_schema_smoke`: 10 passed.
    - `cargo test -p rustok-migrations --test checkout_reconciliation_smoke`: 3 passed.
    - `cargo test -p rustok-migrations --test payment_provider_operation_uncertain_outcome`: 2 passed.
    - `cargo test -p rustok-migrations --test payment_provider_event_lifecycle_smoke`: 2 passed.
    - `cargo test -p rustok-migrations --test payment_provider_event_immutability_smoke`: 1 passed.
    - `cargo test -p rustok-migrations --test payment_provider_event_inbox_smoke`: 2 passed.
    - `cargo test -p rustok-migrations --test payment_provider_event_recovery_smoke`: 2 passed.
    - `cargo test -p rustok-migrations --test payment_provider_event_replay_smoke`: 1 passed.
  - Clippy verification: 0 warnings with `-D warnings`.

The pre-import `RestoredHistoryRequest` includes `target_modules`, a
canonical sorted unique roster of observed slug, exact version and
always-on classification. The linked `RestoredHistoryReview` retains that
roster and exact excluded module list. Contradictory exclusions and
migration contributors absent from the roster refuse the diagnostic. The
signed Installer review independently compares the roster to its actual
linked registry; migration-only review cannot authenticate membership.

`ModuleMigrationSource::shared_schema` declares a contributor deliberately
required independent of standalone runtime registration. Its ordered
`MigrationInventory::schema_only_contributors()` projection is included in
the canonical export when nonempty. Historical exports without the field
declare no exception. `resolve_schema_only_contributors` computes the exact
absent but explicitly declared contributor roster; all unexplained
contributors are errors. The history request and review distinguish source
and target schema-only contributors from registered modules and exclusions.
This is neither runtime activation nor a signed restore permit.

The pre-import request and review also carry the exact source/target
`RestoredInstallationBindingReview`. Changed Standard review uses the
canonical scope planner without a database session, reports retained and
deferred markers and exact pending data steps. Acknowledgement does not
permit either marker to execute or replace the receipt-bound signed phase.

`execution::restored_inventory_json` owns the exact canonical rendered
inventory (pretty JSON with a final newline). The existing exporter,
`restored_inventory_sha256` and offline linked composition observation
consume the same byte convention. No executable plan or journal changes.
