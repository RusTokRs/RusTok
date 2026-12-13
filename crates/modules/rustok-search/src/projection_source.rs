//! Embedded source adapter and the Search-owned projection data it consumes.

pub use rustok_core::search_projection::{
    SOURCE_REINDEX_TARGET_PREFIX, SearchProjectionSource, SearchProjectionSourceFactory,
    SearchProjectionSourceRegistry, register_search_projection_source,
    search_projection_source_registry_from_extensions,
};
pub use rustok_search_ports::{
    MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY, MAX_SEARCH_PROJECTION_PAGE_SIZE,
    SearchProjectionDocument, SearchProjectionPage, SearchProjectionRefreshScope,
};
