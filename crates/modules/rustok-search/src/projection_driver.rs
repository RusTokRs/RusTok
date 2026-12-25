use std::time::{Duration, Instant};
use std::{collections::HashSet, sync::Arc};

use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, IsolationLevel, Statement,
    TransactionTrait,
};
use uuid::Uuid;

use rustok_api::locale::MAX_LOCALE_TAG_LEN;
use rustok_core::{Error, Result};
use rustok_search_ports::{
    MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY, SearchProjectionRefreshScope,
    validate_projection_child_page,
};
use rustok_telemetry::metrics;

use crate::projector::{
    CORE_NODE_SCOPE_SQL, CORE_PRODUCT_SCOPE_SQL, is_reserved_core_document_key,
};
use crate::{MAX_SEARCH_PROJECTION_PAGE_SIZE, SearchProjectionDocument, SearchProjectionSource};

/// Temporary staging table used to make one scope replacement atomic.
///
/// `ON COMMIT DROP` keeps it session-local, so two owners rebuilding at the same
/// time cannot collide even though the name is fixed.
const STAGE_TABLE: &str = "search_projection_stage";

/// Search-owned storage driver for one module's projection source.
///
/// Ownership split: the source module decides *which* documents exist and what
/// they contain (`SearchProjectionSource`), while Search owns *how* they are
/// stored in `search_documents`. The driver therefore knows nothing about any
/// module: it validates against `source.source_module()`, scopes deletes to that
/// module and resolves the refresh width through `source.refresh_scope`, so a new
/// owner only registers its source and gets the same transactional guarantees.
#[derive(Clone)]
pub(crate) struct SearchProjectionDriver {
    db: DatabaseConnection,
    source: Arc<dyn SearchProjectionSource>,
}

impl SearchProjectionDriver {
    pub(crate) fn new(db: DatabaseConnection, source: Arc<dyn SearchProjectionSource>) -> Self {
        Self { db, source }
    }

