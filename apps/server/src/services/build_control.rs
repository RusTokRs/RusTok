use std::sync::Arc;

use crate::services::server_runtime_context::ServerRuntimeContext;
use async_trait::async_trait;
use sea_orm::DatabaseConnection;
use rustok_api::PlatformBuildSnapshot;
use rustok_build::{BuildControl, BuildService, SharedBuildControl, build_snapshot};

#[derive(Clone)]
pub struct ServerBuildControl {
    db: DatabaseConnection,
}

impl ServerBuildControl {
    pub fn new(runtime: ServerRuntimeContext) -> Self {
        // This adapter is stored in the runtime itself. Retain only the
        // database dependency, not a strong reference back to its registry.
        Self {
            db: runtime.db_clone(),
        }
    }

    pub fn shared(runtime: ServerRuntimeContext) -> SharedBuildControl {
        SharedBuildControl(Arc::new(Self::new(runtime)))
    }

    fn read_service(&self) -> BuildService {
        BuildService::new(self.db.clone())
    }
}

#[async_trait]
impl BuildControl for ServerBuildControl {
    async fn active_build(&self) -> anyhow::Result<Option<PlatformBuildSnapshot>> {
        Ok(self
            .read_service()
            .active_build()
            .await?
            .as_ref()
            .map(build_snapshot))
    }

    async fn list_builds_page(
        &self,
        limit: u64,
        offset: u64,
    ) -> anyhow::Result<Vec<PlatformBuildSnapshot>> {
        Ok(self
            .read_service()
            .list_builds_page(limit, offset)
            .await?
            .iter()
            .map(build_snapshot)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_build_control_does_not_keep_runtime_registry_alive() {
        let runtime = ServerRuntimeContext::new(
            DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let marker = Arc::new(());
        let weak = Arc::downgrade(&marker);
        runtime.shared_insert(marker);
        runtime.shared_insert(ServerBuildControl::shared(runtime.clone()));

        drop(runtime);
        assert!(weak.upgrade().is_none());
    }
}
