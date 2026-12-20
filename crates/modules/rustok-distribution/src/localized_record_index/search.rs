use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::{
    PortError, SharedStaticModuleSettingsReader,
    localized_index::{LocalizedIndexKey, LocalizedIndexReader, LocalizedIndexRow},
    search_publication::{
        SearchPublicationCopy, TenantSearchPublication, TenantSearchPublicationSource,
        TenantSearchPublicationSources,
    },
};
use rustok_core::{Error, ModuleRuntimeExtensions, Result};
use rustok_search_ports::embedded::{
    SearchProjectionSource, SearchProjectionSourceFactory, register_search_projection_source,
};
use rustok_search_ports::{
    MAX_SEARCH_PROJECTION_PAGE_SIZE, SearchProjectionDocument, SearchProjectionPage,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

#[derive(Clone)]
pub(super) struct Source {
    pub module: &'static str,
    pub entity: &'static str,
    pub route: Option<&'static str>,
    pub reader: Arc<dyn LocalizedIndexReader>,
}

pub(super) fn register(
    extensions: &mut ModuleRuntimeExtensions,
    source: Source,
    discovery: &'static str,
) -> Result<()> {
    register_search_projection_source(extensions, source.clone())?;
    extensions
        .get_or_insert_with::<TenantSearchPublicationSources, _>(Default::default)
        .register(TenantSearchPublicationSource {
            module_slug: source.module,
            entity_type: source.entity,
            build: Arc::new(move |_, settings| {
                Arc::new(Audience {
                    source: source.clone(),
                    settings,
                    discovery,
                })
            }),
        });
    Ok(())
}

impl SearchProjectionSourceFactory for Source {
    fn source_module(&self) -> &'static str {
        self.module
    }

    fn build(&self, _: DatabaseConnection) -> Arc<dyn SearchProjectionSource> {
        Arc::new(self.clone())
    }
}

#[async_trait]
impl SearchProjectionSource for Source {
    fn source_module(&self) -> &'static str {
        self.module
    }

    fn reindex_entity_type(&self) -> Option<&'static str> {
        Some(self.entity)
    }

    fn localized_refresh_entity_type(&self) -> Option<&'static str> {
        Some(self.entity)
    }

    async fn list_public_documents(
        &self,
        tenant: Uuid,
        after: Option<String>,
        limit: usize,
    ) -> Result<SearchProjectionPage> {
        if !(1..=MAX_SEARCH_PROJECTION_PAGE_SIZE).contains(&limit) {
            return Err(Error::Validation(
                "Invalid localized Search scan size".into(),
            ));
        }
        let after = after
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| Error::Validation("Invalid localized Search cursor".into()))?;
        let page = self
            .reader
            .scan(tenant, None, after, limit)
            .await
            .map_err(source_error)?;
        if page.rows.len() > limit
            || page.next.as_ref().is_some_and(|next| {
                page.rows.len() != limit || page.rows.last().map(|row| &row.key) != Some(next)
            })
        {
            return Err(Error::Internal("Invalid localized Search scan page".into()));
        }
        let next_cursor = page
            .next
            .map(|next| serde_json::to_string(&next))
            .transpose()
            .map_err(|error| Error::Internal(error.to_string()))?;
        Ok(SearchProjectionPage {
            documents: self.documents(tenant, page.rows)?,
            next_cursor,
        })
    }

    async fn load_public_entity(
        &self,
        tenant: Uuid,
        entity: &str,
        id: Uuid,
    ) -> Result<Vec<SearchProjectionDocument>> {
        self.load_localized_refresh(tenant, entity, id, 0).await
    }

    async fn load_localized_refresh(
        &self,
        tenant: Uuid,
        entity: &str,
        id: Uuid,
        minimum_revision: u64,
    ) -> Result<Vec<SearchProjectionDocument>> {
        if entity != self.entity || tenant.is_nil() || id.is_nil() {
            return Err(Error::Validation(
                "Invalid localized Search refresh scope".into(),
            ));
        }
        let rows = self
            .reader
            .load_record(tenant, id)
            .await
            .map_err(source_error)?;
        let first = rows
            .first()
            .ok_or_else(|| Error::Internal("Localized Search owner record is missing".into()))?;
        if first.revision.get() < minimum_revision {
            return Err(Error::External(
                "Localized Search owner revision is not ready".into(),
            ));
        }
        let mut locales = std::collections::HashSet::new();
        if rows.len() > rustok_api::localized_index::MAX_LOCALIZED_INDEX_LOAD
            || rows.iter().any(|row| {
                row.key.id != id
                    || row.revision != first.revision
                    || !locales.insert(&row.key.locale)
            })
        {
            return Err(Error::Internal(
                "Invalid localized Search refresh snapshot".into(),
            ));
        }
        self.documents(tenant, rows)
    }
}

