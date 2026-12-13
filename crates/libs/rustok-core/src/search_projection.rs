use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{Error, ModuleRuntimeExtensions, Result};

pub const MAX_SEARCH_PROJECTION_PAGE_SIZE: usize = 100;
pub const MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY: usize = 32;

pub const SOURCE_REINDEX_TARGET_PREFIX: &str = "source:";

/// One document admitted by its source owner for Search-owned persistence.
///
/// Source modules own discovery and visibility. Search owns storage, indexing,
/// ranking and retrieval. A source publishes only content its owner permits
/// for discovery. The host still admits the source and applies request audience
/// policy when serving results.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchProjectionDocument {
    pub document_key: String,
    pub tenant_id: Uuid,
    pub document_id: Uuid,
    pub source_module: String,
    pub entity_type: String,
    pub locale: String,
    pub status: String,
    pub is_public: bool,
    pub title: String,
    pub subtitle: Option<String>,
    pub slug: Option<String>,
    pub handle: Option<String>,
    pub body: String,
    pub keywords_text: String,
    pub facets: Value,
    pub payload: Value,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SearchProjectionPage {
    pub documents: Vec<SearchProjectionDocument>,
    pub next_cursor: Option<String>,
}

/// How much of a source module a single-entity refresh has to replace.
///
/// The owner decides, because only the owner knows which documents depend on a
/// changed row: some entities are replaceable on their own, while an entity that
/// aggregates child documents has to replace that whole child scope. Search never
/// guesses this from an entity-type name.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SearchProjectionRefreshScope {
    /// Replace exactly the documents returned for this entity.
    #[default]
    Entity,
    /// Replace the whole tenant scope of the source module.
    Tenant,
}

/// Runtime source boundary used by the Search ingestion owner.
///
/// Cursors advance over bounded raw owner candidates, not only visible output,
/// so a page may be sparse or empty while still carrying `next_cursor`.
#[async_trait]
pub trait SearchProjectionSource: Send + Sync {
    fn source_module(&self) -> &'static str;

    /// Entity kind for namespaced owner reindex requests. Owners with specific
    /// legacy ingress keep using their existing handlers.
    fn reindex_entity_type(&self) -> Option<&'static str> {
        None
    }

    /// Reindex target whose public documents embed a global Taxonomy tag.
    fn tag_reindex_target(&self) -> Option<&'static str> {
        None
    }

    /// Read owner links in the transaction that holds the Taxonomy term lock, before
    /// deletion can cascade. Return IDs in ascending order strictly after the cursor.
    async fn list_tag_reindex_ids(
        &self,
        _transaction: &DatabaseTransaction,
        _tenant_id: Uuid,
        _term_id: Uuid,
        _after: Option<Uuid>,
        _limit: u64,
    ) -> Result<Vec<Uuid>> {
        Err(Error::Validation(
            "Source does not consume global Taxonomy tags".into(),
        ))
    }

    /// Return current child identities for a targeted refresh that includes dependent documents.
    async fn list_projection_child_ids(
        &self,
        _tenant_id: Uuid,
        _entity_type: &str,
        _entity_id: Uuid,
        _after: Option<Uuid>,
        _limit: u64,
    ) -> Result<Vec<Uuid>> {
        Err(Error::Validation(
            "Source has no projection child contract".into(),
        ))
    }

    fn localized_refresh_entity_type(&self) -> Option<&'static str> {
        None
    }

    async fn load_localized_refresh(
        &self,
        _tenant_id: Uuid,
        _entity_type: &str,
        _entity_id: Uuid,
        _minimum_revision: u64,
    ) -> Result<Vec<SearchProjectionDocument>> {
        Err(Error::Validation(
            "Source does not consume localized refresh events".into(),
        ))
    }

    /// Scope Search must replace when one entity of this source changes.
    ///
    /// The default replaces the changed entity; a source whose entities aggregate
    /// other documents widens it to the tenant scope.
    fn refresh_scope(&self, _entity_type: &str) -> SearchProjectionRefreshScope {
        SearchProjectionRefreshScope::Entity
    }

    async fn list_public_documents(
        &self,
        tenant_id: Uuid,
        after: Option<String>,
        limit: usize,
    ) -> Result<SearchProjectionPage>;

    async fn load_public_entity(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<Vec<SearchProjectionDocument>>;

    /// Use the locked Search transaction for embedded sources that support
    /// namespaced reindex requests, avoiding a second pooled connection.
    async fn list_public_documents_in_transaction(
        &self,
        _transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        after: Option<String>,
        limit: usize,
    ) -> Result<SearchProjectionPage> {
        self.list_public_documents(tenant_id, after, limit).await
    }

    async fn load_public_entity_in_transaction(
        &self,
        _transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<Vec<SearchProjectionDocument>> {
        self.load_public_entity(tenant_id, entity_type, entity_id)
            .await
    }
}

/// Ordered identity of one expected index entry, including non-public entries.
/// Ordering is UUID then locale bytes, matching PostgreSQL's C collation.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SearchConsistencyKey {
    pub document_id: Uuid,
    pub locale: String,
}

