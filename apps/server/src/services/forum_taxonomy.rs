//! Select the native Forum -> Taxonomy provider for server composition.
use rustok_forum::{FORUM_MODULE_SLUG, ForumTaxonomyPort};
use sea_orm::DatabaseConnection;
use std::sync::Arc;

pub(crate) fn register(
    extensions: &mut rustok_core::ModuleRuntimeExtensions,
    registry: &rustok_core::ModuleRegistry,
    db: DatabaseConnection,
) {
    if registry.contains(FORUM_MODULE_SLUG) && registry.contains("taxonomy") {
        #[cfg(feature = "mod-media")]
        let port: Arc<dyn ForumTaxonomyPort> = if let Some(retained) =
            extensions.get::<rustok_distribution::TaxonomyCategoryMediaRuntime>()
        {
            rustok_distribution::in_process_retained_forum_taxonomy_port(db, retained.clone())
        } else {
            rustok_distribution::in_process_forum_taxonomy_port(db)
        };
        #[cfg(not(feature = "mod-media"))]
        let port: Arc<dyn ForumTaxonomyPort> =
            rustok_distribution::in_process_forum_taxonomy_port(db);
        extensions.insert(port);
    }
}

#[cfg(test)]
pub(crate) struct ServerForumTaxonomyPort;

#[cfg(test)]
impl ServerForumTaxonomyPort {
    pub(crate) fn shared(db: DatabaseConnection) -> Arc<dyn ForumTaxonomyPort> {
        rustok_distribution::in_process_forum_taxonomy_port(db)
    }
}

#[cfg(test)]
mod tests;
