//! Profiles' native transaction participant and published Taxonomy reader.
//! The writer is deliberately not an RPC or a portable owner contract. It
//! shares the Profiles transaction until an equivalent consistency design exists.

use async_trait::async_trait;
use rustok_api::PortError;
use rustok_api::StorageScope;
use rustok_taxonomy_ports::TaxonomyAttachedTagNamesReadPort;
use sea_orm::DatabaseTransaction;
use std::sync::Arc;
use uuid::Uuid;

#[async_trait]
pub trait ProfileTagWritePort: Send + Sync {
    /// Resolve or create canonical tags, returning distinct IDs in first
    /// occurrence order (aliases may coalesce). The caller owns the transaction;
    /// the adapter must not commit it or open another one.
    async fn ensure_profile_tags_in_tx(
        &self,
        txn: &DatabaseTransaction,
        scope: StorageScope,
        locale: &str,
        labels: &[String],
    ) -> Result<Vec<Uuid>, PortError>;
}

#[derive(Clone)]
pub struct ProfileTaxonomyRuntime {
    read: Arc<dyn TaxonomyAttachedTagNamesReadPort>,
    write: Arc<dyn ProfileTagWritePort>,
}

impl ProfileTaxonomyRuntime {
    pub fn new(
        read: Arc<dyn TaxonomyAttachedTagNamesReadPort>,
        write: Arc<dyn ProfileTagWritePort>,
    ) -> Self {
        Self { read, write }
    }
    pub fn read_port(&self) -> &dyn TaxonomyAttachedTagNamesReadPort {
        self.read.as_ref()
    }
    pub fn write_port(&self) -> &dyn ProfileTagWritePort {
        self.write.as_ref()
    }
}

impl std::fmt::Debug for ProfileTaxonomyRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileTaxonomyRuntime")
            .finish_non_exhaustive()
    }
}
