//! Stepwise PostgreSQL execution with a session-bound writer lock. Independent
//! checks may use `database()` between steps, while the same lock remains held.

use sea_orm_migration::{
    migrator::{Migration, MigratorTraitSelf},
    prelude::*,
    sea_orm::{
        DatabaseConnection, DbBackend, EntityTrait, SqlxPostgresConnector, Statement,
        sqlx::{self, postgres::PgPoolOptions},
    },
    seaql_migrations::Entity as Journal,
};
use std::{
    collections::HashSet,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use thiserror::Error;

#[cfg(any(feature = "composition-base", test))]
use crate::{MigrationInventory, MigrationInventoryError};
#[cfg(any(feature = "composition-base", test))]
use sea_orm_migration::sea_orm::{DatabaseTransaction, TransactionError, TransactionTrait};

mod recovery;
#[cfg(feature = "scope-execution")]
mod scope_authorization;
#[cfg(feature = "scope-execution")]
mod scope_completion;
#[cfg(feature = "scope-execution")]
mod scope_coverage;
#[cfg(feature = "scope-execution")]
mod scope_schema;
#[cfg(feature = "scope-execution")]
mod scope_verification;
pub use recovery::{
    CapturedMigration, DeclaredInstallationBinding, InstallationBindingTransition,
    RESTORED_DATABASE_OBSERVATION_SQL, RestoredDatabaseIdentity, RestoredExecutionPhase,
    RestoredHistoryCandidate, RestoredHistoryRequest, RestoredHistoryReview,
    RestoredInstallationBindingReview, RestoredMigrationPlan, RestoredPhasePreview,
    RestoredPhaseRequest, RestoredStandardScopeReview, RestoredTargetModule,
    assess_restored_installation_binding, installation_binding, plan_restored_migrations,
    resolve_schema_only_contributors, restored_inventory_json, restored_inventory_sha256,
    review_restored_history_candidate, review_standard_scope_migrations,
    review_standard_scope_request,
};
#[cfg(feature = "scope-execution")]
pub use scope_authorization::{
    STANDARD_SCOPE_EXECUTION_CONTRACT, StandardScopeExecutionAuthorization,
    StandardScopeExecutionPayload,
};
#[cfg(feature = "scope-execution")]
pub use scope_completion::{
    RestoredJournalRow, StandardScopeCompletionPayload, StandardScopeCompletionReceipt,
    verify_standard_scope_completion, verify_standard_scope_schema,
};

#[cfg(feature = "scope-execution")]
pub use scope_coverage::{
    RestoredOwnerCoverageBundle, RestoredOwnerCoverageReview, RestoredOwnerScope,
    review_owner_reference_coverage,
};
#[cfg(feature = "scope-execution")]
pub use scope_schema::{StandardScopeSchemaEvidence, observe_standard_scope_schema_reference};

#[cfg(feature = "scope-execution")]
pub use scope_verification::{
    STANDARD_SCOPE_VERIFICATION_CONTRACT, StandardScopeVerificationAttestation,
    StandardScopeVerificationContext, StandardScopeVerificationPayload,
    StandardScopeVerifiedRecovery, verify_attested_standard_scope_recovery,
};

use rustok_core::migrations::MIGRATION_LOCK_KEY;
pub use rustok_core::migrations::{
    LocalStorageVerification, RestoredDatabaseObservation, RestoredOwnerReferenceObservation,
};

/// The installer uses the same PostgreSQL writer lock as the session-bound
/// runner, released with the transaction that commits the selected schema step.
#[cfg(any(feature = "composition-base", test))]
async fn lock_schema_transaction(
    transaction: &DatabaseTransaction,
) -> std::result::Result<(), DbErr> {
    if transaction.get_database_backend() != DbBackend::Postgres {
        return Ok(());
    }
    let row = transaction
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "SELECT pg_catalog.pg_try_advisory_xact_lock({MIGRATION_LOCK_KEY}) AS acquired"
            ),
        ))
        .await?
        .ok_or_else(|| DbErr::Migration("migration lock result is missing".into()))?;
    if !row.try_get::<bool>("", "acquired")? {
        return Err(DbErr::Migration(
            ExecutionError::ConcurrentWriter.to_string(),
        ));
    }
    Ok(())
}

