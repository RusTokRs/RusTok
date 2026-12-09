//! Host-global Events profile persistence and commit-time cutover authority.
use std::future::Future;

use rustok_iggy::{
    IggyTransport,
    postgres_journal::{JournalRetirement, PostgresEventJournal, PostgresJournalTransport},
};
use rustok_outbox::{IggyCutover, RelayConfig};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, Set, TransactionTrait,
    sea_query::OnConflict,
};
use uuid::Uuid;

use crate::{EventDeliveryProfile, IggyJournalSettings};
use crate::event_delivery_settings::{self, Entity};

const SINGLETON_ID: i32 = 1;

#[derive(Debug)]
pub enum EventDeliverySettingsError {
    InvalidProfile(String),
    IggyNotConfigured(String),
    JournalUnavailable,
    OutboxDrainRequired,
    ReverseCutoverRequired,
    Database(sea_orm::DbErr),
}

impl std::fmt::Display for EventDeliverySettingsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidProfile(value) => write!(
                formatter,
                "invalid event delivery profile `{value}`; select outbox or iggy"
            ),
            Self::IggyNotConfigured(reason) => write!(
                formatter,
                "Configure the Iggy connector before selecting this profile: {reason}"
            ),
            Self::JournalUnavailable => write!(
                formatter,
                "Configure the PostgreSQL journal and initialize its checkpoint before selecting Iggy"
            ),
            Self::OutboxDrainRequired => {
                write!(
                    formatter,
                    "Finish processing pending Outbox deliveries before selecting Iggy"
                )
            }
            Self::ReverseCutoverRequired => {
                write!(
                    formatter,
                    "Returning from Iggy to Outbox requires a reverse cutover"
                )
            }
            Self::Database(error) => {
                write!(formatter, "event delivery settings database error: {error}")
            }
        }
    }
}

impl From<sea_orm::DbErr> for EventDeliverySettingsError {
    fn from(value: sea_orm::DbErr) -> Self {
        Self::Database(value)
    }
}

/// Read the deployment's persisted profile, using the bootstrap default only
/// if the singleton has not yet been initialized.
pub async fn desired_profile(
    db: &impl ConnectionTrait,
    default_profile: EventDeliveryProfile,
) -> Result<EventDeliveryProfile, EventDeliverySettingsError> {
    match Entity::find_by_id(SINGLETON_ID).one(db).await? {
        Some(row) => EventDeliveryProfile::parse_persisted(&row.profile)
            .ok_or(EventDeliverySettingsError::InvalidProfile(row.profile)),
        None => Ok(default_profile),
    }
}

/// Host-provided values for one requested profile change.
pub struct ProfileChange {
    pub default_profile: EventDeliveryProfile,
    pub active_profile: EventDeliveryProfile,
    pub profile: EventDeliveryProfile,
    pub actor_id: Uuid,
}

/// Own the transition from preflight to commit. Host-specific readiness and
/// retirement-proof preparation are lazy futures, evaluated only for the
/// selected route. The host cannot call the commit step directly.
pub async fn save_profile(
    db: &DatabaseConnection,
    change: ProfileChange,
    relay_config: &RelayConfig,
    iggy_preflight: impl Future<Output = Result<(), EventDeliverySettingsError>>,
    prepare_retirement: impl Future<
        Output = Result<(PostgresJournalTransport, JournalRetirement), EventDeliverySettingsError>,
    >,
) -> Result<(), EventDeliverySettingsError> {
    if change.profile == EventDeliveryProfile::OutboxIggy {
        return Err(EventDeliverySettingsError::InvalidProfile(
            change.profile.as_str().to_owned(),
        ));
    }
    if change.profile == EventDeliveryProfile::Iggy {
        iggy_preflight.await?;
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
        // A fresh Iggy installation must provision Outbox before attempting a return.
        IggyCutover::verify_standalone_drain(db).await.map_err(reverse_error)?;
        Some(prepare_retirement.await?)
    } else {
        None
    };
    commit_profile_change(db, change, relay_config, retirement).await
}

/// Prepare the journal retirement proof from the host's admitted broker and
/// composed consumer groups. The private commit step revalidates the proof
/// under the existing transaction fences.
pub async fn prepare_iggy_retirement(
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
    relay_config: &RelayConfig,
    retirement: Option<(PostgresJournalTransport, JournalRetirement)>,
) -> Result<(), EventDeliverySettingsError> {
    let ProfileChange { default_profile, active_profile, profile, actor_id } = change;
    if profile == EventDeliveryProfile::OutboxIggy {
        return Err(EventDeliverySettingsError::InvalidProfile(profile.as_str().to_owned()));
    }
    if retirement.is_some() && profile != EventDeliveryProfile::Outbox {
        return Err(EventDeliverySettingsError::ReverseCutoverRequired);
    }
    let txn = db.begin().await?;
    if retirement.is_some() {
        // The relay policy acquires its fence at READ COMMITTED before
        // examining other rows in this transaction.
        relay_config
            .verify_execution_admission_in_tx(&txn)
            .await
            .map_err(reverse_error)?;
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
        IggyCutover::verify_standalone_drain_in_tx(&txn)
            .await
            .map_err(reverse_error)?;
        IggyCutover::verify_local_resume(&txn)
            .await
            .map_err(reverse_error)?;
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
    .exec_without_returning(&txn)
    .await?;
    let saved = Entity::find_by_id(SINGLETON_ID).one(&txn).await?;
    if !saved
        .is_some_and(|row| row.profile == profile.as_str() && row.updated_by == Some(actor_id))
    {
        return Err(sea_orm::DbErr::Custom(
            "Events delivery profile write did not persist the requested state".into(),
        )
        .into());
    }
    txn.commit().await?;
    Ok(())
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

pub async fn verify_outbox_drain_for_iggy(db: &sea_orm::DatabaseConnection) -> rustok_core::Result<()> {
    if sea_orm_migration::SchemaManager::new(db)
        .has_table("sys_events")
        .await?
    {
        IggyCutover::verify_standalone_drain(db).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn commit_authority_rejects_legacy_profile_before_database_access() {
        let db = DatabaseConnection::default();
        let change = ProfileChange {
            default_profile: EventDeliveryProfile::Outbox,
            active_profile: EventDeliveryProfile::Outbox,
            profile: EventDeliveryProfile::OutboxIggy,
            actor_id: Uuid::nil(),
        };
        let result = save_profile(
            &db,
            change,
            &RelayConfig::default(),
            async { Err(EventDeliverySettingsError::JournalUnavailable) },
            async { Err(EventDeliverySettingsError::ReverseCutoverRequired) },
        ).await;
        assert!(matches!(result, Err(EventDeliverySettingsError::InvalidProfile(_))));
    }
}
