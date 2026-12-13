use async_trait::async_trait;
use rustok_core::search_projection::{
    SearchProjectionDocument, SearchProjectionPage, SearchProjectionSource,
    SearchProjectionSourceFactory, register_search_projection_source,
};
use rustok_core::{MigrationSource, ModuleRuntimeExtensions, Result, RusToKModule};
use sea_orm::DatabaseConnection;
use sea_orm_migration::MigrationTrait;
use std::sync::Arc;
use uuid::Uuid;

pub const SLUG: &str = "third_party_classifieds";
pub struct Classifieds;

impl MigrationSource for Classifieds {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        Vec::new()
    }
}

impl RusToKModule for Classifieds {
    fn slug(&self) -> &'static str {
        SLUG
    }
    fn name(&self) -> &'static str {
        "Independent classified ads"
    }
    fn description(&self) -> &'static str {
        "Native Search contract probe"
    }
    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
    fn register_runtime_extensions(&self, extensions: &mut ModuleRuntimeExtensions) -> Result<()> {
        register_search_projection_source(extensions, Source)
    }
}

struct Source;

impl SearchProjectionSourceFactory for Source {
    fn source_module(&self) -> &'static str {
        SLUG
    }
    fn build(&self, _: DatabaseConnection) -> Arc<dyn SearchProjectionSource> {
        Arc::new(Self)
    }
}

#[async_trait]
impl SearchProjectionSource for Source {
    fn source_module(&self) -> &'static str {
        SLUG
    }
    fn reindex_entity_type(&self) -> Option<&'static str> {
        Some("classified_ad")
    }

    async fn list_public_documents(
        &self,
        _: Uuid,
        _: Option<String>,
        _: usize,
    ) -> Result<SearchProjectionPage> {
        Ok(SearchProjectionPage::default())
    }

    async fn load_public_entity(
        &self,
        _: Uuid,
        _: &str,
        _: Uuid,
    ) -> Result<Vec<SearchProjectionDocument>> {
        Ok(Vec::new())
    }
}
