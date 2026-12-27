use async_trait::async_trait;
use rustok_api::Permission;
use rustok_core::module::{HealthStatus, ModuleKind};
use rustok_core::{MigrationSource, ModuleRuntimeExtensions, RusToKModule};
use rustok_moderation_embedded::register_moderation_subject_adapter_factory;
use rustok_notifications_embedded::register_notification_source_provider_factory;
use rustok_reactions_embedded::register_reaction_subject_provider_factory;
use rustok_search_embedded::register_search_projection_source;
use rustok_seo_targets::register_seo_target_provider;
use sea_orm_migration::MigrationTrait;

use crate::{
    ForumSearchProjectionSourceFactory, migrations, moderation_subject, notification_source,
    reaction_subject, seo_audience_targets,
};

/// Core forum module descriptor for RusToK.
pub struct ForumModule;

pub const FORUM_SEARCH_CONTRACT_CONSUMER_ENABLED_ENV: &str =
    "RUSTOK_FORUM_SEARCH_CONTRACT_CONSUMER_ENABLED";
pub const FORUM_SEARCH_CONTRACT_CONSUMER: rustok_events::PersistentEventConsumerDeclaration =
    rustok_events::PersistentEventConsumerDeclaration {
        worker: "Forum Search contract consumer",
        topic: rustok_events::FORUM_SEARCH_CONTRACT_TOPIC,
        group: rustok_events::FORUM_SEARCH_CONTRACT_CONSUMER_GROUP,
        enable: rustok_events::ConsumerEnableFlag::DefaultOff {
            name: FORUM_SEARCH_CONTRACT_CONSUMER_ENABLED_ENV,
            extended_boolean: false,
        },
    };

#[async_trait]
impl RusToKModule for ForumModule {
    fn slug(&self) -> &'static str {
        "forum"
    }

    fn name(&self) -> &'static str {
        "Forum"
    }

    fn description(&self) -> &'static str {
        "Forum categories, topics, replies, and moderation workflows"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Optional
    }

    async fn health(&self) -> HealthStatus {
        HealthStatus::Healthy
    }

    fn dependencies(&self) -> &[&'static str] {
        &["content", "events", "media", "taxonomy"]
    }

    fn permissions(&self) -> Vec<Permission> {
        vec![
            Permission::FORUM_CATEGORIES_CREATE,
            Permission::FORUM_CATEGORIES_READ,
            Permission::FORUM_CATEGORIES_UPDATE,
            Permission::FORUM_CATEGORIES_DELETE,
            Permission::FORUM_CATEGORIES_LIST,
            Permission::FORUM_CATEGORIES_MANAGE,
            Permission::FORUM_TOPICS_CREATE,
            Permission::FORUM_TOPICS_READ,
            Permission::FORUM_TOPICS_UPDATE,
            Permission::FORUM_TOPICS_DELETE,
            Permission::FORUM_TOPICS_LIST,
            Permission::FORUM_TOPICS_MODERATE,
            Permission::FORUM_TOPICS_MANAGE,
            Permission::FORUM_REPLIES_CREATE,
            Permission::FORUM_REPLIES_READ,
            Permission::FORUM_REPLIES_UPDATE,
            Permission::FORUM_REPLIES_DELETE,
            Permission::FORUM_REPLIES_LIST,
            Permission::FORUM_REPLIES_MODERATE,
            Permission::FORUM_REPLIES_MANAGE,
        ]
    }

    fn persistent_event_consumers(
        &self,
    ) -> &'static [rustok_events::PersistentEventConsumerDeclaration] {
        &[FORUM_SEARCH_CONTRACT_CONSUMER]
    }

    fn register_runtime_extensions(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        let owner = extensions.registering_module_slug().ok_or_else(|| {
            rustok_core::Error::Validation(
                "Flex donor registration requires a selected module".into(),
            )
        })?;
        extensions
            .get_or_insert_with(flex_ports::FlexDonorRegistry::default)
            .declare(flex_ports::FlexDonorDescriptor {
                owner,
                entity_type: "topic",
                resource: None,
                storage: flex_ports::FlexDonorStorage::OwnerValues,
                versioned: None,
            })
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;

        register_search_projection_source(extensions, ForumSearchProjectionSourceFactory).map_err(
            |error| {
                rustok_core::Error::Validation(format!(
                    "forum Search projection source registration failed: {error}"
                ))
            },
        )?;
        register_seo_target_provider(
            extensions,
            seo_audience_targets::ForumCategorySeoTargetProvider,
        )
        .map_err(|error| {
            rustok_core::Error::Validation(format!(
                "forum category SEO target registration failed: {error}"
            ))
        })?;
        register_seo_target_provider(
            extensions,
            seo_audience_targets::ForumTopicSeoTargetProvider,
        )
        .map_err(|error| {
            rustok_core::Error::Validation(format!(
                "forum topic SEO target registration failed: {error}"
            ))
        })?;
        register_reaction_subject_provider_factory(
            extensions,
            reaction_subject::ForumReactionSubjectProviderFactory,
        )
        .map_err(|error| {
            rustok_core::Error::Validation(format!(
                "forum reaction subject factory registration failed: {error}"
            ))
        })?;
        register_moderation_subject_adapter_factory(
            extensions,
            moderation_subject::ForumModerationSubjectAdapterFactory::topic(),
        )
        .map_err(|error| {
            rustok_core::Error::Validation(format!(
                "forum moderation topic adapter factory registration failed: {error}"
            ))
        })?;
        register_moderation_subject_adapter_factory(
            extensions,
            moderation_subject::ForumModerationSubjectAdapterFactory::reply(),
        )
        .map_err(|error| {
            rustok_core::Error::Validation(format!(
                "forum moderation reply adapter factory registration failed: {error}"
            ))
        })?;
        register_notification_source_provider_factory(
            extensions,
            notification_source::ForumNotificationSourceProviderFactory,
        )
        .map_err(|error| {
            rustok_core::Error::Validation(format!(
                "forum notification source factory registration failed: {error}"
            ))
        })?;
        Ok(())
    }
}

impl MigrationSource for ForumModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations::migrations()
    }

    fn migration_dependencies(&self) -> Vec<rustok_core::MigrationDependencyDescriptor> {
        migrations::migration_dependencies()
    }

    fn migration_safety_metadata(&self) -> Vec<rustok_core::migrations::MigrationSafetyMetadata> {
        migrations::ForumMigrationSource.migration_safety_metadata()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn forum_module_metadata() {
        let module = ForumModule;
        assert_eq!(module.slug(), "forum");
        assert_eq!(module.name(), "Forum");
        assert_eq!(module.kind(), ModuleKind::Optional);
        assert_eq!(module.health().await, HealthStatus::Healthy);
        assert_eq!(
            module.dependencies(),
            &["content", "events", "media", "taxonomy"]
        );
        assert!(!module.permissions().is_empty());
    }
}
