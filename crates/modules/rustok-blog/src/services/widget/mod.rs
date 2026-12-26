mod contract;
mod queries;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use sea_orm::DatabaseConnection;

use crate::dto::{BlogWidgetCatalog, BlogWidgetInput, BlogWidgetPreview, BlogWidgetValidation};
use crate::error::BlogResult;
use crate::ports::taxonomy::{BlogTaxonomyPort, NoopBlogTaxonomyPort};

/// Owner of widget configuration and read-only preview. Fly owns the draft document.
pub struct BlogWidgetService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    taxonomy_port: Arc<dyn BlogTaxonomyPort>,
    channel_availability: crate::BlogChannelAvailability,
}

impl BlogWidgetService {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            db,
            event_bus,
            taxonomy_port: Arc::new(NoopBlogTaxonomyPort),
            channel_availability: crate::BlogChannelAvailability::default(),
        }
    }

    pub fn with_taxonomy_port(mut self, taxonomy_port: Arc<dyn BlogTaxonomyPort>) -> Self {
        self.taxonomy_port = taxonomy_port;
        self
    }

    pub fn with_channel_availability(
        mut self,
        availability: crate::BlogChannelAvailability,
    ) -> Self {
        self.channel_availability = availability;
        self
    }

    pub fn catalog() -> BlogWidgetCatalog {
        contract::catalog()
    }

    pub fn validate(input: BlogWidgetInput) -> BlogWidgetValidation {
        contract::validate(input)
    }

    /// Preview never authorizes from props or copies records into the Fly document.
    /// Each read retains the owner service's resource scope, locale and channel policy.
    pub async fn preview(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        locale: &str,
        fallback_locale: Option<&str>,
        channel_slug: Option<&str>,
        input: BlogWidgetInput,
    ) -> BlogResult<BlogWidgetPreview> {
        self.preview_owner(
            storage,
            security,
            locale,
            fallback_locale,
            channel_slug,
            input,
        )
        .await
    }
}
