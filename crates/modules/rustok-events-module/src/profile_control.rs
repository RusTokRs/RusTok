//! Host-global Events profile persistence and commit-time cutover authority.
use std::collections::BTreeMap;

use rustok_iggy::{
    IggyTransport,
    postgres_journal::{JournalRetirement, PostgresEventJournal, PostgresJournalTransport},
};
use rustok_outbox_ports::RelayAdmissionBinding;
#[cfg(test)]
use rustok_outbox_ports::RelayConfig;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, Set, TransactionTrait,
    sea_query::OnConflict,
};
use uuid::Uuid;

use crate::event_delivery_settings::{self, Entity};
use crate::{
    EventDeliveryProfile, IggyConnectorSettingsContext, IggyConnectorSettingsError,
    IggyConnectorSettingsService, IggyJournalSettings,
};

use crate::verify_outbox_drain_for_iggy;
use rustok_events_embedded::{EventDeliverySettingsError, SINGLETON_ID, desired_profile};

/// Host-provided values for one requested profile change.
pub struct ProfileChange {
    pub default_profile: EventDeliveryProfile,
    pub active_profile: EventDeliveryProfile,
    pub profile: EventDeliveryProfile,
    pub actor_id: Uuid,
}

/// Operator-facing profile projection. Connector-specific reads are owned by
/// Events and never touch an uninstalled module's storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventDeliveryConfiguration {
    pub active_profile: EventDeliveryProfile,
    pub desired_profile: EventDeliveryProfile,
    pub iggy_mode: String,
    pub iggy_configured: bool,
    pub iggy_journal_ready: bool,
}

pub async fn delivery_configuration(
    ctx: &IggyConnectorSettingsContext<'_>,
    default_profile: EventDeliveryProfile,
    journal: Option<&IggyJournalSettings>,
) -> Result<EventDeliveryConfiguration, EventDeliverySettingsError> {
    let active_profile = ctx
        .active_runtime
        .as_ref()
        .map(|runtime| runtime.delivery_profile)
        .unwrap_or(default_profile);
    let desired_profile = desired_profile(ctx.db, default_profile).await?;
    let connector = IggyConnectorSettingsService::configuration(ctx)
        .await
        .map_err(|error| match error {
            IggyConnectorSettingsError::Owner(error) => {
                EventDeliverySettingsError::Database(sea_orm::DbErr::Custom(error.to_string()))
            }
            other => EventDeliverySettingsError::IggyNotConfigured(other.to_string()),
        })?;
    let iggy_journal_ready = if ctx.selection.supports_profile(EventDeliveryProfile::Iggy) {
        match journal {
            Some(settings) => crate::verify_iggy_journal(ctx.db, settings).await.is_ok(),
            None => false,
        }
    } else {
        false
    };
    Ok(EventDeliveryConfiguration {
        active_profile,
        desired_profile,
        iggy_mode: connector.desired_mode,
        iggy_configured: connector.configured,
        iggy_journal_ready,
    })
}

