use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use rustok_api::search_publication::{
    TenantSearchPublication, TenantSearchPublicationSource, TenantSearchPublicationSources,
};
use rustok_api::{PortError, SharedStaticModuleSettingsReader};
use rustok_core::search_projection::{
    MAX_SEARCH_PROJECTION_PAGE_SIZE, SearchProjectionDocument, SearchProjectionPage,
    SearchProjectionSource, SearchProjectionSourceFactory, register_search_projection_source,
};
use rustok_core::{Error, MigrationSource, ModuleRuntimeExtensions, Result, RusToKModule};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult, Statement,
};
use sea_orm_migration::MigrationTrait;
use serde_json::json;
use uuid::Uuid;

pub const SLUG: &str = "third_party_classifieds";
pub const ENTITY: &str = "classified_ad";
pub struct Classifieds;

impl MigrationSource for Classifieds {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        Vec::new()
    }
}

impl RusToKModule for Classifieds {
    fn slug(&self) -> &'static str {
        SLUG
    }
    fn name(&self) -> &'static str {
        "Independent classified ads"
    }
    fn description(&self) -> &'static str {
        "Native Search contract probe"
    }
    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn register_runtime_extensions(&self, extensions: &mut ModuleRuntimeExtensions) -> Result<()> {
        register_search_projection_source(extensions, SourceFactory)?;
        extensions
            .get_or_insert_with::<TenantSearchPublicationSources, _>(Default::default)
            .register(TenantSearchPublicationSource {
                module_slug: SLUG,
                entity_type: ENTITY,
                build: Arc::new(|db, settings| Arc::new(Publication { db, settings })),
            });
        Ok(())
    }
}

// Only the fixture supplier touches its owner table.
pub async fn create_fixture_table(db: &DatabaseConnection) -> Result<()> {
    db.execute_unprepared(
        "CREATE TABLE fixture_classified_ads (
            tenant_id uuid NOT NULL, id uuid NOT NULL, title text NOT NULL,
            public boolean NOT NULL, PRIMARY KEY (tenant_id, id)
        )",
    )
    .await?;
    Ok(())
}

pub async fn write_fixture_ad(
    db: &DatabaseConnection,
    tenant: Uuid,
    id: Uuid,
    title: &str,
    public: bool,
) -> Result<()> {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO fixture_classified_ads (tenant_id, id, title, public)
         VALUES ($1, $2, $3, $4) ON CONFLICT (tenant_id, id)
         DO UPDATE SET title = excluded.title, public = excluded.public",
        [tenant.into(), id.into(), title.into(), public.into()],
    ))
    .await?;
    Ok(())
}

struct SourceFactory;

impl SearchProjectionSourceFactory for SourceFactory {
    fn source_module(&self) -> &'static str {
        SLUG
    }

    fn build(&self, db: DatabaseConnection) -> Arc<dyn SearchProjectionSource> {
        Arc::new(Source(db))
    }
}

struct Source(DatabaseConnection);

fn document(row: QueryResult, tenant: Uuid) -> Result<SearchProjectionDocument> {
    let id: Uuid = row.try_get("", "id")?;
    let title: String = row.try_get("", "title")?;
    let now = Utc::now();
    Ok(SearchProjectionDocument {
        document_key: format!("{SLUG}:{tenant}:{id}:en"),
        tenant_id: tenant,
        document_id: id,
        source_module: SLUG.into(),
        entity_type: ENTITY.into(),
        locale: "en".into(),
        status: "published".into(),
        is_public: true,
        title,
        subtitle: None,
        slug: None,
        handle: None,
        body: String::new(),
        keywords_text: String::new(),
        facets: json!({}),
        payload: json!({
            "module_record": { "route": format!("/en/modules/third-party-classifieds?id={id}") }
        }),
        published_at: Some(now),
        created_at: now,
        updated_at: now,
    })
}

