use std::sync::Arc;

use rustok_events_module::{ProfileChange, desired_profile};
use rustok_iggy::postgres_journal::{JournalRetirement, PostgresJournalTransport};
use uuid::Uuid;

use crate::common::settings::EventDeliveryProfile;
use crate::services::event_transport_factory::{
    EventRuntime, IGGY_CONNECTOR_NOT_INSTALLED, iggy_connector_installed, outbox_relay_config,
};
use crate::services::server_runtime_context::ServerRuntimeContext;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventDeliveryConfiguration {
    pub active_profile: EventDeliveryProfile,
    pub desired_profile: EventDeliveryProfile,
    pub iggy_configured: bool,
    pub iggy_journal_ready: bool,
}

pub use rustok_events_module::EventDeliverySettingsError;

pub struct EventDeliverySettingsService;

impl EventDeliverySettingsService {
    pub async fn configuration(
        ctx: &ServerRuntimeContext,
    ) -> Result<EventDeliveryConfiguration, EventDeliverySettingsError> {
        let active_profile = Self::active_profile(ctx);
        let desired_profile = Self::desired_profile(ctx).await?;
        let iggy_installed = iggy_connector_installed(ctx);
        Ok(EventDeliveryConfiguration {
            active_profile,
            desired_profile,
            iggy_journal_ready: iggy_installed && verify_iggy_journal(ctx).await.is_ok(),
            iggy_configured: iggy_installed &&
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
        desired_profile(ctx.db(), ctx.settings().events.delivery_profile).await
    }

    pub async fn save_profile(
        ctx: &ServerRuntimeContext,
        profile: EventDeliveryProfile,
        actor_id: Uuid,
    ) -> Result<(), EventDeliverySettingsError> {
        if profile.requires_iggy() && !iggy_connector_installed(ctx) {
            return Err(EventDeliverySettingsError::IggyNotConfigured(
                IGGY_CONNECTOR_NOT_INSTALLED.into(),
            ));
        }
        rustok_events_module::save_profile(
            ctx.db(),
            ProfileChange {
                default_profile: ctx.settings().events.delivery_profile,
                active_profile: Self::active_profile(ctx),
                profile,
                actor_id,
            },
            &outbox_relay_config(ctx.settings()),
            async {
                verify_iggy_journal(ctx).await.map_err(|error| {
                    tracing::warn!(%error, "Iggy profile requires an initialized PostgreSQL checkpoint");
                    EventDeliverySettingsError::JournalUnavailable
                })?;
                if let Some(reason) =
                    crate::services::iggy_connector_settings_service::IggyConnectorSettingsService::readiness_error(ctx)
                        .await
                {
                    return Err(EventDeliverySettingsError::IggyNotConfigured(reason));
                }
                Ok(())
            },
            async { prepare_outbox_return(ctx).await.map_err(reverse_error) },
        )
        .await
    }
}

fn reverse_error(error: impl std::fmt::Display) -> EventDeliverySettingsError {
    tracing::warn!(%error, "Iggy journal reverse cutover refused");
    EventDeliverySettingsError::ReverseCutoverRequired
}

async fn prepare_outbox_return(
    ctx: &ServerRuntimeContext,
) -> crate::error::Result<(PostgresJournalTransport, JournalRetirement)> {
    let settings = ctx.settings().events.iggy_journal.as_ref().ok_or_else(|| {
        crate::error::Error::BadRequest("Iggy journal settings are missing".into())
    })?;
    let runtime = ctx.shared_get::<Arc<EventRuntime>>().ok_or_else(|| {
        crate::error::Error::BadRequest("Run the reverse cutover on an active Iggy host".into())
    })?;
    let groups = required_iggy_consumer_groups(settings, None)?;
    Ok(runtime
        .prepare_iggy_retirement(ctx.db(), settings, groups)
        .await?)
}

/// Use one host group inventory for initial admission and retirement. External
/// workers (including independent Module Build) are declared in settings.
/// During route admission, require owners for explicitly enabled local workers.
/// Retirement must still account for historical obligations after removal.
pub(crate) fn required_iggy_consumer_groups(
    settings: &rustok_events_module::IggyJournalSettings,
    #[allow(unused_variables, reason = "Local consumers are feature-gated")]
    owner_admission: Option<&ServerRuntimeContext>,
) -> crate::error::Result<std::collections::BTreeMap<String, Vec<String>>> {
    let mut groups = settings.required_consumer_groups.clone();
    #[cfg(feature = "mod-product")]
    {
        use crate::services::product_index_refresh_worker as product;
        if product::product_index_refresh_consumer_enabled()? {
            if let Some(ctx) = owner_admission {
                ctx.require_worker_owner("product", "Product Index refresh consumer")?;
            }
            groups
                .entry(product::PRODUCT_INDEX_REFRESH_TOPIC.into())
                .or_default()
                .push(product::PRODUCT_INDEX_REFRESH_CONSUMER_GROUP.into());
        }
    }
    #[cfg(feature = "mod-forum")]
    if crate::services::forum_search_inbox_worker::forum_search_contract_consumer_enabled()? {
        if let Some(ctx) = owner_admission {
            ctx.require_worker_owner("forum", "Forum Search contract consumer")?;
        }
        groups
            .entry(rustok_search::FORUM_SEARCH_CONTRACT_TOPIC.into())
            .or_default()
            .push(rustok_search::FORUM_SEARCH_CONTRACT_CONSUMER_GROUP.into());
    }
    #[cfg(feature = "mod-social_graph")]
    if crate::services::social_graph_index_worker::social_graph_index_consumer_enabled()? {
        if let Some(ctx) = owner_admission {
            ctx.require_worker_owner("social_graph", "Social Graph Index consumer")?;
        }
        use rustok_social_graph::index_consumer::{
            SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, SOCIAL_GRAPH_INDEX_TOPIC,
        };
        groups
            .entry(SOCIAL_GRAPH_INDEX_TOPIC.into())
            .or_default()
            .push(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.into());
    }
    // Enabled owners may also have been explicitly declared by deployment.
    // Normalize the union, not the broker's observed inventory.
    for groups in groups.values_mut() {
        groups.sort();
        groups.dedup();
    }
    Ok(groups)
}

async fn verify_iggy_journal(ctx: &ServerRuntimeContext) -> crate::error::Result<()> {
    let journal = ctx.settings().events.iggy_journal.as_ref().ok_or_else(|| {
        crate::error::Error::BadRequest("PostgreSQL event journal configuration is missing".into())
    })?;
    Ok(rustok_events_module::verify_iggy_journal(ctx.db(), journal).await?)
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
    use crate::models::_entities::event_delivery_settings::Entity;
    use crate::services::event_transport_factory::EventRuntime;
    use rustok_core::events::MemoryTransport;
    use sea_orm::EntityTrait;
    use std::sync::Arc;

    const SINGLETON_ID: i32 = 1;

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
            EventDeliveryProfile::parse_persisted("outbox_iggy").unwrap(),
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
            iggy_consumer_runtime: None,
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