/// Own the transition from preflight to commit. The host supplies only
/// deployment context and a lazy inventory of historical consumer groups.
pub async fn save_profile(
    ctx: &IggyConnectorSettingsContext<'_>,
    change: ProfileChange,
    relay_admission: &RelayAdmissionBinding<sea_orm::DatabaseTransaction>,
    journal: Option<&IggyJournalSettings>,
    required_groups: impl FnOnce(
        &IggyJournalSettings,
    )
        -> Result<BTreeMap<String, Vec<String>>, EventDeliverySettingsError>,
) -> Result<(), EventDeliverySettingsError> {
    if change.profile == EventDeliveryProfile::OutboxIggy {
        return Err(EventDeliverySettingsError::InvalidProfile(
            change.profile.as_str().to_owned(),
        ));
    }
    ctx.selection
        .require_profile(change.profile)
        .map_err(|error| EventDeliverySettingsError::IggyNotConfigured(error.to_string()))?;
    let db = ctx.db;
    if change.profile == EventDeliveryProfile::Iggy {
        let settings = journal.ok_or(EventDeliverySettingsError::JournalUnavailable)?;
        crate::verify_iggy_journal(db, settings).await.map_err(|error| {
            tracing::warn!(%error, "Iggy profile requires an initialized PostgreSQL checkpoint");
            EventDeliverySettingsError::JournalUnavailable
        })?;
        if let Some(reason) = IggyConnectorSettingsService::readiness_error(ctx).await {
            return Err(EventDeliverySettingsError::IggyNotConfigured(reason));
        }
        if change.active_profile != EventDeliveryProfile::Iggy {
            verify_outbox_drain_for_iggy(db).await.map_err(|error| {
                tracing::warn!(%error, "Outbox drain check refused Iggy activation");
                EventDeliverySettingsError::OutboxDrainRequired
            })?;
        }
    }
    let retirement = if change.profile == EventDeliveryProfile::Outbox
        && iggy_journal_is_bound(db).await.map_err(reverse_error)?
    {
        relay_admission.require_selected().map_err(reverse_error)?;
        // A fresh Iggy installation must provision Outbox before attempting a return.
        rustok_outbox_storage::drain::verify_standalone_drain(db)
            .await
            .map_err(reverse_error)?;
        let settings = journal.ok_or(EventDeliverySettingsError::ReverseCutoverRequired)?;
        let runtime = ctx
            .active_runtime
            .as_ref()
            .ok_or(EventDeliverySettingsError::ReverseCutoverRequired)?;
        let groups = required_groups(settings)?;
        Some(
            runtime
                .prepare_iggy_retirement(db, settings, groups)
                .await
                .map_err(reverse_error)?,
        )
    } else {
        None
    };
    commit_profile_change(db, change, relay_admission, retirement).await
}

/// Prepare the journal retirement proof from the host's admitted broker and
/// composed consumer groups. The private commit step revalidates the proof
/// under the existing transaction fences.
pub(crate) async fn prepare_iggy_retirement(
    db: &DatabaseConnection,
    settings: &IggyJournalSettings,
    broker: &IggyTransport,
    mut groups: std::collections::BTreeMap<String, Vec<String>>,
) -> rustok_core::Result<(PostgresJournalTransport, JournalRetirement)> {
    let transport =
        PostgresJournalTransport::new(db.clone(), PostgresEventJournal::new(&settings.slot)?)?;
    for topic_groups in groups.values_mut() {
        topic_groups.sort_unstable();
        topic_groups.dedup();
    }
    let proof = transport
        .prepare_retirement(&settings.publication, broker, &groups)
        .await?;
    Ok((transport, proof))
}

