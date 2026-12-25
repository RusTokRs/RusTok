use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait,
};
use std::time::{Duration, Instant};
use uuid::Uuid;

use rustok_core::{Error, Result};
use rustok_telemetry::metrics;

use crate::projector::{CORE_NODE_SCOPE_SQL, SearchNativeProjectionScopes};

#[derive(Clone)]
pub struct SearchProjector {
    db: DatabaseConnection,
    content_enabled: bool,
}

impl SearchProjector {
    pub fn with_native_scopes(
        db: DatabaseConnection,
        scopes: SearchNativeProjectionScopes,
    ) -> Self {
        Self {
            db,
            content_enabled: scopes.content,
        }
    }

    /// Bootstraps the direct Content scope even when an external source has
    /// already populated the shared Search document store.
    pub async fn ensure_bootstrap(&self, tenant_id: Uuid) -> Result<()> {
        if !self.content_enabled {
            return Ok(());
        }
        self.ensure_postgres()?;
        if tenant_id.is_nil() {
            return Err(Error::Validation(
                "Search bootstrap requires a valid non-nil tenant identifier".to_owned(),
            ));
        }

        let stmt = Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "SELECT COUNT(*) AS total FROM search_documents sd
                 WHERE sd.tenant_id = $1 AND {CORE_NODE_SCOPE_SQL}"
            ),
            vec![tenant_id.into()],
        );
        let total = match self.db.query_one_raw(stmt).await.map_err(Error::Database)? {
            Some(row) => row.try_get::<i64>("", "total").map_err(Error::Database)?,
            None => 0,
        };

        if total == 0 {
            self.rebuild_content_scope(tenant_id).await?;
        }
        Ok(())
    }

    /// Rebuilds the direct Content scope. Registered owner sources are rebuilt
    /// separately through SearchProjectionDriver by the ingestion coordinator.
    pub async fn rebuild_tenant(&self, tenant_id: Uuid) -> Result<()> {
        self.rebuild_content_scope(tenant_id).await
    }

    pub async fn rebuild_content_scope(&self, tenant_id: Uuid) -> Result<()> {
        if !self.content_enabled {
            return Ok(());
        }
        self.ensure_postgres()?;
        if tenant_id.is_nil() {
            return Err(Error::Validation(
                "Search content scope rebuild requires a non-nil tenant identifier".to_owned(),
            ));
        }
        let started_at = Instant::now();
        let tx = self.begin_transaction().await?;
        let result = async {
            self.delete_documents_in(
                &tx,
                &format!("DELETE FROM search_documents sd WHERE sd.tenant_id = $1 AND {CORE_NODE_SCOPE_SQL}"),
                vec![tenant_id.into()],
            )
            .await?;
            self.upsert_content_documents_in(&tx, tenant_id, None, None, None)
                .await?;
            self.commit_transaction(tx).await
        }
        .await;
        record_projector_operation(
            "rebuild_content_scope",
            "node",
            tenant_id,
            &result,
            started_at.elapsed(),
        );
        result
    }

    pub async fn upsert_node(&self, tenant_id: Uuid, node_id: Uuid) -> Result<()> {
        if !self.content_enabled {
            return Ok(());
        }
        self.ensure_postgres()?;
        if tenant_id.is_nil() || node_id.is_nil() {
            return Err(Error::Validation(
                "Search node upsert requires valid non-nil tenant and node identifiers".to_owned(),
            ));
        }
        let started_at = Instant::now();
        let tx = self.begin_transaction().await?;
        let result = async {
            self.delete_node_in(&tx, tenant_id, node_id).await?;
            self.upsert_content_documents_in(&tx, tenant_id, Some(node_id), None, None)
                .await?;
            self.commit_transaction(tx).await
        }
        .await;
        record_projector_operation(
            "upsert_node",
            "node",
            tenant_id,
            &result,
            started_at.elapsed(),
        );
        result
    }

    pub async fn upsert_node_locale(
        &self,
        tenant_id: Uuid,
        node_id: Uuid,
        locale: &str,
    ) -> Result<()> {
        if !self.content_enabled {
            return Ok(());
        }
        self.ensure_postgres()?;
        if tenant_id.is_nil() || node_id.is_nil() {
            return Err(Error::Validation(
                "Search node locale upsert requires valid non-nil tenant and node identifiers"
                    .to_owned(),
            ));
        }
        let started_at = Instant::now();
        let tx = self.begin_transaction().await?;
        let result = async {
            self.delete_node_locale_in(&tx, tenant_id, node_id, locale)
                .await?;
            self.upsert_content_documents_in(&tx, tenant_id, Some(node_id), Some(locale), None)
                .await?;
            self.commit_transaction(tx).await
        }
        .await;
        record_projector_operation(
            "upsert_node_locale",
            "node",
            tenant_id,
            &result,
            started_at.elapsed(),
        );
        result
    }

    pub async fn delete_node(&self, tenant_id: Uuid, node_id: Uuid) -> Result<()> {
        if !self.content_enabled {
            return Ok(());
        }
        if tenant_id.is_nil() || node_id.is_nil() {
            return Err(Error::Validation(
                "Search node deletion requires valid non-nil tenant and node identifiers"
                    .to_owned(),
            ));
        }
        self.delete_node_in(&self.db, tenant_id, node_id).await
    }

    pub async fn delete_node_locale(
        &self,
        tenant_id: Uuid,
        node_id: Uuid,
        locale: &str,
    ) -> Result<()> {
        if !self.content_enabled {
            return Ok(());
        }
        if tenant_id.is_nil() || node_id.is_nil() {
            return Err(Error::Validation(
                "Search node locale deletion requires valid non-nil tenant and node identifiers"
                    .to_owned(),
            ));
        }
        self.delete_node_locale_in(&self.db, tenant_id, node_id, locale)
            .await
    }

    pub async fn reindex_category(&self, tenant_id: Uuid, category_id: Uuid) -> Result<()> {
        if !self.content_enabled {
            return Ok(());
        }
        self.ensure_postgres()?;
        if tenant_id.is_nil() || category_id.is_nil() {
            return Err(Error::Validation(
                "Search category reindex requires valid non-nil tenant and category identifiers"
                    .to_owned(),
            ));
        }
        let started_at = Instant::now();
        let tx = self.begin_transaction().await?;
        let result = async {
            self.delete_documents_in(
                &tx,
                &format!(
                    r#"
                DELETE FROM search_documents sd
                WHERE sd.tenant_id = $1
                  AND {CORE_NODE_SCOPE_SQL}
                  AND sd.document_id IN (
                      SELECT id FROM nodes
                      WHERE tenant_id = $1
                        AND category_id = $2
                        AND deleted_at IS NULL
                  )
                "#
                ),
                vec![tenant_id.into(), category_id.into()],
            )
            .await?;
            self.upsert_content_documents_in(&tx, tenant_id, None, None, Some(category_id))
                .await?;
            self.commit_transaction(tx).await
        }
        .await;
        record_projector_operation(
            "reindex_category",
            "node",
            tenant_id,
            &result,
            started_at.elapsed(),
        );
        result
    }

    fn ensure_postgres(&self) -> Result<()> {
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(Error::External(
                "SearchProjector requires PostgreSQL backend".to_string(),
            ));
        }

        Ok(())
    }

    /// One Search-owned tenant/product scope lock also covers rebuild and deletion. Acquire
    /// it before authoritative reads and use READ COMMITTED: a waiter must not retain the
    /// snapshot from before the preceding refresher committed. Hash collisions only serialize
    /// unrelated scopes; every read/write remains explicitly tenant-filtered.
    async fn begin_transaction(&self) -> Result<DatabaseTransaction> {
        self.db.begin().await.map_err(Error::Database)
    }

    async fn commit_transaction(&self, tx: DatabaseTransaction) -> Result<()> {
        tx.commit().await.map_err(Error::Database)
    }

    async fn delete_node_in<C>(&self, conn: &C, tenant_id: Uuid, node_id: Uuid) -> Result<()>
    where
        C: ConnectionTrait,
    {
        self.delete_documents_in(
            conn,
            &format!("DELETE FROM search_documents sd WHERE sd.tenant_id = $1 AND {CORE_NODE_SCOPE_SQL} AND sd.document_id = $2"),
            vec![tenant_id.into(), node_id.into()],
        )
        .await
    }

    async fn delete_node_locale_in<C>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        node_id: Uuid,
        locale: &str,
    ) -> Result<()>
    where
        C: ConnectionTrait,
    {
        self.delete_documents_in(
            conn,
            &format!("DELETE FROM search_documents sd WHERE sd.tenant_id = $1 AND {CORE_NODE_SCOPE_SQL} AND sd.document_id = $2 AND sd.locale = $3"),
            vec![tenant_id.into(), node_id.into(), locale.to_string().into()],
        )
        .await
    }

    async fn delete_documents_in<C>(
        &self,
        conn: &C,
        sql: &str,
        values: Vec<sea_orm::Value>,
    ) -> Result<()>
    where
        C: ConnectionTrait,
    {
        let stmt = Statement::from_sql_and_values(DbBackend::Postgres, sql, values);
        conn.execute_raw(stmt).await.map_err(Error::Database)?;
        Ok(())
    }

    async fn upsert_content_documents_in<C>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        node_id: Option<Uuid>,
        locale: Option<&str>,
        category_id: Option<Uuid>,
    ) -> Result<()>
    where
        C: ConnectionTrait,
    {
        let mut values = vec![tenant_id.into()];
        let mut param = 2;
        let mut where_clause = String::from("WHERE n.tenant_id = $1 AND n.deleted_at IS NULL");

        if let Some(node_id) = node_id {
            where_clause.push_str(&format!(" AND n.id = ${param}"));
            values.push(node_id.into());
            param += 1;
        }

        if let Some(locale) = locale {
            where_clause.push_str(&format!(" AND nt.locale = ${param}"));
            values.push(locale.to_string().into());
            param += 1;
        }

        if let Some(category_id) = category_id {
            where_clause.push_str(&format!(" AND n.category_id = ${param}"));
            values.push(category_id.into());
        }

        let sql = format!(
            r#"
            INSERT INTO search_documents (
                document_key,
                tenant_id,
                document_id,
                source_module,
                entity_type,
                locale,
                status,
                is_public,
                title,
                subtitle,
                slug,
                handle,
                body,
                keywords_text,
                facets,
                payload,
                published_at,
                created_at,
                updated_at,
                indexed_at
            )
            SELECT
                CONCAT('node:', n.id::text, ':', nt.locale) AS document_key,
                n.tenant_id,
                n.id AS document_id,
                COALESCE(NULLIF(n.kind::text, ''), 'content') AS source_module,
                'node'::text AS entity_type,
                nt.locale,
                n.status::text AS status,
                (LOWER(n.status::text) = 'published') AS is_public,
                COALESCE(nt.title, '') AS title,
                ct.name AS subtitle,
                nt.slug,
                NULL::text AS handle,
                CONCAT_WS(E'\n\n', COALESCE(nt.excerpt, ''), COALESCE(b.body, '')) AS body,
                CONCAT_WS(
                    ' ',
                    COALESCE(ct.name, ''),
                    COALESCE(u.name, ''),
                    COALESCE(tags.tag_names, '')
                ) AS keywords_text,
                jsonb_build_object(
                    'has_category', (ct.slug IS NOT NULL),
                    'has_tags', (COALESCE(tags.tag_count, 0) > 0)
                ) AS facets,
                jsonb_build_object(
                    'slug', nt.slug,
                    'excerpt', nt.excerpt,
                    'category_id', n.category_id,
                    'category_name', ct.name,
                    'category_slug', ct.slug,
                    'author_name', u.name,
                    'tags', COALESCE(tags.tag_list, '[]'::jsonb),
                    'published_at', n.published_at
                ) AS payload,
                n.published_at,
                n.created_at,
                n.updated_at,
                NOW()
            FROM nodes n
            JOIN node_translations nt
                ON nt.node_id = n.id
            LEFT JOIN bodies b
                ON b.node_id = n.id AND b.locale = nt.locale
            LEFT JOIN category_translations ct
                ON ct.category_id = n.category_id AND ct.locale = nt.locale
            LEFT JOIN users u
                ON u.id = n.author_id
            LEFT JOIN LATERAL (
                SELECT
                    COUNT(*)::bigint AS tag_count,
                    string_agg(tag.tag_name, ' ') AS tag_names,
                    COALESCE(
                        jsonb_agg(
                            jsonb_build_object(
                                'id',
                                LOWER(
                                    SUBSTRING(md5(tag.slug) FROM 1 FOR 8) || '-' ||
                                    SUBSTRING(md5(tag.slug) FROM 9 FOR 4) || '-' ||
                                    SUBSTRING(md5(tag.slug) FROM 13 FOR 4) || '-' ||
                                    SUBSTRING(md5(tag.slug) FROM 17 FOR 4) || '-' ||
                                    SUBSTRING(md5(tag.slug) FROM 21 FOR 12)
                                ),
                                'name', tag.tag_name,
                                'slug', tag.slug
                            )
                            ORDER BY tag.tag_name
                        ) FILTER (WHERE tag.slug <> ''),
                        '[]'::jsonb
                    ) AS tag_list
                FROM (
                    SELECT DISTINCT
                        BTRIM(tag_value) AS tag_name,
                        LOWER(
                            BTRIM(
                                REGEXP_REPLACE(
                                    BTRIM(tag_value),
                                    '[^[:alnum:]]+',
                                    '-',
                                    'g'
                                ),
                                '-'
                            )
                        ) AS slug
                    FROM jsonb_array_elements_text(
                        CASE
                            WHEN jsonb_typeof(n.metadata -> 'tags') = 'array' THEN n.metadata -> 'tags'
                            ELSE '[]'::jsonb
                        END
                    ) AS tag_values(tag_value)
                    WHERE BTRIM(tag_value) <> ''
                ) tag
                WHERE tag.slug <> ''
            ) tags ON TRUE
            {where_clause}
            ON CONFLICT (document_key) DO UPDATE SET
                status = EXCLUDED.status,
                is_public = EXCLUDED.is_public,
                title = EXCLUDED.title,
                subtitle = EXCLUDED.subtitle,
                slug = EXCLUDED.slug,
                handle = EXCLUDED.handle,
                body = EXCLUDED.body,
                keywords_text = EXCLUDED.keywords_text,
                facets = EXCLUDED.facets,
                payload = EXCLUDED.payload,
                published_at = EXCLUDED.published_at,
                updated_at = EXCLUDED.updated_at,
                indexed_at = NOW()
            WHERE search_documents.updated_at <= EXCLUDED.updated_at
            "#
        );

        let stmt = Statement::from_sql_and_values(DbBackend::Postgres, sql, values);
        conn.execute_raw(stmt).await.map_err(Error::Database)?;
        Ok(())
    }
}

