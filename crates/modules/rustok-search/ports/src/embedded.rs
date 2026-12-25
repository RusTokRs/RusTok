//! Register an embedded Search source and retain the host's database transaction.
//! Requires the `embedded` feature; portable data producers do not need it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use uuid::Uuid;

use rustok_core::{Error, ModuleRuntimeExtensions, Result};

pub use super::{
    MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY, MAX_SEARCH_PROJECTION_PAGE_SIZE,
    SearchProjectionDocument, SearchProjectionPage, SearchProjectionRefreshScope,
};

pub const SOURCE_REINDEX_TARGET_PREFIX: &str = "source:";

pub use super::{
    MAX_PRODUCT_AXIS_FACET_BUCKETS, MAX_PRODUCT_AXIS_FACET_OPTIONS, MAX_PRODUCT_AXIS_FACETS,
    MAX_PRODUCT_AXIS_READ_PRODUCTS, MAX_PRODUCT_AXIS_READ_VARIANTS, ProductAxisFacetAdmission,
    ProductAxisReadAdmission, ProductAxisReadScope, ProductAxisWitness,
};

/// Runtime source boundary used by the Search ingestion owner.
///
/// Cursors advance over bounded raw owner candidates, not only visible output,
/// so a page may be sparse or empty while still carrying `next_cursor`. Each
/// continuation must be nonempty, within the portable cursor byte bound and
/// distinct from all previous continuations in that scan. The Search consumer
/// validates these properties before replacing the live projection scope.
#[async_trait]
pub trait SearchProjectionSource: Send + Sync {
    fn source_module(&self) -> &'static str;

    /// Entity kind for namespaced owner reindex requests. Owners with specific
    /// legacy ingress keep using their existing handlers.
    fn reindex_entity_type(&self) -> Option<&'static str> {
        None
    }

    /// False means the owner has not published the collaborators needed to build documents.
    fn is_available(&self) -> bool {
        true
    }

    /// The source replaces a legacy core document-key namespace during scope/entity deletes.
    fn replaces_legacy_document_keys(&self) -> bool {
        false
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

    /// Return at most `limit` distinct non-nil child IDs, strictly ordered after
    /// `after`, for a targeted refresh that includes dependent documents. A page
    /// shorter than the limit ends enumeration. Search validates the whole page
    /// before applying child replacements.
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
        Err(Error::Internal(
            "Search diagnostic source has no tenant inventory".into(),
        ))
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

/// Explicit owner contribution for indexed documents that need no additional
/// live audience policy. Projection registration alone never grants discovery.
/// Only selected, trusted native module registrations should contribute here.
#[derive(Clone, Default)]
pub struct PublicSearchSourceDeclarations(BTreeSet<String>);

impl PublicSearchSourceDeclarations {
    pub fn source_modules(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}

/// Register a batch atomically, rejecting duplicates and invalid names.
pub fn register_public_search_sources<'a>(
    extensions: &mut ModuleRuntimeExtensions,
    sources: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    let declarations =
        extensions.get_or_insert_with::<PublicSearchSourceDeclarations, _>(Default::default);
    let mut next = declarations.clone();
    for source in sources {
        let source = normalize_source_module(source)?;
        if !next.0.insert(source.clone()) {
            return Err(Error::Validation(format!(
                "Public Search source `{source}` is already declared"
            )));
        }
    }
    *declarations = next;
    Ok(())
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
