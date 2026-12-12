use std::sync::Arc;

use async_graphql::Context;
use rustok_api::{SharedStaticModuleSettingsReader, graphql::GraphqlRuntimeInputs};
use rustok_channel_ports::ChannelPublicModuleReadPort;
use rustok_comments::CommentsThreadPort;
use rustok_profiles_ports::ProfileSummaryReader;
use sea_orm::DatabaseConnection;

use crate::ports::taxonomy::{
    BlogCategoryDeleteCleanupPort, BlogTaxonomyPort, NoopBlogTaxonomyPort,
};
use crate::{
    BlogChannelAvailability, BlogWidgetService, CategoryService, CommentService, PostService,
    PreviewTokenService, PublicCommentsSnapshotStore, TagService,
};

/// Manifest-attached Blog GraphQL runtime capabilities.
///
/// A host may publish transport-neutral Comments, public snapshot, and optional
/// profile-presentation capabilities through `HostRuntimeContext`. Missing owner
/// capabilities are represented as unavailable integrations; Blog never constructs
/// local provider fallbacks and keeps optional enrichment degraded rather than
/// changing the primary post read contract.
#[derive(Clone, Default)]
pub struct BlogGraphqlRuntimeData {
    comments_thread_port: Option<Arc<dyn CommentsThreadPort>>,
    settings_reader: Option<SharedStaticModuleSettingsReader>,
    public_comments_snapshot_store: Option<Arc<dyn PublicCommentsSnapshotStore>>,
    profile_summary_reader: Option<Arc<dyn ProfileSummaryReader>>,
    category_delete_cleanup: Option<Arc<dyn BlogCategoryDeleteCleanupPort>>,
    taxonomy_port: Option<Arc<dyn BlogTaxonomyPort>>,
    channel_availability: BlogChannelAvailability,
}

/// Error returned when initializing Blog GraphQL runtime data fails.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct BlogGraphqlRuntimeError(pub String);

impl From<&str> for BlogGraphqlRuntimeError {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl From<String> for BlogGraphqlRuntimeError {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl From<BlogGraphqlRuntimeError> for String {
    fn from(e: BlogGraphqlRuntimeError) -> Self {
        e.0
    }
}

pub fn attach_schema_data(
    inputs: &GraphqlRuntimeInputs,
) -> Result<BlogGraphqlRuntimeData, BlogGraphqlRuntimeError> {
    Ok(BlogGraphqlRuntimeData {
        comments_thread_port: inputs.shared_get::<Arc<dyn CommentsThreadPort>>(),
        settings_reader: inputs.shared_get::<SharedStaticModuleSettingsReader>(),
        public_comments_snapshot_store: inputs.shared_get::<Arc<dyn PublicCommentsSnapshotStore>>(),
        profile_summary_reader: inputs.shared_get::<Arc<dyn ProfileSummaryReader>>(),
        category_delete_cleanup: inputs.shared_get::<Arc<dyn BlogCategoryDeleteCleanupPort>>(),
        taxonomy_port: inputs.shared_get::<Arc<dyn BlogTaxonomyPort>>(),
        channel_availability: BlogChannelAvailability::new(
            inputs.shared_get::<Arc<dyn ChannelPublicModuleReadPort>>(),
        ),
    })
}

impl BlogGraphqlRuntimeData {
    pub(super) fn channel_availability(&self) -> &BlogChannelAvailability {
        &self.channel_availability
    }

    /// Blog runtime capabilities the host attached to this schema.
    ///
    /// Post, tag and category resolvers build their services through this value, so the
    /// Taxonomy port a host publishes reaches GraphQL the same way it reaches the HTTP
    /// controllers. A schema built without the manifest factory gets the unattached value;
    /// its services keep the port they are constructed with by `new`.
    pub(crate) fn attached(ctx: &Context<'_>) -> Self {
        ctx.data_opt::<Self>().cloned().unwrap_or_default()
    }

    pub(crate) fn comment_service(&self, db: DatabaseConnection) -> CommentService {
        CommentService::from_runtime_capabilities(
            db,
            self.comments_thread_port.clone(),
            self.settings_reader.clone(),
        )
        .with_channel_availability(self.channel_availability.clone())
    }

    pub(crate) fn category_service(
        &self,
        db: DatabaseConnection,
        event_bus: rustok_core::events::TransactionalEventBus,
    ) -> CategoryService {
        let mut service = CategoryService::new(db, event_bus);
        if let Some(cleanup) = self.category_delete_cleanup.clone() {
            service = service.with_category_delete_cleanup(cleanup);
        }
        if let Some(taxonomy) = self.taxonomy_port.clone() {
            service = service.with_taxonomy_port(taxonomy);
        }
        service
    }

    pub(crate) fn post_service(
        &self,
        db: DatabaseConnection,
        event_bus: rustok_core::events::TransactionalEventBus,
    ) -> PostService {
        let mut service = PostService::new(db, event_bus)
            .with_channel_availability(self.channel_availability.clone());
        if let Some(taxonomy) = self.taxonomy_port.clone() {
            service = service.with_taxonomy_port(taxonomy);
        }
        service
    }

    pub(crate) fn tag_service(
        &self,
        db: DatabaseConnection,
        events: rustok_core::events::TransactionalEventBus,
    ) -> TagService {
        let mut service = TagService::new(db, events);
        if let Some(taxonomy) = self.taxonomy_port.clone() {
            service = service.with_taxonomy_port(taxonomy);
        }
        service
    }

    pub(crate) fn widget_service(
        &self,
        db: DatabaseConnection,
        event_bus: rustok_core::events::TransactionalEventBus,
    ) -> BlogWidgetService {
        BlogWidgetService::new(db, event_bus).with_taxonomy_port(self.taxonomy_port())
    }

    pub(crate) fn preview_token_service(
        &self,
        db: DatabaseConnection,
        event_bus: rustok_core::events::TransactionalEventBus,
    ) -> PreviewTokenService {
        PreviewTokenService::new(db, event_bus).with_taxonomy_port(self.taxonomy_port())
    }

    fn taxonomy_port(&self) -> Arc<dyn BlogTaxonomyPort> {
        self.taxonomy_port
            .clone()
            .unwrap_or_else(|| Arc::new(NoopBlogTaxonomyPort))
    }
    pub(crate) fn public_comments_snapshot_store(
        &self,
    ) -> Option<&Arc<dyn PublicCommentsSnapshotStore>> {
        self.public_comments_snapshot_store.as_ref()
    }

    pub(crate) fn profile_summary_reader(&self) -> Option<&Arc<dyn ProfileSummaryReader>> {
        self.profile_summary_reader.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphql_runtime_data_exposes_comments_port_selection() {
        let factory: fn(
            &GraphqlRuntimeInputs,
        ) -> Result<BlogGraphqlRuntimeData, BlogGraphqlRuntimeError> = attach_schema_data;
        let selector: fn(&BlogGraphqlRuntimeData, DatabaseConnection) -> CommentService =
            BlogGraphqlRuntimeData::comment_service;
        let snapshot_selector: fn(
            &BlogGraphqlRuntimeData,
        ) -> Option<&Arc<dyn PublicCommentsSnapshotStore>> =
            BlogGraphqlRuntimeData::public_comments_snapshot_store;
        let profile_selector: fn(
            &BlogGraphqlRuntimeData,
        ) -> Option<&Arc<dyn ProfileSummaryReader>> =
            BlogGraphqlRuntimeData::profile_summary_reader;
        let _ = (factory, selector, snapshot_selector, profile_selector);
    }
}