/// Commit the desired profile and, when needed, retire the Iggy journal in
/// the same transaction after Events has admitted the transition.
/// Preserve relay-policy -> profile -> journal/Outbox lock order.
async fn commit_profile_change(
    db: &DatabaseConnection,
    change: ProfileChange,
    relay_admission: &RelayAdmissionBinding<sea_orm::DatabaseTransaction>,
    retirement: Option<(PostgresJournalTransport, JournalRetirement)>,
) -> Result<(), EventDeliverySettingsError> {
    let ProfileChange {
        default_profile,
        active_profile,
        profile,
        actor_id,
    } = change;
    if profile == EventDeliveryProfile::OutboxIggy {
        return Err(EventDeliverySettingsError::InvalidProfile(
            profile.as_str().to_owned(),
        ));
    }
    if retirement.is_some() && profile != EventDeliveryProfile::Outbox {
        return Err(EventDeliverySettingsError::ReverseCutoverRequired);
    }
    let txn = db.begin().await?;
    if retirement.is_some() {
        // The relay policy acquires its fence at READ COMMITTED before
        // examining other rows in this transaction.
        if let Err(error) = relay_admission
            .admit_in_tx(&txn, &crate::runtime_preparation::relay_admission_context())
            .await
        {
            return match txn.rollback().await {
                Ok(()) => Err(reverse_error(error)),
                Err(rollback) => Err(reverse_error(format!(
                    "{error}; relay admission rollback failed: {rollback}"
                ))),
            };
        }
    }
    if txn.get_database_backend() == DbBackend::Postgres {
        txn.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended('rustok.events.profile', 0))").await?;
    }
    let retired = PostgresEventJournal::is_retired(&txn)
        .await
        .map_err(reverse_error)?;
    if profile == EventDeliveryProfile::Iggy && retired {
        return Err(EventDeliverySettingsError::JournalUnavailable);
    }
    if let Some((transport, proof)) = retirement {
        if retired {
            // A parallel return committed the same transition.
            if desired_profile(&txn, default_profile).await? == EventDeliveryProfile::Outbox {
                txn.commit().await?;
                return Ok(());
            }
            return Err(EventDeliverySettingsError::ReverseCutoverRequired);
        }
        verify_outbox_resume_on(&txn).await.map_err(reverse_error)?;
        transport
            .retire_in_transaction(&txn, proof, actor_id)
            .await
            .map_err(reverse_error)?;
    } else if profile == EventDeliveryProfile::Outbox
        && !retired
        && (active_profile == EventDeliveryProfile::Iggy
            || desired_profile(&txn, default_profile).await? == EventDeliveryProfile::Iggy
            || iggy_journal_is_bound(&txn).await.map_err(reverse_error)?)
    {
        return Err(EventDeliverySettingsError::ReverseCutoverRequired);
    }

    persist_profile_on(&txn, profile, actor_id).await?;
    txn.commit().await?;
    Ok(())
}

/// Hold the canonical profile fence for an offline mutation. A competing
/// profile writer or diagnostic must finish before retirement can proceed.
pub(crate) async fn lock_offline_profile_on(
    txn: &sea_orm::DatabaseTransaction,
) -> rustok_core::Result<()> {
    let row = txn.query_one_raw(sea_orm::Statement::from_string(
        DbBackend::Postgres,
        "SELECT pg_catalog.pg_try_advisory_xact_lock(pg_catalog.hashtextextended('rustok.events.profile', 0)) AS locked",
    )).await?.ok_or_else(|| rustok_core::Error::Validation("Events profile fence unavailable".into()))?;
    if !row.try_get::<bool>("", "locked")? {
        return Err(rustok_core::Error::Validation(
            "Concurrent Events profile change".into(),
        ));
    }
    txn.execute_unprepared("LOCK TABLE event_delivery_settings IN SHARE ROW EXCLUSIVE MODE NOWAIT")
        .await?;
    Ok(())
}

pub(crate) async fn verify_outbox_resume_on(
    txn: &sea_orm::DatabaseTransaction,
) -> rustok_core::Result<()> {
    rustok_outbox_storage::drain::verify_local_resume_in_tx(txn).await
}

/// Write and read back the owner profile in the caller's transaction.
/// Only the Events transition paths may call this after admission.
pub(crate) async fn persist_profile_on(
    txn: &sea_orm::DatabaseTransaction,
    profile: EventDeliveryProfile,
    actor_id: Uuid,
) -> Result<(), EventDeliverySettingsError> {
    let now: chrono::DateTime<chrono::FixedOffset> = chrono::Utc::now().into();
    Entity::insert(event_delivery_settings::ActiveModel {
        id: Set(SINGLETON_ID),
        profile: Set(profile.as_str().to_string()),
        updated_by: Set(Some(actor_id)),
        created_at: Set(now),
        updated_at: Set(now),
    })
    .on_conflict(
        OnConflict::column(event_delivery_settings::Column::Id)
            .update_columns([
                event_delivery_settings::Column::Profile,
                event_delivery_settings::Column::UpdatedBy,
                event_delivery_settings::Column::UpdatedAt,
            ])
            .to_owned(),
    )
    .exec_without_returning(txn)
    .await?;
    let saved = Entity::find_by_id(SINGLETON_ID).one(txn).await?;
    if !saved.is_some_and(|row| row.profile == profile.as_str() && row.updated_by == Some(actor_id))
    {
        return Err(sea_orm::DbErr::Custom(
            "Events delivery profile write did not persist the requested state".into(),
        )
        .into());
    }
    Ok(())
}