    pub(crate) fn source_module(&self) -> &'static str {
        self.source.source_module()
    }

    pub(crate) fn reindex_entity_type(&self) -> Option<&'static str> {
        self.source.reindex_entity_type()
    }

    pub(crate) fn localized_refresh_entity_type(&self) -> Option<&'static str> {
        self.source.localized_refresh_entity_type()
    }

    pub(crate) async fn rebuild_tenant(&self, tenant_id: Uuid) -> Result<()> {
        self.ensure_postgres()?;
        if tenant_id.is_nil() {
            return Err(Error::Validation(
                "Search rebuild requires a non-nil tenant identifier".to_owned(),
            ));
        }
        let started_at = Instant::now();
        let tx = self.begin_scope_transaction(tenant_id).await?;
        let result = async {
            self.create_stage(&tx).await?;
            let mut cursor = None;
            let mut seen_cursors = HashSet::new();
            loop {
                let page = self
                    .source
                    .list_public_documents_in_transaction(
                        &tx,
                        tenant_id,
                        cursor.clone(),
                        MAX_SEARCH_PROJECTION_PAGE_SIZE,
                    )
                    .await?;
                page.validate_bounds(MAX_SEARCH_PROJECTION_PAGE_SIZE)
                    .map_err(|error| Error::Validation(error.to_string()))?;
                let next_cursor = advance_projection_cursor(&mut seen_cursors, page.next_cursor)?;
                for document in page.documents {
                    self.validate_document(tenant_id, &document)?;
                    insert_document(&tx, STAGE_TABLE, document).await?;
                }

                if next_cursor.is_none() {
                    break;
                }
                cursor = next_cursor;
            }

            self.delete_scope(&tx, tenant_id).await?;
            tx.execute_raw(Statement::from_string(
                DbBackend::Postgres,
                format!(
                    r#"
                INSERT INTO search_documents (
                    document_key, tenant_id, document_id, source_module, entity_type,
                    locale, status, is_public, title, subtitle, slug, handle, body,
                    keywords_text, facets, payload, published_at, created_at, updated_at
                )
                SELECT
                    document_key, tenant_id, document_id, source_module, entity_type,
                    locale, status, is_public, title, subtitle, slug, handle, body,
                    keywords_text, facets, payload, published_at, created_at, updated_at
                FROM {STAGE_TABLE}
                "#
                ),
            ))
            .await
            .map_err(Error::Database)?;
            Ok(())
        }
        .await;
        let result = match result {
            Ok(()) => tx.commit().await.map_err(Error::Database),
            Err(error) => match tx.rollback().await {
                Ok(()) => Err(error),
                Err(rollback_error) => Err(Error::Database(rollback_error)),
            },
        };
        record_operation(
            "rebuild_projection_scope",
            self.source_module(),
            tenant_id,
            &result,
            started_at.elapsed(),
        );
        result
    }

    pub(crate) async fn refresh_entity(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<()> {
        self.refresh_entity_from_owner(tenant_id, entity_type, entity_id, None, false)
            .await
    }

    /// Reconcile the parent and its dependent documents after an inherited value changes.
    /// Each replacement is repeatable if a later child fails and the delivery is retried.
    pub(crate) async fn refresh_entity_and_children(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        child_entity_type: &str,
    ) -> Result<()> {
        self.refresh_exact_entity(tenant_id, entity_type, entity_id)
            .await?;
        let mut after = None;
        loop {
            let ids = self
                .source
                .list_projection_child_ids(
                    tenant_id,
                    entity_type,
                    entity_id,
                    after,
                    MAX_SEARCH_PROJECTION_PAGE_SIZE as u64,
                )
                .await?;
            validate_projection_child_page(&ids, after, MAX_SEARCH_PROJECTION_PAGE_SIZE)
                .map_err(|error| Error::Validation(error.to_string()))?;
            for &id in &ids {
                self.refresh_exact_entity(tenant_id, child_entity_type, id)
                    .await?;
                after = Some(id);
            }
            if ids.len() < MAX_SEARCH_PROJECTION_PAGE_SIZE {
                return Ok(());
            }
        }
    }

    /// Replaces one entity when a targeted event enumerates the other dependent entities.
    async fn refresh_exact_entity(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<()> {
        self.refresh_entity_from_owner(tenant_id, entity_type, entity_id, None, true)
            .await
    }

    pub(crate) async fn refresh_localized_entity(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        minimum_revision: u64,
    ) -> Result<()> {
        self.refresh_entity_from_owner(
            tenant_id,
            entity_type,
            entity_id,
            Some(minimum_revision),
            false,
        )
        .await
    }

    async fn refresh_entity_from_owner(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
        minimum_revision: Option<u64>,
        exact: bool,
    ) -> Result<()> {
        self.ensure_postgres()?;
        if tenant_id.is_nil() || entity_id.is_nil() {
            return Err(Error::Validation(
                "Search entity refresh requires valid non-nil tenant and entity identifiers"
                    .to_owned(),
            ));
        }
        validate_entity_type(entity_type)?;
        if self.source.refresh_scope(entity_type) == SearchProjectionRefreshScope::Tenant && !exact
        {
            if minimum_revision.is_some() {
                return Err(Error::Validation(
                    "Localized refresh requires entity replacement".into(),
                ));
            }
            return self.rebuild_tenant(tenant_id).await;
        }
        let started_at = Instant::now();
        let result = async {
            let legacy_documents = if minimum_revision.is_none() && self.source.reindex_entity_type().is_none() {
                Some(self.source.load_public_entity(tenant_id, entity_type, entity_id).await?)
            } else {
                None
            };
            let tx = self.begin_scope_transaction(tenant_id).await?;
            let documents = match (minimum_revision, legacy_documents) {
                (Some(revision), _) => self.source.load_localized_refresh(tenant_id, entity_type, entity_id, revision).await?,
                (None, Some(documents)) => documents,
                (None, None) => self.source.load_public_entity_in_transaction(&tx, tenant_id, entity_type, entity_id).await?,
            };
            if documents.len() > MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY {
                return Err(Error::Validation(format!(
                    "{} Search projection entity exceeded {MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY} locale documents",
                    self.source_module()
                )));
            }
            self.delete_entity_in(&tx, tenant_id, entity_type, entity_id)
                .await?;
            for document in documents {
                self.validate_document(tenant_id, &document)?;
                if document.entity_type != entity_type || document.document_id != entity_id {
                    return Err(Error::Validation(format!(
                        "{} Search projection entity response changed target identity",
                        self.source_module()
                    )));
                }
                insert_document(&tx, "search_documents", document).await?;
            }
            tx.commit().await.map_err(Error::Database)
        }
        .await;
        record_operation(
            "refresh_projection_entity",
            self.source_module(),
            tenant_id,
            &result,
            started_at.elapsed(),
        );
        result
    }

    /// Removes the stored documents of one entity without asking the source.
    ///
    /// This uses the same per-tenant/source transaction lock as refresh and rebuild.
    /// Use it only when the lifecycle event is authoritative; Product lifecycle
    /// events deliberately refetch current owner state to tolerate delayed delivery.
    pub(crate) async fn delete_entity(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<()> {
        self.ensure_postgres()?;
        if tenant_id.is_nil() || entity_id.is_nil() {
            return Err(Error::Validation(
                "Search entity deletion requires valid non-nil tenant and entity identifiers"
                    .to_owned(),
            ));
        }
        validate_entity_type(entity_type)?;
        let started_at = Instant::now();
        let result = async {
            let tx = self.begin_scope_transaction(tenant_id).await?;
            self.delete_entity_in(&tx, tenant_id, entity_type, entity_id)
                .await?;
            tx.commit().await.map_err(Error::Database)
        }
        .await;
        record_operation(
            "delete_projection_entity",
            self.source_module(),
            tenant_id,
            &result,
            started_at.elapsed(),
        );
        result
    }

    pub(crate) async fn delete_tenant(&self, tenant_id: Uuid) -> Result<()> {
        self.ensure_postgres()?;
        if tenant_id.is_nil() {
            return Err(Error::Validation(
                "Search tenant deletion requires a non-nil tenant identifier".to_owned(),
            ));
        }
        let started_at = Instant::now();
        let result = async {
            let tx = self.begin_scope_transaction(tenant_id).await?;
            self.delete_scope(&tx, tenant_id).await?;
            tx.commit().await.map_err(Error::Database)
        }
        .await;
        record_operation(
            "delete_projection_scope",
            self.source_module(),
            tenant_id,
            &result,
            started_at.elapsed(),
        );
        result
    }

    async fn begin_scope_transaction(&self, tenant_id: Uuid) -> Result<DatabaseTransaction> {
        if self.source.reindex_entity_type().is_none() {
            return self.db.begin().await.map_err(Error::Database);
        }
        // Read the owner after taking the same lock for an entity refresh and a
        // scope replacement. A delayed retry must not write an older snapshot.
        let tx = self
            .db
            .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await
            .map_err(Error::Database)?;
        tx.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
            vec![
                format!(
                    "rustok-search:projection:{}:{tenant_id}",
                    self.source_module()
                )
                .into(),
            ],
        ))
        .await
        .map_err(Error::Database)?
        .ok_or_else(|| Error::Internal("Search projection scope lock was not acquired".into()))?;
        Ok(tx)
    }

    async fn create_stage(&self, tx: &DatabaseTransaction) -> Result<()> {
        tx.execute_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                r#"
            CREATE TEMP TABLE {STAGE_TABLE}
            (LIKE search_documents INCLUDING DEFAULTS)
            ON COMMIT DROP
            "#
            ),
        ))
        .await
        .map_err(Error::Database)?;
        Ok(())
    }

    fn ensure_postgres(&self) -> Result<()> {
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(Error::External(format!(
                "SearchProjectionDriver requires PostgreSQL backend for `{}`",
                self.source_module()
            )));
        }
        Ok(())
    }

    fn validate_document(
        &self,
        tenant_id: Uuid,
        document: &SearchProjectionDocument,
    ) -> Result<()> {
        // INVARIANT: In-memory verification ensuring the projection document belongs to the active tenant.
        if document.tenant_id != tenant_id
            || document.source_module != self.source_module()
            || !document.is_public
        {
            return Err(Error::Validation(format!(
                "{} Search projection source returned a foreign or non-public document",
                self.source_module()
            )));
        }
        // A module cannot seed the storage with an unbounded or blank entity type;
        // which types exist is the owner's contract, not Search's list.
        if document.entity_type.trim().is_empty() || document.entity_type.len() > 64 {
            return Err(Error::Validation(
                "Search projection document must declare a bounded entity type".to_string(),
            ));
        }
        if document.document_id.is_nil() {
            return Err(Error::Validation(
                "Search projection document must reference an owner entity".to_string(),
            ));
        }
        if document.document_key.is_empty()
            || document.document_key.len() > 200
            || document.locale.trim().is_empty()
            || document.locale.len() > MAX_LOCALE_TAG_LEN
            || document.status.trim().is_empty()
            || document.status.len() > 32
        {
            return Err(Error::Validation(
                "Search projection document exceeded storage bounds".to_string(),
            ));
        }
        if is_reserved_core_document_key(&document.document_key) {
            return Err(Error::Validation(
                "Search projection document used a reserved legacy key".to_owned(),
            ));
        }
        Ok(())
    }

    /// Deletes one registered source's rows, preserving direct projector rows unless
    /// this source explicitly takes over their legacy document-key namespace.
    async fn delete_scope<C>(&self, conn: &C, tenant_id: Uuid) -> Result<()>
    where
        C: ConnectionTrait,
    {
        let statement = Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "DELETE FROM search_documents sd WHERE sd.tenant_id = $1 AND sd.source_module = $2
                 AND {}",
                direct_projection_exclusion(self.source.replaces_legacy_document_keys())
            ),
            vec![tenant_id.into(), self.source_module().into()],
        );
        conn.execute_raw(statement).await.map_err(Error::Database)?;
        Ok(())
    }

    async fn delete_entity_in<C>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<()>
    where
        C: ConnectionTrait,
    {
        let statement = Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "DELETE FROM search_documents sd WHERE sd.tenant_id = $1 AND sd.source_module = $2
                 AND sd.entity_type = $3 AND sd.document_id = $4
                 AND {}",
                direct_projection_exclusion(self.source.replaces_legacy_document_keys())
            ),
            vec![
                tenant_id.into(),
                self.source_module().into(),
                entity_type.to_string().into(),
                entity_id.into(),
            ],
        );
        conn.execute_raw(statement).await.map_err(Error::Database)?;
        Ok(())
    }
}