#[derive(Clone, Debug, sea_orm::FromQueryResult)]
pub struct SearchConsistencyEntry {
    pub document_id: Uuid,
    pub locale: String,
    pub source_module: String,
    pub status: String,
    pub title: String,
    pub updated_at: DateTime<Utc>,
}

impl SearchConsistencyEntry {
    pub fn key(&self) -> SearchConsistencyKey {
        SearchConsistencyKey {
            document_id: self.document_id,
            locale: self.locale.clone(),
        }
    }
}

/// Operator-only evidence, distinct from discovery. Private or draft rows
/// ordinarily indexed by the owner must participate in consistency checks.
/// The caller controls one shared read snapshot; adapters never open a
/// second connection or read Search-owned relations.
#[async_trait]
pub trait SearchConsistencyReadPort: Send + Sync {
    /// Return at most `limit` entries, strictly ordered and after `after`.
    /// An empty page is terminal.
    async fn page(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        after: Option<&SearchConsistencyKey>,
        limit: usize,
    ) -> Result<Vec<SearchConsistencyEntry>>;

    /// Distinct tenant IDs with source records. This preserves bootstrap
    /// metrics for records that have not obtained a translated document yet.
    async fn source_tenant_page(
        &self,
        _transaction: &DatabaseTransaction,
        _after: Option<Uuid>,
        _limit: usize,
    ) -> Result<Vec<Uuid>> {
        Err(Error::Internal("Search diagnostic source has no tenant inventory".into()))
    }
}

#[derive(Clone)]
pub struct ContentSearchConsistencyPort(pub Arc<dyn SearchConsistencyReadPort>);

#[derive(Clone)]
pub struct ProductSearchConsistencyPort(pub Arc<dyn SearchConsistencyReadPort>);

/// Module-published factory. Registration needs no database handle; Search
/// materializes the source later from the event-listener runtime database.
pub trait SearchProjectionSourceFactory: Send + Sync {
    fn source_module(&self) -> &'static str;

    fn build(&self, db: DatabaseConnection) -> Arc<dyn SearchProjectionSource>;

    /// Hosted sources can retrieve neutral owner ports at materialization time.
    /// The registry is registered before the host publishes all capabilities.
    fn build_with_extensions(
        &self,
        db: DatabaseConnection,
        _extensions: &ModuleRuntimeExtensions,
    ) -> Arc<dyn SearchProjectionSource> {
        self.build(db)
    }
}

#[derive(Clone, Default)]
pub struct SearchProjectionSourceRegistry {
    factories: BTreeMap<String, Arc<dyn SearchProjectionSourceFactory>>,
}

impl SearchProjectionSourceRegistry {
    pub fn register<F>(&mut self, factory: F) -> Result<()>
    where
        F: SearchProjectionSourceFactory + 'static,
    {
        let source_module = normalize_source_module(factory.source_module())?;
        if self.factories.contains_key(&source_module) {
            return Err(Error::Validation(format!(
                "Search projection source `{source_module}` is already registered"
            )));
        }
        self.factories.insert(source_module, Arc::new(factory));
        Ok(())
    }

    pub fn build(
        &self,
        source_module: &str,
        db: DatabaseConnection,
    ) -> Option<Arc<dyn SearchProjectionSource>> {
        let source_module = normalize_source_module(source_module).ok()?;
        self.factories
            .get(&source_module)
            .map(|factory| factory.build(db))
    }

    pub fn build_with_extensions(
        &self,
        source_module: &str,
        db: DatabaseConnection,
        extensions: &ModuleRuntimeExtensions,
    ) -> Option<Arc<dyn SearchProjectionSource>> {
        let source_module = normalize_source_module(source_module).ok()?;
        self.factories
            .get(&source_module)
            .map(|factory| factory.build_with_extensions(db, extensions))
    }

    pub fn source_modules(&self) -> Vec<String> {
        self.factories.keys().cloned().collect()
    }
}

pub fn register_search_projection_source<F>(
    extensions: &mut ModuleRuntimeExtensions,
    factory: F,
) -> Result<()>
where
    F: SearchProjectionSourceFactory + 'static,
{
    let registry = extensions.get_or_insert_with::<Arc<SearchProjectionSourceRegistry>, _>(|| {
        Arc::new(SearchProjectionSourceRegistry::default())
    });
    Arc::make_mut(registry).register(factory)
}

pub fn search_projection_source_registry_from_extensions(
    extensions: &ModuleRuntimeExtensions,
) -> Option<Arc<SearchProjectionSourceRegistry>> {
    extensions
        .get::<Arc<SearchProjectionSourceRegistry>>()
        .cloned()
}

fn normalize_source_module(value: &str) -> Result<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.is_empty()
        || normalized.len() > 64
        || !normalized.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '-' | '_')
        })
    {
        return Err(Error::Validation(format!(
            "Invalid Search projection source module `{value}`"
        )));
    }
    Ok(normalized)
}
