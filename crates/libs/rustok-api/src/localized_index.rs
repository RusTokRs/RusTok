//! Native owner projection contract for exact localized records.

use std::num::NonZeroU64;
#[cfg(feature = "runtime")]
use std::sync::Arc;

use async_trait::async_trait;
#[cfg(feature = "runtime")]
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::PortError;

pub const MAX_LOCALIZED_INDEX_SCAN: usize = 1_000;
pub const MAX_LOCALIZED_INDEX_LOAD: usize = 256;

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalizedIndexKey {
    pub id: Uuid,
    pub locale: String,
}

pub struct LocalizedIndexRow {
    pub tenant_id: Uuid,
    pub key: LocalizedIndexKey,
    pub revision: NonZeroU64,
    /// A published title, or a tombstone at this owner's current revision.
    pub published_title: Option<String>,
}

pub struct LocalizedIndexPage {
    pub rows: Vec<LocalizedIndexRow>,
    pub next: Option<LocalizedIndexKey>,
}

/// Internal replay and point reads. The host supplies the trusted tenant.
/// Rows retain exact locale identities and never synthesize missing copies.
#[async_trait]
pub trait LocalizedIndexReader: Send + Sync {
    /// Load every exact copy of a single record from one owner snapshot.
    /// Refresh requires at least one copy, all at the same revision.
    async fn load_record(
        &self,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Vec<LocalizedIndexRow>, PortError>;

    /// Scan exact copies in the owner's record and locale order using an exclusive cursor.
    async fn scan(
        &self,
        tenant_id: Uuid,
        locale: Option<String>,
        after: Option<LocalizedIndexKey>,
        limit: usize,
    ) -> Result<LocalizedIndexPage, PortError>;

    /// Load only the requested exact keys. Absent locale copies are omitted.
    async fn load(
        &self,
        tenant_id: Uuid,
        keys: Vec<LocalizedIndexKey>,
    ) -> Result<Vec<LocalizedIndexRow>, PortError>;
}

#[cfg(feature = "runtime")]
#[derive(Clone)]
pub struct LocalizedIndexSource {
    pub module_slug: &'static str,
    pub entity_type: &'static str,
    pub binding: LocalizedIndexBinding,
}

#[cfg(feature = "runtime")]
#[derive(Clone)]
pub enum LocalizedIndexBinding {
    Embedded {
        build: fn(DatabaseConnection) -> Arc<dyn LocalizedIndexReader>,
        /// Admission in the same database snapshot as the public query.
        publication: Option<LocalizedIndexPublication>,
    },
    /// The owner supplies replay data through its port. Public admission is separate.
    Remote(Arc<dyn LocalizedIndexReader>),
}

#[cfg(feature = "runtime")]
#[derive(Clone, Copy)]
pub struct LocalizedIndexPublication {
    pub discovery_key: &'static str,
    /// Owner SQL verifying the exact locale and revision at this snapshot.
    pub postgres_freshness: &'static str,
}

#[cfg(feature = "runtime")]
#[derive(Default)]
pub struct LocalizedIndexSources(Vec<LocalizedIndexSource>);

#[cfg(feature = "runtime")]
impl LocalizedIndexSources {
    pub fn register(&mut self, source: LocalizedIndexSource) {
        self.0.push(source);
    }

    pub fn sources(&self) -> &[LocalizedIndexSource] {
        &self.0
    }
}