/// Keep legacy direct-projector rows protected by default. A source may opt in to
/// replacing its own legacy namespace; the source-module predicate on every delete
/// still prevents it from removing another owner's documents.
fn direct_projection_exclusion(replaces_legacy_document_keys: bool) -> String {
    if replaces_legacy_document_keys {
        format!("NOT ({CORE_NODE_SCOPE_SQL})")
    } else {
        format!("NOT ({CORE_NODE_SCOPE_SQL} OR {CORE_PRODUCT_SCOPE_SQL})")
    }
}

/// Owner cursors are opaque. Track the complete bounded-token history so a
/// non-adjacent cycle (A, B, A) cannot keep the scope transaction locked.
fn advance_projection_cursor(
    seen: &mut HashSet<String>,
    next: Option<String>,
) -> Result<Option<String>> {
    if next
        .as_ref()
        .is_some_and(|cursor| !seen.insert(cursor.clone()))
    {
        return Err(Error::Validation(
            "Search projection cursor did not advance".into(),
        ));
    }
    Ok(next)
}

/// Entity types are owner-declared names, not a Search allowlist.
///
/// Search only enforces that the name is present and bounded, because an empty or
/// oversized name cannot be a valid owner contract and would silently widen the
/// delete scope of a refresh.
fn validate_entity_type(entity_type: &str) -> Result<()> {
    if entity_type.trim().is_empty() {
        return Err(Error::Validation(
            "Search projection entity type must not be empty".to_string(),
        ));
    }
    if entity_type.len() > 64 {
        return Err(Error::Validation(
            "Search projection entity type exceeded storage bounds".to_string(),
        ));
    }
    Ok(())
}