async fn entity<C: ConnectionTrait>(
    conn: &C,
    tenant: Uuid,
    entity_type: &str,
    id: Uuid,
) -> Result<Vec<SearchProjectionDocument>> {
    if entity_type != ENTITY {
        return Ok(Vec::new());
    }
    conn.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT id, title FROM fixture_classified_ads WHERE tenant_id = $1 AND id = $2 AND public",
        [tenant.into(), id.into()],
    ))
    .await?
    .map(|row| document(row, tenant))
    .transpose()
    .map(|doc| doc.into_iter().collect())
}

async fn page<C: ConnectionTrait>(
    conn: &C,
    tenant: Uuid,
    cursor: Option<String>,
    limit: usize,
) -> Result<SearchProjectionPage> {
    if !(1..=MAX_SEARCH_PROJECTION_PAGE_SIZE).contains(&limit) {
        return Err(Error::Validation(
            "fixture projection page size is out of range".into(),
        ));
    }
    let after = cursor
        .as_deref()
        .map(Uuid::parse_str)
        .transpose()
        .map_err(|error| Error::Validation(error.to_string()))?;
    let limit = i64::try_from(limit).map_err(|error| Error::Validation(error.to_string()))?;
    let mut docs = conn
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id, title FROM fixture_classified_ads
         WHERE tenant_id = $1 AND ($2::uuid IS NULL OR id > $2) AND public
         ORDER BY id LIMIT $3",
            [tenant.into(), after.into(), (limit + 1).into()],
        ))
        .await?
        .into_iter()
        .map(|row| document(row, tenant))
        .collect::<Result<Vec<_>>>()?;
    let limit = usize::try_from(limit).map_err(|error| Error::Validation(error.to_string()))?;
    let next_cursor = if docs.len() > limit {
        docs.truncate(limit);
        docs.last().map(|doc| doc.document_id.to_string())
    } else {
        None
    };
    Ok(SearchProjectionPage {
        documents: docs,
        next_cursor,
    })
}

#[async_trait]
impl SearchProjectionSource for Source {
    fn source_module(&self) -> &'static str {
        SLUG
    }
    fn reindex_entity_type(&self) -> Option<&'static str> {
        Some(ENTITY)
    }

    async fn list_public_documents(
        &self,
        tenant: Uuid,
        after: Option<String>,
        limit: usize,
    ) -> Result<SearchProjectionPage> {
        page(&self.0, tenant, after, limit).await
    }

    async fn list_public_documents_in_transaction(
        &self,
        tx: &DatabaseTransaction,
        tenant: Uuid,
        after: Option<String>,
        limit: usize,
    ) -> Result<SearchProjectionPage> {
        page(tx, tenant, after, limit).await
    }

    async fn load_public_entity(
        &self,
        tenant: Uuid,
        kind: &str,
        id: Uuid,
    ) -> Result<Vec<SearchProjectionDocument>> {
        entity(&self.0, tenant, kind, id).await
    }

    async fn load_public_entity_in_transaction(
        &self,
        tx: &DatabaseTransaction,
        tenant: Uuid,
        kind: &str,
        id: Uuid,
    ) -> Result<Vec<SearchProjectionDocument>> {
        entity(tx, tenant, kind, id).await
    }
}

struct Publication {
    db: DatabaseConnection,
    settings: SharedStaticModuleSettingsReader,
}

#[async_trait]
impl TenantSearchPublication for Publication {
    async fn public_discovery_allowed(
        &self,
        tenant_id: Uuid,
    ) -> std::result::Result<bool, PortError> {
        Ok(self
            .settings
            .settings(tenant_id, SLUG)
            .await?
            .is_some_and(|s| s.enabled == Some(true)))
    }

    async fn filter_published_ids(
        &self,
        tenant_id: Uuid,
        ids: Vec<Uuid>,
    ) -> std::result::Result<Vec<Uuid>, PortError> {
        let mut visible = Vec::new();
        for id in ids {
            let docs = entity(&self.db, tenant_id, ENTITY, id)
                .await
                .map_err(|error| PortError::unavailable("fixture.owner_read", error.to_string()))?;
            if !docs.is_empty() {
                visible.push(id);
            }
        }
        Ok(visible)
    }
}