#[derive(Debug, Error)]
pub enum ExecutionError {
    #[error("read restored phase request: {0}")]
    RestoredRequestIo(#[from] std::io::Error),
    #[error("decode restored phase request: {0}")]
    RestoredRequestJson(#[from] serde_json::Error),
    #[error("restored migration history is not admissible: {0}")]
    InvalidRestoredHistory(&'static str),
    #[error("migration contributors outside reviewed target membership: {0:?}")]
    UnregisteredTargetContributors(Vec<String>),
    #[error("migration plan must be nonempty with distinct, nonempty identities")]
    InvalidPlan,
    #[error(
        "phase must name a complete ordered prerequisite prefix and nonempty contiguous steps from the compiled plan"
    )]
    InvalidPhase,
    #[error("migration journal is before the phase prerequisites or beyond its terminal boundary")]
    JournalOutsidePhase,
    #[error("nontransactional migration {0} requires an owner-proven recovery contract")]
    UnsupportedRecovery(String),
    #[error("another migration writer holds the database lock")]
    ConcurrentWriter,
    #[error("migration journal does not match the expected prefix")]
    InvalidJournal,
    #[error("runner was interrupted or failed; close it and reconcile through a new session")]
    Interrupted,
    #[error("migration {name} failed: {source}")]
    Migration { name: String, source: DbErr },
    #[error("migration database operation failed: {0}")]
    Database(#[from] DbErr),
    #[error("migration session connection failed: {0}")]
    Connection(#[from] sqlx::Error),
    #[error("{execution}; session cleanup also failed: {cleanup}")]
    Cleanup {
        #[source]
        execution: Box<ExecutionError>,
        cleanup: DbErr,
    },
}

type Result<T> = std::result::Result<T, ExecutionError>;

/// Untrusted execution restriction, not module/release authorization. Both lists
/// are checked against the full compiled composition by `connect_phase`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionPhase {
    pub expected_prefix: Vec<String>,
    pub steps: Vec<String>,
}

impl ExecutionPhase {
    fn range(&self, migrations: &[Step]) -> Result<Range<usize>> {
        let start = self.expected_prefix.len();
        let end = start
            .checked_add(self.steps.len())
            .ok_or(ExecutionError::InvalidPhase)?;
        if self.steps.is_empty()
            || end > migrations.len()
            || !self
                .expected_prefix
                .iter()
                .chain(&self.steps)
                .zip(&migrations[..end])
                .all(|(expected, step)| expected == step.name())
        {
            return Err(ExecutionError::InvalidPhase);
        }
        Ok(start..end)
    }
}

#[derive(Clone)]
struct Step {
    name: Arc<str>,
    transaction: Option<bool>,
    migration: Arc<dyn MigrationTrait>,
}

impl From<Box<dyn MigrationTrait>> for Step {
    fn from(migration: Box<dyn MigrationTrait>) -> Self {
        Self {
            name: migration.name().into(),
            transaction: migration.use_transaction(),
            migration: migration.into(),
        }
    }
}

impl MigrationName for Step {
    fn name(&self) -> &str {
        &self.name
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Step {
    async fn up(&self, manager: &SchemaManager) -> std::result::Result<(), DbErr> {
        self.migration.up(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> std::result::Result<(), DbErr> {
        self.migration.down(manager).await
    }

    fn use_transaction(&self) -> Option<bool> {
        self.transaction
    }
}

#[async_trait::async_trait]
impl MigratorTraitSelf for Step {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(self.clone())]
    }

    async fn get_pending_migrations<C: ConnectionTrait>(
        &self,
        db: &C,
    ) -> std::result::Result<Vec<Migration>, DbErr> {
        if Journal::find_by_id(self.name()).one(db).await?.is_some() {
            return Err(DbErr::Migration(
                "migration was applied outside this run".into(),
            ));
        }
        Ok(self.get_migration_files())
    }
}

#[cfg(any(feature = "composition-base", test))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallerSchemaPhase {
    Owner,
    Remaining,
}

#[cfg(any(feature = "composition-base", test))]
pub(crate) struct CheckedMigrationPlan(Vec<Step>);

#[cfg(any(feature = "composition-base", test))]
impl CheckedMigrationPlan {
    pub(crate) fn from_inventory(
        inventory: std::result::Result<MigrationInventory, MigrationInventoryError>,
    ) -> std::result::Result<Self, DbErr> {
        let inventory = inventory.map_err(|error| DbErr::Migration(error.to_string()))?;
        Ok(Self(
            inventory
                .into_migrations()
                .into_iter()
                .map(Step::from)
                .collect(),
        ))
    }

    #[cfg(feature = "composition-base")]
    pub(crate) fn retain(&mut self, mut include: impl FnMut(&str) -> bool) {
        self.0.retain(|step| include(step.name()));
    }

    pub(crate) async fn apply_installer_schema(
        self,
        db: &DatabaseConnection,
        owner_schema: &[&'static str],
        phase: InstallerSchemaPhase,
    ) -> std::result::Result<(), DbErr> {
        let plan = Arc::new(self);
        let owner_schema = Arc::<[&'static str]>::from(owner_schema);
        loop {
            let plan = Arc::clone(&plan);
            let owner_schema = Arc::clone(&owner_schema);
            let applied = db
                .transaction(move |transaction| {
                    Box::pin(async move {
                        plan.apply_installer_batch(transaction, &owner_schema, phase)
                            .await
                    })
                })
                .await
                .map_err(|error| match error {
                    TransactionError::Connection(error) | TransactionError::Transaction(error) => {
                        error
                    }
                })?;
            if phase == InstallerSchemaPhase::Owner || !applied {
                return Ok(());
            }
        }
    }

    async fn apply_installer_batch(
        &self,
        transaction: &DatabaseTransaction,
        owner_schema: &[&str],
        phase: InstallerSchemaPhase,
    ) -> std::result::Result<bool, DbErr> {
        lock_schema_transaction(transaction).await?;
        // Validate the journal against the full inventory, including the sparse
        // owner-bootstrap identities, before restricting the write set.
        let pending = self.get_pending_migrations_read_only(transaction).await?;
        let pending_names: HashSet<_> = pending.iter().map(Migration::name).collect();
        if phase == InstallerSchemaPhase::Remaining
            && owner_schema.iter().any(|name| pending_names.contains(name))
        {
            return Err(DbErr::Migration(
                "installer owner schema must be applied first".into(),
            ));
        }
        let selected = self.0.iter().filter(|step| {
            pending_names.contains(step.name())
                && (phase == InstallerSchemaPhase::Remaining || owner_schema.contains(&step.name()))
        });
        if let Some(step) = selected
            .clone()
            .find(|step| step.use_transaction() == Some(false))
        {
            return Err(DbErr::Migration(format!(
                "installer migration {} must support transactional execution",
                step.name()
            )));
        }
        let mut applied = false;
        for step in selected {
            MigratorTraitSelf::up(step, transaction, Some(1)).await?;
            if Journal::find_by_id(step.name())
                .one(transaction)
                .await?
                .is_none()
            {
                return Err(DbErr::Migration(format!(
                    "installer migration {} is missing from the journal",
                    step.name()
                )));
            }
            applied = true;
            if phase == InstallerSchemaPhase::Remaining {
                // Commit each step and its journal entry before the next step.
                break;
            }
        }
        Ok(applied)
    }
}

#[cfg(any(feature = "composition-base", test))]
#[async_trait::async_trait]
impl MigratorTraitSelf for CheckedMigrationPlan {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self.0
            .iter()
            .map(|migration| Box::new(migration.clone()) as Box<dyn MigrationTrait>)
            .collect()
    }
}

enum JournalBoundary {
    Prefix,
    Restored {
        database: String,
        identity: RestoredDatabaseIdentity,
        #[cfg(feature = "scope-execution")]
        scope_authorization: Option<scope_authorization::VerifiedStandardScopeAuthorization>,
        #[cfg(feature = "scope-execution")]
        completion_context: Option<scope_completion::CompletionContext>,
        captured: Vec<CapturedMigration>,
    },
}

enum State {
    Ready(usize),
    Interrupted,
}

/// Owns a single PostgreSQL backend. A lost backend can never be replaced in
/// this runner, including while a migration or boundary assertion is running.
/// Call `close()` on every result path to release its connection and lock.
pub struct StepRunner {
    database: DatabaseConnection,
    migrations: Vec<Step>,
    end: usize,
    state: State,
    boundary: JournalBoundary,
}

impl StepRunner {
    pub async fn connect(url: &str, migrations: Vec<Box<dyn MigrationTrait>>) -> Result<Self> {
        Self::connect_plan(url, migrations, None).await
    }

    /// Execute only the requested contiguous phase while retaining the complete
    /// plan for predecessor/journal checks. Resume accepts committed prefixes
    /// inside this phase, including its end, but never outside its boundaries.
    pub async fn connect_phase(
        url: &str,
        migrations: Vec<Box<dyn MigrationTrait>>,
        phase: ExecutionPhase,
    ) -> Result<Self> {
        Self::connect_plan(url, migrations, Some(phase)).await
    }

    async fn connect_plan(
        url: &str,
        migrations: Vec<Box<dyn MigrationTrait>>,
        phase: Option<ExecutionPhase>,
    ) -> Result<Self> {
        let migrations: Vec<_> = migrations.into_iter().map(Step::from).collect();
        let names: HashSet<_> = migrations.iter().map(|step| step.name()).collect();
        if migrations.is_empty()
            || names.len() != migrations.len()
            || names.iter().any(|name| name.trim().is_empty())
        {
            return Err(ExecutionError::InvalidPlan);
        }
        let range = match phase {
            Some(phase) => phase.range(&migrations)?,
            None => 0..migrations.len(),
        };
        Self::connect_steps(url, migrations, range, JournalBoundary::Prefix).await
    }

    /// Separate isolated restored-history mode. Normal connect()/connect_phase()
    /// remain prefix-only. The exact pending list is derived again from the
    /// actual target inventory; no caller-supplied SQL or journal edits.
    pub async fn connect_restored_phase(
        url: &str,
        inventory: crate::MigrationInventory,
        phase: RestoredExecutionPhase,
    ) -> Result<Self> {
        if !recovery::valid_isolated_database(&phase.isolated_database) {
            return Err(ExecutionError::InvalidRestoredHistory(
                "invalid isolated database name",
            ));
        }
        phase.database_identity.validate()?;
        let plan = plan_restored_migrations(&inventory, &phase.captured, &phase.excluded_modules)?;
        if plan.pending != phase.steps {
            return Err(ExecutionError::InvalidRestoredHistory(
                "restored steps differ from exact target plan",
            ));
        }
        let selected: HashSet<_> = plan.pending.iter().map(String::as_str).collect();
        let pending: Vec<_> = inventory
            .into_migrations()
            .into_iter()
            .filter(|migration| selected.contains(migration.name()))
            .map(Step::from)
            .collect();
        let end = pending.len();
        Self::connect_steps(
            url,
            pending,
            0..end,
            JournalBoundary::Restored {
                database: phase.isolated_database,
                identity: phase.database_identity,
                #[cfg(feature = "scope-execution")]
                scope_authorization: None,
                #[cfg(feature = "scope-execution")]
                completion_context: None,
                captured: phase.captured,
            },
        )
        .await
    }

    /// Operator-reviewed request adapter for the offline CLI. The compiled
    /// target inventory must match the exact exported declaration bytes.
    /// This does not establish authenticated release or serving authority.
    pub async fn connect_acknowledged_restored_phase(
        url: &str,
        inventory: crate::MigrationInventory,
        preview: RestoredPhasePreview,
        acknowledgement: &str,
    ) -> Result<Self> {
        preview.validate_acknowledgement(acknowledgement)?;
        if restored_inventory_sha256(&inventory)? != preview.request.target_inventory_sha256 {
            return Err(ExecutionError::InvalidRestoredHistory(
                "compiled target migration inventory differs from reviewed export",
            ));
        }
        Self::connect_restored_phase(url, inventory, preview.request.phase).await
    }

    /// Isolated Standard scope DDL requires a separately signed recovery
    /// authorization, not the archive acknowledgement. No serving admission.
    #[cfg(feature = "scope-execution")]
    pub async fn connect_authorized_standard_scope(
        url: &str,
        inventory: crate::MigrationInventory,
        preview: RestoredPhasePreview,
        acknowledgement: &str,
        authorization: &StandardScopeExecutionAuthorization,
        trusted_key_base64: &str,
    ) -> Result<Self> {
        let reviewed = review_standard_scope_request(&inventory, &preview, acknowledgement)?;
        let authority = authorization.verify(&preview, trusted_key_base64)?;
        let completion_context = scope_completion::CompletionContext {
            reviewed_request_sha256: preview.acknowledgement_sha256.clone(),
            archive_sha256: preview.request.archive_sha256.clone(),
            target_inventory_sha256: preview.request.target_inventory_sha256.clone(),
            review: reviewed.clone(),
            excluded_modules: preview.request.phase.excluded_modules.clone(),
        };
        let phase = preview.request.phase;
        let selected: HashSet<_> = reviewed
            .migration_plan
            .pending
            .iter()
            .map(String::as_str)
            .collect();
        let pending: Vec<_> = inventory
            .into_migrations()
            .into_iter()
            .filter(|migration| selected.contains(migration.name()))
            .map(Step::from)
            .collect();
        let end = pending.len();
        Self::connect_steps(
            url,
            pending,
            0..end,
            JournalBoundary::Restored {
                database: phase.isolated_database,
                identity: phase.database_identity,
                scope_authorization: Some(authority),
                completion_context: Some(completion_context),
                captured: phase.captured,
            },
        )
        .await
    }

    async fn connect_steps(
        url: &str,
        migrations: Vec<Step>,
        range: Range<usize>,
        boundary: JournalBoundary,
    ) -> Result<Self> {
        for step in &migrations[range.clone()] {
            if step.use_transaction() == Some(false) {
                return Err(ExecutionError::UnsupportedRecovery(step.name().into()));
            }
        }

        let database = connect_locked_database(url).await?;
        let initial = async {
            match &boundary {
                JournalBoundary::Prefix => {
                    // A missing journal is an explicitly empty initial history. Reject
                    // missing prerequisites before even creating the journal table.
                    let applied = if SchemaManager::new(&database)
                        .has_table("seaql_migrations")
                        .await?
                    {
                        read_journal(&database).await?
                    } else {
                        HashSet::new()
                    };
                    verify_prefix(&migrations, &applied, applied.len())?;
                    if applied.len() < range.start || applied.len() > range.end {
                        return Err(ExecutionError::JournalOutsidePhase);
                    }
                    migrations[0].install(&database).await?;
                    Ok(applied.len())
                }
                JournalBoundary::Restored {
                    database: expected,
                    identity,
                    #[cfg(feature = "scope-execution")]
                    scope_authorization,
                    captured,
                    ..
                } => {
                    recovery::check_database(&database, expected, identity).await?;
                    #[cfg(feature = "scope-execution")]
                    if scope_authorization
                        .as_ref()
                        .is_some_and(|grant| chrono::Utc::now() >= grant.expires_at)
                    {
                        return Err(ExecutionError::InvalidRestoredHistory(
                            "scope execution authorization expired before migration start",
                        ));
                    }
                    recovery::observed_progress(&database, captured, &migrations).await
                }
            }
        }
        .await;
        match initial {
            Ok(next) => Ok(Self {
                database,
                migrations,
                end: range.end,
                state: State::Ready(next),
                boundary,
            }),
            Err(error) => match database.close().await {
                Ok(()) => Err(error),
                Err(cleanup) => Err(ExecutionError::Cleanup {
                    execution: Box::new(error),
                    cleanup,
                }),
            },
        }
    }

    pub fn database(&self) -> &DatabaseConnection {
        &self.database
    }

    pub fn pending_migrations(&self) -> Result<impl Iterator<Item = &str>> {
        let State::Ready(next) = self.state else {
            return Err(ExecutionError::Interrupted);
        };
        Ok(self.migrations[next..self.end]
            .iter()
            .map(|step| step.name()))
    }

    /// Returns only after commit and exact journal-boundary verification. A failed
    /// or cancelled call poisons this runner. No next step may follow it.
    pub async fn apply_next(&mut self) -> Result<Option<String>> {
        let State::Ready(next) = self.state else {
            return Err(ExecutionError::Interrupted);
        };
        self.state = State::Interrupted;
        self.verify_boundary(next).await?;
        if next == self.end {
            self.state = State::Ready(next);
            return Ok(None);
        }
        #[cfg(feature = "scope-execution")]
        if let JournalBoundary::Restored {
            scope_authorization: Some(grant),
            ..
        } = &self.boundary
            && chrono::Utc::now() >= grant.expires_at
        {
            return Err(ExecutionError::InvalidRestoredHistory(
                "scope execution authorization expired before migration start",
            ));
        }
        let step = &self.migrations[next];
        let name = step.name().to_owned();
        MigratorTraitSelf::up(step, &self.database, Some(1))
            .await
            .map_err(|source| ExecutionError::Migration {
                name: name.clone(),
                source,
            })?;
        self.verify_boundary(next + 1).await?;
        self.state = State::Ready(next + 1);
        Ok(Some(name))
    }

    async fn verify_boundary(&self, completed: usize) -> Result<()> {
        match &self.boundary {
            JournalBoundary::Prefix => verify_prefix(
                &self.migrations,
                &read_journal(&self.database).await?,
                completed,
            ),
            JournalBoundary::Restored {
                database,
                identity,
                captured,
                ..
            } => {
                recovery::check_database(&self.database, database, identity).await?;
                let observed =
                    recovery::observed_progress(&self.database, captured, &self.migrations).await?;
                if observed != completed {
                    return Err(ExecutionError::InvalidRestoredHistory(
                        "restored execution boundary changed",
                    ));
                }
                Ok(())
            }
        }
    }

    /// Observe and seal terminal journal evidence on the exact same locked
    /// connection. A partial/failed runner or any non-scope runner refuses.
    #[cfg(feature = "scope-execution")]
    pub async fn observe_standard_scope_completion(
        &self,
    ) -> Result<StandardScopeCompletionReceipt> {
        if !matches!(self.state, State::Ready(next) if next == self.end) {
            return Err(ExecutionError::InvalidRestoredHistory(
                "scope migration phase is not terminal",
            ));
        }
        let JournalBoundary::Restored {
            database,
            identity,
            captured,
            scope_authorization: Some(authority),
            completion_context: Some(context),
        } = &self.boundary
        else {
            return Err(ExecutionError::InvalidRestoredHistory(
                "runner does not hold signed scope execution evidence",
            ));
        };
        recovery::check_database(&self.database, database, identity).await?;
        let terminal =
            rustok_core::migrations::observe_postgres_migration_journal(&self.database).await?;
        if recovery::validate_observed_progress(&terminal, captured, &self.migrations)? != self.end
        {
            return Err(ExecutionError::InvalidRestoredHistory(
                "scope completion journal is not terminal",
            ));
        }
        StandardScopeCompletionReceipt::from_observation(
            authority,
            context,
            database,
            identity,
            captured,
            &self.migrations,
            terminal,
        )
    }

    /// Releases resources even when execution stopped early or failed. Closing
    /// a runner does not certify completion or authorize retrying partial work.
    pub async fn close(self) -> Result<()> {
        self.database.close().await?;
        Ok(())
    }
}

/// Acquire the canonical migration writer fence on one non-reconnecting
/// backend. The caller must close on every path.
async fn connect_locked_database(url: &str) -> Result<DatabaseConnection> {
    let connected = Arc::new(AtomicBool::new(false));
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .min_connections(0)
        .idle_timeout(None)
        .max_lifetime(None)
        .acquire_timeout(Duration::from_secs(5))
        .after_connect(move |_, _| {
            let replacement = connected.swap(true, Ordering::SeqCst);
            Box::pin(async move {
                if replacement {
                    Err(sqlx::Error::Protocol(
                        "migration session lost; reconnect forbidden".into(),
                    ))
                } else {
                    Ok(())
                }
            })
        })
        .connect(url)
        .await?;
    let database = SqlxPostgresConnector::from_sqlx_postgres_pool(pool);
    let locked = async {
        let row = database
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                format!("SELECT pg_catalog.pg_try_advisory_lock({MIGRATION_LOCK_KEY}) AS acquired"),
            ))
            .await?
            .ok_or_else(|| DbErr::Custom("migration lock result is missing".into()))?;
        if !row.try_get::<bool>("", "acquired")? {
            return Err(ExecutionError::ConcurrentWriter);
        }
        Ok(())
    }
    .await;
    match locked {
        Ok(()) => Ok(database),
        Err(error) => match database.close().await {
            Ok(()) => Err(error),
            Err(cleanup) => Err(ExecutionError::Cleanup {
                execution: Box::new(error),
                cleanup,
            }),
        },
    }
}

async fn read_journal(database: &DatabaseConnection) -> Result<HashSet<String>> {
    let rows = Journal::find().all(database).await?;
    let count = rows.len();
    let names: HashSet<_> = rows.into_iter().map(|row| row.version).collect();
    if names.len() != count {
        return Err(ExecutionError::InvalidJournal);
    }
    Ok(names)
}

fn verify_prefix(migrations: &[Step], applied: &HashSet<String>, expected: usize) -> Result<()> {
    if expected > migrations.len()
        || applied.len() != expected
        || !migrations[..expected]
            .iter()
            .all(|step| applied.contains(step.name()))
    {
        return Err(ExecutionError::InvalidJournal);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rustok_test_utils::{
        postgres_fixture::{PostgresDatabase, with_postgres_database},
        unique_postgres_database_name,
    };

    use super::*;

    struct Script(&'static str, &'static str);

    impl MigrationName for Script {
        fn name(&self) -> &str {
            self.0
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for Script {
        async fn up(&self, manager: &SchemaManager) -> std::result::Result<(), DbErr> {
            manager.get_connection().execute_unprepared(self.1).await?;
            Ok(())
        }
    }

    fn inventory() -> std::result::Result<MigrationInventory, MigrationInventoryError> {
        MigrationInventory::compose(
            vec![
                Box::new(Script("m01_owner", "CREATE TABLE first_owner (id integer)")),
                Box::new(Script(
                    "m02_remaining",
                    "CREATE TABLE durable_step (id integer)",
                )),
                Box::new(Script(
                    "m03_owner",
                    "CREATE TABLE second_owner (id integer)",
                )),
                Box::new(Script(
                    "m04_remaining",
                    "CREATE TABLE interrupted_step (id integer); INSERT INTO ready VALUES (1)",
                )),
            ],
            &[],
        )
    }

    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL and RUSTOK_MIGRATION_VERIFY_TEST_ADMIN_URL"]
    async fn postgres_installer_retries_with_the_shared_writer_lock()
    -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let admin_url = std::env::var("RUSTOK_MIGRATION_VERIFY_TEST_ADMIN_URL")?;
        let name = unique_postgres_database_name("rustok_installer_retry");
        with_postgres_database(&admin_url, &name, |fixture| async move {
            exercise_installer_retry(&fixture).await
        })
        .await?;
        Ok(())
    }

    async fn exercise_installer_retry(
        fixture: &PostgresDatabase,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use InstallerSchemaPhase::{Owner, Remaining};
        const OWNER: &[&str] = &["m01_owner", "m03_owner"];
        let db = fixture.connection();
        let apply = |phase| {
            let db = &db;
            async move {
                CheckedMigrationPlan::from_inventory(inventory())?
                    .apply_installer_schema(db, OWNER, phase)
                    .await
            }
        };
        let manager = SchemaManager::new(&db);
        assert!(apply(Remaining).await.is_err_and(|error| {
            error
                .to_string()
                .contains("owner schema must be applied first")
        }));
        assert!(!manager.has_table("seaql_migrations").await?);
        apply(Owner).await?;
        assert!(manager.has_table("second_owner").await?);
        assert!(!manager.has_table("durable_step").await?);

        assert!(
            apply(Remaining)
                .await
                .is_err_and(|error| error.to_string().contains("ready"))
        );
        assert!(manager.has_table("durable_step").await?);
        assert!(!manager.has_table("interrupted_step").await?);
        assert!(
            Journal::find_by_id("m02_remaining")
                .one(&db)
                .await?
                .is_some()
        );
        assert!(
            Journal::find_by_id("m04_remaining")
                .one(&db)
                .await?
                .is_none()
        );

        db.execute_unprepared("CREATE TABLE ready (id integer PRIMARY KEY)")
            .await?;
        apply(Remaining).await?;
        let runner = StepRunner::connect(fixture.url(), inventory()?.into_migrations()).await?;
        let owner = apply(Owner).await;
        let remaining = apply(Remaining).await;
        runner.close().await?;
        for result in [owner, remaining] {
            assert!(result.is_err_and(|error| error.to_string().contains("migration writer")));
        }
        apply(Owner).await?;
        apply(Remaining).await?;
        assert!(manager.has_table("interrupted_step").await?);
        Ok(())
    }
}