async fn insert_document<C>(conn: &C, table: &str, document: SearchProjectionDocument) -> Result<()>
where
    C: ConnectionTrait,
{
    let sql = format!(
        r#"
        INSERT INTO {table} (
            document_key, tenant_id, document_id, source_module, entity_type,
            locale, status, is_public, title, subtitle, slug, handle, body,
            keywords_text, facets, payload, published_at, created_at, updated_at
        ) VALUES (
            $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13,
            $14, $15, $16, $17, $18, $19
        )
        "#
    );
    let statement = Statement::from_sql_and_values(
        DbBackend::Postgres,
        sql,
        vec![
            document.document_key.into(),
            document.tenant_id.into(),
            document.document_id.into(),
            document.source_module.into(),
            document.entity_type.into(),
            document.locale.into(),
            document.status.into(),
            document.is_public.into(),
            document.title.into(),
            document.subtitle.into(),
            document.slug.into(),
            document.handle.into(),
            document.body.into(),
            document.keywords_text.into(),
            document.facets.into(),
            document.payload.into(),
            document.published_at.into(),
            document.created_at.into(),
            document.updated_at.into(),
        ],
    );
    conn.execute_raw(statement).await.map_err(Error::Database)?;
    Ok(())
}

fn record_operation(
    operation: &str,
    source_module: &str,
    tenant_id: Uuid,
    result: &Result<()>,
    duration: Duration,
) {
    let status = if result.is_ok() { "success" } else { "error" };
    metrics::record_search_indexing_operation(
        operation,
        "projection_driver",
        status,
        duration.as_secs_f64(),
    );
    if let Err(error) = result {
        metrics::record_module_error("search", "projection_driver", "error");
        tracing::error!(
            operation,
            source_module,
            tenant_id = %tenant_id,
            error = %error,
            duration_ms = duration.as_millis() as u64,
            "Search projection operation failed"
        );
    }
}

