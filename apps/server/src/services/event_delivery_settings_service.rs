use rustok_iggy::{
    IggyTransport,
    postgres_journal::{JournalRetirement, PostgresEventJournal, PostgresJournalTransport},
};
use rustok_outbox::IggyCutover;
use sea_orm::{
    ConnectionTrait, DbBackend, EntityTrait, Set, TransactionTrait, sea_query::OnConflict,
};
use uuid::Uuid;

use crate::common::settings::EventDeliveryProfile;
use crate::models::_entities::event_delivery_settings::{self, Entity};
use crate::services::event_transport_factory::{iggy_journal_is_bound, outbox_relay_config};
use crate::services::server_runtime_context::ServerRuntimeContext;

const SINGLETON_ID: i32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventDeliveryConfiguration {
    pub active_profile: EventDeliveryProfile,
    pub desired_profile: EventDeliveryProfile,
    pub iggy_configured: bool,
    pub iggy_journal_ready: bool,
}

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

pub struct EventDeliverySettingsService;

impl EventDeliverySettingsService {
    pub async fn configuration(
        ctx: &ServerRuntimeContext,
    ) -> Result<EventDeliveryConfiguration, EventDeliverySettingsError> {
        let active_profile = Self::active_profile(ctx);
        let desired_profile = Self::desired_profile(ctx).await?;
        Ok(EventDeliveryConfiguration {
            active_profile,
            desired_profile,
            iggy_journal_ready: verify_iggy_journal(ctx).await.is_ok(),
            iggy_configured:
                crate::services::iggy_connector_settings_service::IggyConnectorSettingsService::readiness_error(ctx)
                    .await
                    .is_none(),
        })
    }

    pub fn active_profile(ctx: &ServerRuntimeContext) -> EventDeliveryProfile {
        ctx.shared_get::<std::sync::Arc<crate::services::event_transport_factory::EventRuntime>>()
            .map(|runtime| runtime.delivery_profile)
            .unwrap_or(ctx.settings().events.delivery_profile)
    }

    pub async fn desired_profile(
        ctx: &ServerRuntimeContext,
    ) -> Result<EventDeliveryProfile, EventDeliverySettingsError> {
        Self::desired_profile_on(ctx, ctx.db()).await
    }

    async fn desired_profile_on(
        ctx: &ServerRuntimeContext,
        db: &impl ConnectionTrait,
    ) -> Result<EventDeliveryProfile, EventDeliverySettingsError> {
        match Entity::find_by_id(SINGLETON_ID).one(db).await? {
            Some(row) => parse_persisted_profile(&row.profile),
            None => Ok(ctx.settings().events.delivery_profile),
        }
    }

