//! Composition adapter for the co-located Profiles tag write and the
//! portable Taxonomy-owned vocabulary read. No owner table access here.

use async_trait::async_trait;
use rustok_api::PortError;
use rustok_profiles::{ProfileTagWritePort, ProfileTaxonomyRuntime};
use rustok_taxonomy::{EmbeddedTaxonomyOwnerPort, TaxonomyError, in_process_taxonomy_owner};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use std::sync::Arc;
use uuid::Uuid;

struct TaxonomyProfileTagWriter(Arc<dyn EmbeddedTaxonomyOwnerPort>);

#[async_trait]
impl ProfileTagWritePort for TaxonomyProfileTagWriter {
    async fn ensure_profile_tags_in_tx(
        &self,
        txn: &DatabaseTransaction,
        scope: rustok_api::StorageScope,
        locale: &str,
        labels: &[String],
    ) -> Result<Vec<Uuid>, PortError> {
        self.0
            .ensure_module_tags_in_tx(txn, scope.for_adapter(), "profiles", locale, labels)
            .await
            .map_err(|error| match error {
                TaxonomyError::Database(_) | TaxonomyError::Internal(_) => PortError::unavailable(
                    "taxonomy.attached_tags_unavailable",
                    "Taxonomy tags are temporarily unavailable",
                ),
                TaxonomyError::Forbidden(_) => PortError::forbidden(
                    "taxonomy.attached_tags_forbidden",
                    "Taxonomy tag write is denied",
                ),
                TaxonomyError::Conflict(_) => PortError::conflict(
                    "taxonomy.attached_tags_conflict",
                    "Taxonomy tag write conflicted",
                ),
                _ => PortError::validation(
                    "taxonomy.attached_tags_invalid",
                    "Taxonomy tag input is invalid",
                ),
            })
    }
}

pub fn in_process_profiles_taxonomy_runtime(db: DatabaseConnection) -> ProfileTaxonomyRuntime {
    let owner = in_process_taxonomy_owner(db, None);
    ProfileTaxonomyRuntime::new(owner.clone(), Arc::new(TaxonomyProfileTagWriter(owner)))
}

/// The CLI composition root owns this embedded fallback; explicit host selection wins.
pub fn attach_standalone_profiles_taxonomy(
    host: rustok_api::HostRuntimeContext,
) -> rustok_api::HostRuntimeContext {
    if host.shared_get::<ProfileTaxonomyRuntime>().is_some() {
        return host;
    }
    let provider = in_process_profiles_taxonomy_runtime(host.db_clone());
    host.with_shared_value(provider)
}