impl Source {
    fn documents(
        &self,
        tenant: Uuid,
        rows: Vec<LocalizedIndexRow>,
    ) -> Result<Vec<SearchProjectionDocument>> {
        let mut documents = Vec::with_capacity(rows.len());
        for row in rows {
            if row.tenant_id != tenant {
                return Err(Error::Internal(
                    "Localized Search source returned a foreign tenant".into(),
                ));
            }
            let Some(title) = row.published_title else {
                continue;
            };
            let times = row.publication_times.ok_or_else(|| {
                Error::Internal("Localized Search source omitted publication times".into())
            })?;
            let date = |micros| {
                DateTime::<Utc>::from_timestamp_micros(micros).ok_or_else(|| {
                    Error::Internal("Invalid localized Search publication timestamp".into())
                })
            };
            let id = row.key.id;
            let locale = row.key.locale;
            let route = self
                .route
                .map(|segment| format!("/{locale}/modules/{segment}?id={id}"));
            documents.push(SearchProjectionDocument {
                document_key: format!("{}:{}:{tenant}:{id}:{locale}", self.module, self.entity),
                tenant_id: tenant, document_id: id, source_module: self.module.into(),
                entity_type: self.entity.into(), locale, status: "published".into(), is_public: true,
                title, subtitle: None, slug: None, handle: None, body: String::new(),
                keywords_text: String::new(), facets: serde_json::json!({}),
                payload: serde_json::json!({ "module_record": { "revision": row.revision.get(), "route": route } }),
                published_at: Some(date(times.published_micros)?),
                created_at: date(times.created_micros)?,
                updated_at: date(times.updated_micros)?,
            });
        }
        Ok(documents)
    }
}

struct Audience {
    source: Source,
    settings: SharedStaticModuleSettingsReader,
    discovery: &'static str,
}

#[async_trait]
impl TenantSearchPublication for Audience {
    fn requires_exact_copy(&self) -> bool {
        true
    }

    async fn public_discovery_allowed(&self, tenant: Uuid) -> std::result::Result<bool, PortError> {
        super::discovery_allowed(&self.settings, tenant, self.source.module, self.discovery).await
    }

    async fn filter_published_ids(
        &self,
        _: Uuid,
        _: Vec<Uuid>,
    ) -> std::result::Result<Vec<Uuid>, PortError> {
        Ok(Vec::new())
    }

    async fn filter_published_copies(
        &self,
        tenant: Uuid,
        copies: Vec<SearchPublicationCopy>,
    ) -> std::result::Result<Vec<Uuid>, PortError> {
        if copies.is_empty() || !self.public_discovery_allowed(tenant).await? {
            return Ok(Vec::new());
        }
        let mut requested = copies
            .into_iter()
            .map(|copy| {
                (
                    LocalizedIndexKey {
                        id: copy.id,
                        locale: copy.locale.clone(),
                    },
                    copy,
                )
            })
            .collect::<HashMap<_, _>>();
        let rows = self
            .source
            .reader
            .load(tenant, requested.keys().cloned().collect())
            .await?;
        let mut accepted = Vec::new();
        for row in rows {
            let copy = requested
                .remove(&row.key)
                .filter(|_| row.tenant_id == tenant)
                .ok_or_else(|| {
                    PortError::invariant_violation(
                        "search.remote_owner_scope",
                        "Invalid Search owner publication scope",
                    )
                })?;
            if row.revision == copy.revision
                && row.published_title.as_deref() == Some(copy.title.as_str())
            {
                accepted.push(copy.id);
            }
        }
        if !accepted.is_empty() && !self.public_discovery_allowed(tenant).await? {
            return Ok(Vec::new());
        }
        Ok(accepted)
    }
}

fn source_error(error: PortError) -> Error {
    Error::External(format!(
        "Localized Search owner read failed: {}",
        error.code
    ))
}
