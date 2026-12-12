use std::sync::Arc;

use async_trait::async_trait;
use rustok_cache_ports::CacheBackend;
use sea_orm::DatabaseConnection;

use crate::Result;
use crate::events::EventTransport;

#[async_trait]
pub trait SearchBackend: Send + Sync {
    async fn health(&self) -> Result<()>;
}

pub struct AppContext {
    pub db: Arc<DatabaseConnection>,
    pub events: Arc<dyn EventTransport>,
    pub cache: Arc<dyn CacheBackend>,
    pub search: Arc<dyn SearchBackend>,
}

impl AppContext {
    pub async fn new(
        db: DatabaseConnection,
        events: Arc<dyn EventTransport>,
        cache: Arc<dyn CacheBackend>,
        search: Arc<dyn SearchBackend>,
    ) -> Result<Self> {
        let db = Arc::new(db);

        Ok(Self {
            db,
            events,
            cache,
            search,
        })
    }
}