/// Offline, bounded host evidence compaction. The retired journal may have
/// been decommissioned; the immutable transition and retirement remain.
pub async fn compact_retired_journal_completions(
    db: &DatabaseConnection,
    observation_id: Uuid,
    max_rows: u32,
) -> rustok_core::Result<u64> {
    use rustok_core::Error;
    if db.get_database_backend() != DbBackend::Postgres
        || observation_id.is_nil()
        || !(1..=4096).contains(&max_rows)
    {
        return Err(Error::Validation("Invalid journal compaction scope".into()));
    }
    let txn = db.begin().await?;
    let result = async {
        txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await?;
        txn.execute_unprepared("SET LOCAL row_security = off")
            .await?;
        lock_offline_profile_on(&txn).await?;
        // Require an explicit persisted profile; absence must not default to Outbox.
        let profile = Entity::find_by_id(SINGLETON_ID).one(&txn).await?;
        if !profile.is_some_and(|row| row.profile == EventDeliveryProfile::Outbox.as_str()) {
            return Err(Error::Validation(
                "Journal compaction requires persisted Outbox profile".into(),
            ));
        }
        PostgresJournalTransport::compact_retired_completions_on(&txn, observation_id, max_rows)
            .await
    }
    .await;
    match result {
        Ok(count) => {
            txn.commit().await?;
            Ok(count)
        }
        Err(error) => {
            txn.rollback().await?;
            Err(error)
        }
    }
}

fn reverse_error(error: impl std::fmt::Display) -> EventDeliverySettingsError {
    tracing::warn!(%error, "Iggy journal reverse cutover refused");
    EventDeliverySettingsError::ReverseCutoverRequired
}