fn record_projector_operation(
    operation: &str,
    entity: &str,
    tenant_id: Uuid,
    result: &Result<()>,
    duration: Duration,
) {
    let status = if result.is_ok() { "success" } else { "error" };
    metrics::record_search_indexing_operation(operation, entity, status, duration.as_secs_f64());

    if let Err(error) = result {
        metrics::record_module_error("search", classify_error(error), "error");
        tracing::error!(
            operation,
            entity,
            tenant_id = %tenant_id,
            error = %error,
            duration_ms = duration.as_millis() as u64,
            "Search projector operation failed"
        );
    } else {
        tracing::info!(
            operation,
            entity,
            tenant_id = %tenant_id,
            duration_ms = duration.as_millis() as u64,
            "Search projector operation completed"
        );
    }
}

fn classify_error(error: &Error) -> &'static str {
    match error {
        Error::Database(_) => "database",
        Error::Validation(_) => "validation",
        Error::External(_) => "external",
        Error::NotFound(_) => "not_found",
        Error::Forbidden(_) => "forbidden",
        Error::Auth(_) => "auth",
        Error::Cache(_) => "cache",
        Error::Serialization(_) => "serialization",
        Error::Scripting(_) => "scripting",
        Error::InvalidIdFormat(_) => "invalid_id",
        Error::Internal(_) => "internal",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ProductChannelProjectionReconciler, SearchDiagnosticsService, SearchProjectionDocument,
        SearchProjectionPage, SearchProjectionSource, projection_driver::SearchProjectionDriver,
    };
    use sea_orm::{ConnectOptions, Database};

    #[tokio::test]
    async fn inactive_native_scopes_never_touch_storage() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tenant_id = Uuid::new_v4();
        let entity_id = Uuid::new_v4();
        let absent = SearchProjector::with_native_scopes(
            db.clone(),
            SearchNativeProjectionScopes::default(),
        );
        absent.rebuild_tenant(tenant_id).await.unwrap();
        absent.upsert_node(tenant_id, entity_id).await.unwrap();
        absent
            .upsert_node_locale(tenant_id, entity_id, "en")
            .await
            .unwrap();
        absent.delete_node(tenant_id, entity_id).await.unwrap();
        absent
            .delete_node_locale(tenant_id, entity_id, "en")
            .await
            .unwrap();
        absent.reindex_category(tenant_id, entity_id).await.unwrap();

        let content = SearchProjector::with_native_scopes(
            db.clone(),
            SearchNativeProjectionScopes {
                content: true,
                product: false,
            },
        );
        assert!(matches!(
            content.rebuild_tenant(tenant_id).await,
            Err(Error::External(_))
        ));

        // The Product flag selects the owner consistency source; it never
        // re-enables a Search-owned Commerce SQL writer.
        let product_only = SearchProjector::with_native_scopes(
            db.clone(),
            SearchNativeProjectionScopes {
                content: false,
                product: true,
            },
        );
        product_only.rebuild_tenant(tenant_id).await.unwrap();
    }

    struct FixtureOwner(Vec<rustok_search_ports::embedded::SearchConsistencyEntry>);

    #[async_trait::async_trait]
    impl rustok_search_ports::embedded::SearchConsistencyReadPort for FixtureOwner {
        async fn page(
            &self,
            _transaction: &DatabaseTransaction,
            _tenant_id: Uuid,
            after: Option<&rustok_search_ports::embedded::SearchConsistencyKey>,
            limit: usize,
        ) -> Result<Vec<rustok_search_ports::embedded::SearchConsistencyEntry>> {
            Ok(self
                .0
                .iter()
                .filter(|entry| after.is_none_or(|after| &entry.key() > after))
                .take(limit)
                .cloned()
                .collect())
        }
    }

    struct FixtureProductSource(Vec<SearchProjectionDocument>);

    #[async_trait::async_trait]
    impl SearchProjectionSource for FixtureProductSource {
        fn source_module(&self) -> &'static str {
            "commerce"
        }

        fn reindex_entity_type(&self) -> Option<&'static str> {
            Some("product")
        }

        fn replaces_legacy_document_keys(&self) -> bool {
            true
        }

        async fn list_public_documents(
            &self,
            _tenant_id: Uuid,
            _after: Option<String>,
            _limit: usize,
        ) -> Result<SearchProjectionPage> {
            Ok(SearchProjectionPage {
                documents: self.0.clone(),
                next_cursor: None,
            })
        }

        async fn load_public_entity(
            &self,
            _tenant_id: Uuid,
            _entity_type: &str,
            _entity_id: Uuid,
        ) -> Result<Vec<SearchProjectionDocument>> {
            Ok(Vec::new())
        }
    }

    struct CyclicProductSource;

    #[async_trait::async_trait]
    impl SearchProjectionSource for CyclicProductSource {
        fn source_module(&self) -> &'static str {
            "commerce"
        }
        fn reindex_entity_type(&self) -> Option<&'static str> {
            Some("product")
        }
        fn replaces_legacy_document_keys(&self) -> bool {
            true
        }
        async fn list_public_documents(
            &self,
            _: Uuid,
            after: Option<String>,
            _: usize,
        ) -> Result<SearchProjectionPage> {
            let next = if after.as_deref() == Some("a") {
                "b"
            } else {
                "a"
            };
            Ok(SearchProjectionPage {
                documents: vec![],
                next_cursor: Some(next.into()),
            })
        }
        async fn load_public_entity(
            &self,
            _: Uuid,
            _: &str,
            _: Uuid,
        ) -> Result<Vec<SearchProjectionDocument>> {
            Ok(vec![])
        }
    }

    #[tokio::test]
    #[ignore = "requires an isolated RUSTOK_SEARCH_TEST_DATABASE_URL"]
    async fn postgres_content_projector_and_product_driver_preserve_module_local_rows() {
        let url = std::env::var("RUSTOK_SEARCH_TEST_DATABASE_URL").unwrap();
        let mut options = ConnectOptions::new(url);
        options.min_connections(1).max_connections(1);
        let db = Database::connect(options).await.unwrap();
        db.execute_unprepared(
            "CREATE TEMP TABLE search_documents (
                document_key text PRIMARY KEY, tenant_id uuid NOT NULL, document_id uuid NOT NULL,
                source_module text NOT NULL, entity_type text NOT NULL, locale text NOT NULL,
                payload jsonb NOT NULL DEFAULT '{}',
                facets jsonb NOT NULL DEFAULT '{}', is_public bool NOT NULL DEFAULT true,
                status text NOT NULL DEFAULT 'published', title text NOT NULL DEFAULT '',
                body text NOT NULL DEFAULT '', keywords_text text NOT NULL DEFAULT '',
                subtitle text, slug text, handle text, published_at timestamptz,
                created_at timestamptz NOT NULL DEFAULT now(),
                indexed_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
            );",
        )
        .await
        .unwrap();
        let tenant_id = Uuid::new_v4();
        let id = Uuid::from_u128(1 << 64);
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO search_documents (document_key, tenant_id, document_id, source_module, entity_type, locale)
             VALUES (CONCAT('node:', $2::uuid, ':en'), $1, $2, 'content', 'node', 'en'),
                    (CONCAT('product:', $2::uuid, ':en'), $1, $2, 'commerce', 'product', 'en'),
                    (CONCAT('scaffold:node:', $1::uuid, ':', $2::uuid, ':en'), $1, $2, 'scaffold', 'node', 'en'),
                    (CONCAT('scaffold:product:', $1::uuid, ':', $2::uuid, ':en'), $1, $2, 'scaffold', 'product', 'en')",
            [tenant_id.into(), id.into()],
        ))
        .await
        .unwrap();

        use rustok_core::ModuleRuntimeExtensions;
        use rustok_search_ports::embedded::{
            ContentSearchConsistencyPort, ProductSearchConsistencyPort,
        };
        let mut extensions = ModuleRuntimeExtensions::default();
        extensions.insert(SearchNativeProjectionScopes::default());
        let absent = SearchDiagnosticsService::snapshot(&db, tenant_id, &extensions)
            .await
            .unwrap();
        assert_eq!(absent.orphaned_documents, 0);

        extensions.insert(SearchNativeProjectionScopes::ALL);
        assert!(
            SearchDiagnosticsService::snapshot(&db, tenant_id, &extensions)
                .await
                .is_err()
        );
        extensions.insert(ContentSearchConsistencyPort(std::sync::Arc::new(
            FixtureOwner(Vec::new()),
        )));
        extensions.insert(ProductSearchConsistencyPort(std::sync::Arc::new(
            FixtureOwner(Vec::new()),
        )));

        let before = SearchDiagnosticsService::snapshot(&db, tenant_id, &extensions)
            .await
            .unwrap();
        assert_eq!(
            (
                before.total_documents,
                before.content_documents,
                before.product_documents
            ),
            (4, 1, 1)
        );
        assert_eq!(before.orphaned_documents, 2);

        // A legacy copy of the exact owner locale is still an orphan, not proof
        // that the registered Product writer materialized the current document.
        let product_entry = rustok_search_ports::embedded::SearchConsistencyEntry {
            document_id: id,
            locale: "en".into(),
            source_module: "commerce".into(),
            status: "active".into(),
            title: "Public product".into(),
            updated_at: chrono::Utc::now(),
        };
        extensions.insert(ProductSearchConsistencyPort(std::sync::Arc::new(
            FixtureOwner(vec![product_entry]),
        )));
        let legacy = SearchDiagnosticsService::snapshot(&db, tenant_id, &extensions)
            .await
            .unwrap();
        assert_eq!(
            (legacy.missing_documents, legacy.orphaned_documents),
            (1, 2)
        );
        let issues = SearchDiagnosticsService::consistency_issues(&db, tenant_id, 10, &extensions)
            .await
            .unwrap();
        let current_product_key = format!("commerce:product:{id}:en");
        assert!(issues.iter().any(|issue| {
            issue.issue_kind == "missing" && issue.document_key == current_product_key
        }));

        // Fill the first page through the current key. The legacy copy of
        // that same locale must still be visible when the next page is read.
        let preceding = (crate::MAX_SEARCH_PROJECTION_PAGE_SIZE - 1) as i64;
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO search_documents
                (document_key, tenant_id, document_id, source_module, entity_type, locale)
             SELECT CONCAT('commerce:product:', fixture.id, ':en'), $1::uuid, fixture.id,
                    'commerce', 'product', 'en'
             FROM (SELECT lpad(n::text, 32, '0')::uuid AS id FROM generate_series(1, $3::bigint) n) fixture
             UNION ALL SELECT $4::text, $1::uuid, $2::uuid, 'commerce', 'product', 'en'",
            [tenant_id.into(), id.into(), preceding.into(), current_product_key.clone().into()],
        ))
        .await
        .unwrap();
        let mixed = SearchDiagnosticsService::snapshot(&db, tenant_id, &extensions)
            .await
            .unwrap();
        assert_eq!(mixed.missing_documents, 0);
        assert_eq!(mixed.orphaned_documents, preceding as u64 + 2);

        let now = chrono::Utc::now();
        let product_source: std::sync::Arc<dyn SearchProjectionSource> =
            std::sync::Arc::new(FixtureProductSource(vec![SearchProjectionDocument {
                document_key: current_product_key,
                tenant_id,
                document_id: id,
                source_module: "commerce".into(),
                entity_type: "product".into(),
                locale: "en".into(),
                status: "active".into(),
                is_public: true,
                title: "Public product".into(),
                subtitle: None,
                slug: None,
                handle: Some("public-product".into()),
                body: String::new(),
                keywords_text: String::new(),
                facets: serde_json::json!({"category_ids": [], "attribute_values": []}),
                payload: serde_json::json!({
                    "channel_visibility": {"allowed_channel_slugs": []},
                    "variant_axes": [],
                    "variant_commerce": [],
                }),
                published_at: Some(now),
                created_at: now,
                updated_at: now,
            }]));
        let driver = SearchProjectionDriver::new(db.clone(), product_source.clone());
        driver.rebuild_tenant(tenant_id).await.unwrap();
        let cyclic =
            SearchProjectionDriver::new(db.clone(), std::sync::Arc::new(CyclicProductSource));
        let error = tokio::time::timeout(Duration::from_secs(5), cyclic.rebuild_tenant(tenant_id))
            .await
            .expect("cyclic cursor must terminate without holding the scope transaction")
            .expect_err("cyclic projection must not replace current documents");
        assert!(matches!(error, Error::Validation(_)));
        // The failed rebuild rolled back; the former source's live rows remain.
        let current = SearchDiagnosticsService::snapshot(&db, tenant_id, &extensions)
            .await
            .unwrap();
        assert_eq!(
            (
                current.product_documents,
                current.missing_documents,
                current.orphaned_documents
            ),
            (1, 0, 1), // Only the unrelated, pre-existing Content orphan remains.
        );

        let projector =
            SearchProjector::with_native_scopes(db.clone(), SearchNativeProjectionScopes::ALL);
        projector
            .delete_node_locale(tenant_id, id, "en")
            .await
            .unwrap();
        driver
            .delete_entity(tenant_id, "product", id)
            .await
            .unwrap();

        extensions.insert(ProductSearchConsistencyPort(std::sync::Arc::new(
            FixtureOwner(Vec::new()),
        )));
        let after = SearchDiagnosticsService::snapshot(&db, tenant_id, &extensions)
            .await
            .unwrap();
        assert_eq!(
            (
                after.total_documents,
                after.content_documents,
                after.product_documents
            ),
            (2, 0, 0)
        );
        assert_eq!(after.orphaned_documents, 0);
        assert!(
            SearchDiagnosticsService::consistency_issues(&db, tenant_id, 10, &extensions)
                .await
                .unwrap()
                .is_empty()
        );
        // Include drafts and advance over more than one owner page.
        let draft_rows = (1..=101)
            .map(|id| rustok_search_ports::embedded::SearchConsistencyEntry {
                document_id: Uuid::from_u128(id),
                locale: "en".into(),
                source_module: "content".into(),
                status: "draft".into(),
                title: "Unpublished draft".into(),
                updated_at: chrono::Utc::now(),
            })
            .collect();
        extensions.insert(ContentSearchConsistencyPort(std::sync::Arc::new(
            FixtureOwner(draft_rows),
        )));
        let with_drafts = SearchDiagnosticsService::snapshot(&db, tenant_id, &extensions)
            .await
            .unwrap();
        assert_eq!(with_drafts.missing_documents, 101);
        let issues = SearchDiagnosticsService::consistency_issues(&db, tenant_id, 10, &extensions)
            .await
            .unwrap();
        assert_eq!(issues.len(), 10);
        assert!(
            issues
                .iter()
                .all(|row| row.issue_kind == "missing" && row.status == "draft")
        );

        let report = ProductChannelProjectionReconciler::new(db, product_source)
            .sweep_due(10)
            .await
            .unwrap();
        assert_eq!(report.due_tenants, 0);
    }
}