    pub async fn save_profile(
        ctx: &ServerRuntimeContext,
        profile: EventDeliveryProfile,
        actor_id: Uuid,
    ) -> Result<(), EventDeliverySettingsError> {
        if profile == EventDeliveryProfile::OutboxIggy {
            return Err(EventDeliverySettingsError::InvalidProfile(
                profile.as_str().to_owned(),
            ));
        }
        let active_profile = Self::active_profile(ctx);
        if profile == EventDeliveryProfile::Iggy {
            verify_iggy_journal(ctx).await.map_err(|error| {
                tracing::warn!(%error, "Iggy profile requires an initialized PostgreSQL checkpoint");
                EventDeliverySettingsError::JournalUnavailable
            })?;
        }
        if profile.requires_iggy()
            && let Some(reason) =
                crate::services::iggy_connector_settings_service::IggyConnectorSettingsService::readiness_error(ctx)
                    .await
        {
            return Err(EventDeliverySettingsError::IggyNotConfigured(reason));
        }
        if profile == EventDeliveryProfile::Iggy && active_profile != EventDeliveryProfile::Iggy {
            crate::services::event_transport_factory::verify_outbox_drain_for_iggy(ctx.db())
                .await
                .map_err(|error| {
                    tracing::warn!(%error, "Outbox drain check refused Iggy activation");
                    EventDeliverySettingsError::OutboxDrainRequired
                })?;
        }

        let retirement = if profile == EventDeliveryProfile::Outbox
            && iggy_journal_is_bound(ctx.db())
                .await
                .map_err(reverse_error)?
        {
            Some(prepare_outbox_return(ctx).await.map_err(reverse_error)?)
        } else {
            None
        };

        let txn = ctx.db().begin().await?;
        if retirement.is_some() {
            // The relay policy acquires its fence at READ COMMITTED before
            // examining other rows in this transaction.
            outbox_relay_config(ctx.settings())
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
                if Self::desired_profile_on(ctx, &txn).await? == EventDeliveryProfile::Outbox {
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
                || Self::desired_profile_on(ctx, &txn).await? == EventDeliveryProfile::Iggy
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
}

fn reverse_error(error: impl std::fmt::Display) -> EventDeliverySettingsError {
    tracing::warn!(%error, "Iggy journal reverse cutover refused");
    EventDeliverySettingsError::ReverseCutoverRequired
}

async fn prepare_outbox_return(
    ctx: &ServerRuntimeContext,
) -> crate::error::Result<(PostgresJournalTransport, JournalRetirement)> {
    // A fresh Iggy installation must provision Outbox before attempting a return.
    IggyCutover::verify_standalone_drain(ctx.db()).await?;
    let settings = ctx.settings().events.iggy_journal.as_ref().ok_or_else(|| {
        crate::error::Error::BadRequest("Iggy journal settings are missing".into())
    })?;
    let broker = ctx
        .shared_get::<std::sync::Arc<IggyTransport>>()
        .ok_or_else(|| {
            crate::error::Error::BadRequest("Run the reverse cutover on an active Iggy host".into())
        })?;
    let transport =
        PostgresJournalTransport::new(ctx.db_clone(), PostgresEventJournal::new(&settings.slot)?)?;
    let mut groups = settings.required_consumer_groups.clone();
    #[cfg(feature = "mod-product")]
    {
        use crate::services::product_index_refresh_worker as product;
        if product::product_index_refresh_consumer_enabled()? {
            groups
                .entry(product::PRODUCT_INDEX_REFRESH_TOPIC.into())
                .or_default()
                .push(product::PRODUCT_INDEX_REFRESH_CONSUMER_GROUP.into());
        }
    }
    #[cfg(feature = "mod-forum")]
    if crate::services::forum_search_inbox_worker::forum_search_contract_consumer_enabled()? {
        groups
            .entry(rustok_search::FORUM_SEARCH_CONTRACT_TOPIC.into())
            .or_default()
            .push(rustok_search::FORUM_SEARCH_CONTRACT_CONSUMER_GROUP.into());
    }
    #[cfg(feature = "mod-social_graph")]
    if crate::services::social_graph_index_worker::social_graph_index_consumer_enabled()? {
        use rustok_social_graph::index_consumer::{
            SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, SOCIAL_GRAPH_INDEX_TOPIC,
        };
        groups
            .entry(SOCIAL_GRAPH_INDEX_TOPIC.into())
            .or_default()
            .push(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.into());
    }
    for topic_groups in groups.values_mut() {
        topic_groups.sort_unstable();
        topic_groups.dedup();
    }
    let proof = transport
        .prepare_retirement(&settings.publication, &broker, &groups)
        .await?;
    Ok((transport, proof))
}

async fn verify_iggy_journal(ctx: &ServerRuntimeContext) -> crate::error::Result<()> {
    let journal = ctx.settings().events.iggy_journal.as_ref().ok_or_else(|| {
        crate::error::Error::BadRequest("PostgreSQL event journal configuration is missing".into())
    })?;
    if ctx.db().get_database_backend() != sea_orm::DbBackend::Postgres {
        return Err(crate::error::Error::BadRequest(
            "The Iggy event journal requires PostgreSQL".into(),
        ));
    }
    crate::services::event_transport_factory::iggy_journal_replication(journal)?;
    rustok_iggy::postgres_journal::PostgresEventJournal::new(&journal.slot)?
        .verify_initialized_checkpoint(ctx.db(), &journal.publication)
        .await?;
    Ok(())
}

fn parse_persisted_profile(
    value: &str,
) -> Result<EventDeliveryProfile, EventDeliverySettingsError> {
    if value == EventDeliveryProfile::OutboxIggy.as_str() {
        return Ok(EventDeliveryProfile::OutboxIggy);
    }
    EventDeliveryProfile::parse(value)
        .ok_or_else(|| EventDeliverySettingsError::InvalidProfile(value.to_string()))
}

#[cfg(test)]
pub(crate) async fn event_delivery_settings_test_db() -> sea_orm::DatabaseConnection {
    use sea_orm::{ConnectOptions, Database};
    use sea_orm_migration::{MigratorTrait, SchemaManager};

    let mut options = ConnectOptions::new("sqlite::memory:");
    options.max_connections(1);
    let db = Database::connect(options).await.expect("connect SQLite");
    let migration = rustok_migrations::SqliteTestMigrator::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20260723_000001_create_event_delivery_settings")
        .expect("event delivery settings migration");
    migration
        .up(&SchemaManager::new(&db))
        .await
        .expect("install event delivery settings schema");
    db
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::settings::RustokSettings;
    use crate::services::event_transport_factory::EventRuntime;
    use rustok_core::events::MemoryTransport;
    use std::sync::Arc;

    #[tokio::test]
    async fn singleton_profile_saves_preserve_creation_and_replace_actor() {
        let db = event_delivery_settings_test_db().await;
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let first_actor = Uuid::new_v4();
        let second_actor = Uuid::new_v4();
        let final_actor = Uuid::new_v4();

        let (first_save, second_save) = tokio::join!(
            EventDeliverySettingsService::save_profile(
                &ctx,
                EventDeliveryProfile::Outbox,
                first_actor,
            ),
            EventDeliverySettingsService::save_profile(
                &ctx,
                EventDeliveryProfile::Outbox,
                second_actor,
            ),
        );
        first_save.expect("first save");
        second_save.expect("second save");
        let first = Entity::find_by_id(SINGLETON_ID)
            .one(ctx.db())
            .await
            .expect("read")
            .expect("singleton");
        assert!(
            matches!(first.updated_by, Some(actor) if actor == first_actor || actor == second_actor)
        );

        EventDeliverySettingsService::save_profile(&ctx, EventDeliveryProfile::Outbox, final_actor)
            .await
            .expect("final save");
        let current = Entity::find_by_id(SINGLETON_ID)
            .one(ctx.db())
            .await
            .expect("read")
            .expect("singleton");

        assert_eq!(current.created_at, first.created_at);
        assert_eq!(current.updated_by, Some(final_actor));
        assert_eq!(current.profile, EventDeliveryProfile::Outbox.as_str());
    }

    #[test]
    fn legacy_profile_is_only_recognized_from_persisted_state() {
        assert_eq!(
            parse_persisted_profile("outbox_iggy").unwrap(),
            EventDeliveryProfile::OutboxIggy,
        );
        assert_eq!(EventDeliveryProfile::parse("outbox_iggy"), None);
    }

    #[test]
    fn active_profile_comes_from_published_runtime_not_bootstrap_default() {
        let mut settings = RustokSettings::default();
        settings.events.delivery_profile = EventDeliveryProfile::Outbox;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        assert_eq!(
            EventDeliverySettingsService::active_profile(&ctx),
            EventDeliveryProfile::Outbox
        );

        ctx.shared_insert(Arc::new(EventRuntime {
            delivery_profile: EventDeliveryProfile::OutboxIggy,
            iggy_mode: None,
            transport: std::sync::Arc::new(rustok_outbox::OutboxTransport::new(ctx.db_clone())),
            listener_bus: MemoryTransport::with_capacity(8).event_bus(),
            relay_config: None,
            outbox_retention: None,
            owner_receipt_retention: None,
            channel_capacity: 8,
            relay_fallback_active: false,
        }));
        assert_eq!(
            EventDeliverySettingsService::active_profile(&ctx),
            EventDeliveryProfile::OutboxIggy,
        );
    }
}