/// A bound journal can contain committed events that are absent from Outbox.
/// Starting an Outbox profile after that point requires a reverse cutover.
async fn iggy_journal_is_bound<'db, C>(db: &'db C) -> rustok_core::Result<bool>
where
    C: sea_orm::ConnectionTrait,
    &'db C: sea_orm_migration::connection::IntoSchemaManagerConnection<'db>,
{
    use sea_orm::{DbBackend, Statement};

    if db.get_database_backend() != DbBackend::Postgres
        || PostgresEventJournal::is_retired(db).await?
        || !sea_orm_migration::SchemaManager::new(db)
            .has_table("iggy_journal_checkpoint")
            .await?
    {
        return Ok(false);
    }
    Ok(db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT 1 FROM iggy_journal_checkpoint WHERE broker_route IS NOT NULL LIMIT 1",
        ))
        .await?
        .is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Storage-level regression: use the real journal retirement migration,
    /// then inject a suppressed profile write. This is not live broker proof.
    #[tokio::test]
    #[ignore = "requires PostgreSQL schema creation privileges"]
    async fn retirement_and_profile_write_rollback_together()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use rustok_iggy::migrations::{
            EventEvidenceMigration, JournalDrainMigration, JournalRetirementMigration,
        };
        use sea_orm::{Database, Statement};
        use sea_orm_migration::{MigrationTrait, SchemaManager};

        let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
        let fixture = db.begin().await?;
        let schema = format!("events_retirement_{}", Uuid::new_v4().simple());
        fixture
            .execute_unprepared(&format!(
                "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
            ))
            .await?;
        let manager = SchemaManager::new(&fixture);
        EventEvidenceMigration.up(&manager).await?;
        JournalDrainMigration.up(&manager).await?;
        JournalRetirementMigration.up(&manager).await?;
        fixture
            .execute_unprepared(
                "CREATE TABLE event_delivery_settings (
                id integer PRIMARY KEY, profile text NOT NULL, updated_by uuid,
                created_at timestamptz NOT NULL, updated_at timestamptz NOT NULL
             );
             INSERT INTO event_delivery_settings VALUES (1, 'iggy', NULL, now(), now());
             UPDATE iggy_journal_admission SET drain_lsn = '0/20' WHERE singleton;
             CREATE FUNCTION suppress_profile_write() RETURNS trigger
             LANGUAGE plpgsql AS $body$ BEGIN RETURN NULL; END; $body$;
             CREATE TRIGGER suppress_profile_write BEFORE UPDATE ON event_delivery_settings
             FOR EACH ROW EXECUTE FUNCTION suppress_profile_write();",
            )
            .await?;

        let actor = Uuid::new_v4();
        // Fixture-only insertion; production must first prove global settlement.
        let retirement = || {
            Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO iggy_journal_retirement (drain_lsn, route, actor, consumer_boundaries)
             VALUES ('0/20', repeat('a', 64), $1, '[]'::jsonb)",
                [actor.into()],
            )
        };
        let attempt = fixture.begin().await?;
        attempt.execute_raw(retirement()).await?;
        assert!(
            persist_profile_on(&attempt, EventDeliveryProfile::Outbox, actor)
                .await
                .is_err()
        );
        attempt.rollback().await?;
        assert!(!PostgresEventJournal::is_retired(&fixture).await?);
        assert_eq!(
            desired_profile(&fixture, EventDeliveryProfile::Outbox)
                .await
                .map_err(|error| error.to_string())?,
            EventDeliveryProfile::Iggy,
        );

        fixture
            .execute_unprepared("DROP TRIGGER suppress_profile_write ON event_delivery_settings")
            .await?;
        let attempt = fixture.begin().await?;
        attempt.execute_raw(retirement()).await?;
        persist_profile_on(&attempt, EventDeliveryProfile::Outbox, actor)
            .await
            .map_err(|error| error.to_string())?;
        attempt.commit().await?;
        assert!(PostgresEventJournal::is_retired(&fixture).await?);
        let saved = Entity::find_by_id(SINGLETON_ID)
            .one(&fixture)
            .await?
            .ok_or("profile missing")?;
        assert_eq!(saved.profile, "outbox");
        assert_eq!(saved.updated_by, Some(actor));
        fixture.rollback().await?;
        Ok(())
    }

    #[tokio::test]
    async fn uninstalled_profile_change_is_rejected_before_journal_or_database() {
        let db = DatabaseConnection::default();
        let deployment = crate::IggyConfig::default();
        let ctx = IggyConnectorSettingsContext {
            db: &db,
            deployment: &deployment,
            selection: crate::EventModuleSelection::default(),
            active_runtime: None,
            secrets: None,
            settings_provider: None,
        };
        let change = ProfileChange {
            default_profile: EventDeliveryProfile::Outbox,
            active_profile: EventDeliveryProfile::Outbox,
            profile: EventDeliveryProfile::Iggy,
            actor_id: Uuid::nil(),
        };
        let error = save_profile(
            &ctx,
            change,
            &RelayAdmissionBinding::new(RelayConfig::default(), None),
            None,
            |_| panic!("missing connector cannot prepare retirement"),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(error, EventDeliverySettingsError::IggyNotConfigured(reason) if reason.contains("not installed"))
        );
    }

    #[tokio::test]
    async fn commit_authority_rejects_legacy_profile_before_database_access() {
        let db = DatabaseConnection::default();
        let change = ProfileChange {
            default_profile: EventDeliveryProfile::Outbox,
            active_profile: EventDeliveryProfile::Outbox,
            profile: EventDeliveryProfile::OutboxIggy,
            actor_id: Uuid::nil(),
        };
        let deployment = crate::IggyConfig::default();
        let ctx = IggyConnectorSettingsContext {
            db: &db,
            deployment: &deployment,
            selection: crate::EventModuleSelection::default(),
            active_runtime: None,
            secrets: None,
            settings_provider: None,
        };
        let result = save_profile(
            &ctx,
            change,
            &RelayAdmissionBinding::new(RelayConfig::default(), None),
            None,
            |_| panic!("legacy profile must not prepare retirement"),
        )
        .await;
        assert!(matches!(
            result,
            Err(EventDeliverySettingsError::InvalidProfile(_))
        ));
    }
}