#[cfg(test)]
mod legacy_key_replacement_tests {
    use super::direct_projection_exclusion;
    use crate::projector::{CORE_NODE_SCOPE_SQL, CORE_PRODUCT_SCOPE_SQL};

    #[test]
    fn projection_cursor_rejects_nonadjacent_cycle() {
        let mut seen = std::collections::HashSet::new();
        for cursor in ["a", "b"] {
            assert_eq!(
                super::advance_projection_cursor(&mut seen, Some(cursor.into()))
                    .unwrap()
                    .as_deref(),
                Some(cursor)
            );
        }
        assert!(super::advance_projection_cursor(&mut seen, Some("a".into())).is_err());
        assert!(super::advance_projection_cursor(&mut seen, Some("b".into())).is_err());
        assert!(
            super::advance_projection_cursor(&mut seen, None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn legacy_product_keys_are_protected_unless_the_source_takes_over() {
        let protected = direct_projection_exclusion(false);
        assert!(protected.contains(CORE_NODE_SCOPE_SQL));
        assert!(protected.contains(CORE_PRODUCT_SCOPE_SQL));

        let replacement = direct_projection_exclusion(true);
        assert!(replacement.contains(CORE_NODE_SCOPE_SQL));
        assert!(!replacement.contains(CORE_PRODUCT_SCOPE_SQL));
    }
}
