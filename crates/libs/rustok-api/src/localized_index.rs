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
    /// Owner timestamps used by the ranked Search projection.
    pub publication_times: Option<LocalizedPublicationTimes>,
}

#[derive(Clone, Copy)]
pub struct LocalizedPublicationTimes {
    pub published_micros: i64,
    pub created_micros: i64,
    pub updated_micros: i64,
}

pub struct LocalizedIndexPage {
    pub rows: Vec<LocalizedIndexRow>,
    pub next: Option<LocalizedIndexKey>,
}

/// Internal replay and point reads. The host supplies the trusted tenant.
/// Rows retain exact locale identities and never synthesize missing copies.
#[async_trait]
pub trait LocalizedIndexReader: Send + Sync {
    /// Read the live published revision of one exact locale. Providers can
    /// override the default full read with a metadata-only probe.
    async fn published_revision(
        &self,
        tenant_id: Uuid,
        key: LocalizedIndexKey,
    ) -> Result<Option<NonZeroU64>, PortError> {
        let mut rows = self.load(tenant_id, vec![key.clone()]).await?;
        let Some(row) = rows.pop() else {
            return Ok(None);
        };
        if !rows.is_empty() || row.tenant_id != tenant_id || row.key != key {
            return Err(PortError::invariant_violation(
                "localized_index.invalid_revision_scope",
                "Invalid exact publication response",
            ));
        }
        Ok(row.published_title.map(|_| row.revision))
    }

    /// Load every exact copy of a single record from one owner snapshot.
    /// Refresh requires at least one copy, all at the same revision.
    /// Return tombstones for withdrawn copies that were previously indexed;
    /// other copies in the same snapshot may still be published.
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
    Remote {
        reader: Arc<dyn LocalizedIndexReader>,
        /// Explicit public discovery setting owned by the host control plane.
        discovery_key: &'static str,
        /// Public route from the owner manifest, when a storefront is mounted.
        storefront_route: Option<&'static str>,
        /// Enable the host's bounded revision-keyed public detail cache.
        public_cache: bool,
    },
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

/// Trusted scope supplied by the host after tenant, channel and locale resolution.
#[cfg(feature = "runtime")]
pub struct LocalizedIndexPublicScope {
    pub tenant_id: Uuid,
    pub channel_id: Uuid,
    pub channel_slug: Option<String>,
    pub locale: String,
    pub correlation_id: String,
}

#[cfg(feature = "runtime")]
pub struct LocalizedIndexPublicRecord {
    pub id: Uuid,
    pub title: String,
}

#[cfg(feature = "runtime")]
#[derive(Default)]
pub struct LocalizedIndexPublicPage {
    pub items: Vec<LocalizedIndexPublicRecord>,
    /// Resume even if the current scan window contained only stale candidates.
    pub next_cursor: Option<String>,
}

#[cfg(feature = "runtime")]
pub struct LocalizedPublicSearch<'a> {
    pub term: &'a str,
    pub first: u32,
    pub page: Option<u32>,
    pub transport: LocalizedSearchTransport,
}

#[cfg(feature = "runtime")]
#[derive(Clone, Copy)]
pub enum LocalizedSearchTransport {
    Graphql,
    NativeServer,
}

/// Host-side public read binding. Generic Index queries retain their own admission policy.
#[cfg(feature = "runtime")]
#[async_trait]
pub trait LocalizedIndexPublicReader: Send + Sync {
    async fn list(
        &self,
        host: &crate::HostRuntimeContext,
        scope: &LocalizedIndexPublicScope,
        first: u32,
        after: Option<&str>,
    ) -> Result<LocalizedIndexPublicPage, PortError>;

    async fn get(
        &self,
        host: &crate::HostRuntimeContext,
        scope: &LocalizedIndexPublicScope,
        id: Uuid,
    ) -> Result<Option<LocalizedIndexPublicRecord>, PortError>;

    async fn search(
        &self,
        host: &crate::HostRuntimeContext,
        scope: &LocalizedIndexPublicScope,
        query: LocalizedPublicSearch<'_>,
    ) -> Result<(LocalizedIndexPublicPage, bool), PortError>;
}

#[cfg(feature = "runtime")]
#[derive(Clone, Default)]
pub struct LocalizedIndexPublicReaders(
    std::collections::BTreeMap<&'static str, Arc<dyn LocalizedIndexPublicReader>>,
);

#[cfg(feature = "runtime")]
impl LocalizedIndexPublicReaders {
    pub fn register(
        &mut self,
        slug: &'static str,
        reader: Arc<dyn LocalizedIndexPublicReader>,
    ) -> Result<(), PortError> {
        use std::collections::btree_map::Entry;
        let Entry::Vacant(entry) = self.0.entry(slug) else {
            return Err(PortError::conflict(
                "localized_index.public_reader_exists",
                "A public localized reader is already registered",
            ));
        };
        entry.insert(reader);
        Ok(())
    }

    pub fn get(&self, slug: &str) -> Option<&dyn LocalizedIndexPublicReader> {
        self.0.get(slug).map(Arc::as_ref)
    }
}
