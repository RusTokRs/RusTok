use rustok_events_module::{ProfileChange, desired_profile};
use uuid::Uuid;

use crate::common::settings::EventDeliveryProfile;
use crate::services::event_transport_factory::outbox_relay_admission;
use crate::services::server_runtime_context::ServerRuntimeContext;

pub use rustok_events_module::{EventDeliveryConfiguration, EventDeliverySettingsError};

pub struct EventDeliverySettingsService;

impl EventDeliverySettingsService {
    pub async fn configuration(
        ctx: &ServerRuntimeContext,
    ) -> Result<EventDeliveryConfiguration, EventDeliverySettingsError> {
        rustok_events_module::delivery_configuration(
            &crate::services::iggy_connector_settings_service::context(ctx),
            ctx.settings().events.delivery_profile,
            ctx.settings().events.iggy_journal.as_ref(),
        )
        .await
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
        rustok_events_module::save_profile(
            &crate::services::iggy_connector_settings_service::context(ctx),
            ProfileChange {
                default_profile: ctx.settings().events.delivery_profile,
                active_profile: Self::active_profile(ctx),
                profile,
                actor_id,
            },
            &outbox_relay_admission(ctx.settings()),
            ctx.settings().events.iggy_journal.as_ref(),
            |journal| {
                required_event_consumer_groups(ctx, journal, false).map_err(|error| {
                    tracing::warn!(%error, "Historical event subscription inventory refused");
                    EventDeliverySettingsError::ReverseCutoverRequired
                })
            },
        )
        .await
    }
}

/// The installed native registry declares local subscription requirements;
/// external groups remain deployment configuration. Events owns composition.
pub(crate) fn required_event_consumer_groups(
    ctx: &ServerRuntimeContext,
    settings: &rustok_events_module::IggyJournalSettings,
    require_installed_owners: bool,
) -> crate::error::Result<std::collections::BTreeMap<String, Vec<String>>> {
    let registry = ctx
        .shared_get::<rustok_core::ModuleRegistry>()
        .ok_or_else(|| {
            crate::error::Error::Message(
                "module registry is unavailable for event subscription inventory".into(),
            )
        })?;
    let selection = super::event_transport_factory::event_module_selection(ctx);
    rustok_events_module::compose_required_consumer_groups(
        &registry,
        require_installed_owners.then_some(&selection),
        &settings.required_consumer_groups,
    )
    .map_err(crate::error::Error::from)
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
