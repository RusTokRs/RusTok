use async_trait::async_trait;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement};
use uuid::Uuid;

use crate::backend::SupportedBackend;
use rustok_api::{
    PortError, SharedStaticModuleSettingsReader, StaticModuleSettingsGrant,
    StaticModuleSettingsReader, StaticModuleSettingsSnapshot,
    StaticModuleSettingsTransactionReader, is_valid_module_slug,
};

/// PostgreSQL read contract for composition inside the consumer's snapshot.
/// The result projects tenant IDs with explicit enablement and boolean opt-in.
/// Both arguments identify static declarations and must be platform identifiers.
pub fn postgres_discovery_tenants(module_slug: &str, setting: &str) -> Result<String, PortError> {
    if !is_valid_module_slug(module_slug) || !is_valid_module_slug(setting) {
        return Err(PortError::validation(
            "modules.static_discovery_identifier_invalid",
            "Static module and discovery setting must be platform identifiers",
        ));
    }
    Ok(format!(
        "SELECT tenant_id FROM tenant_modules WHERE module_slug = '{module_slug}' \
         AND allowed IS TRUE AND enabled IS TRUE AND settings -> '{setting}' = 'true'::jsonb"
    ))
}

/// Database-backed owner implementation for static/native tenant-module settings.
///
/// All reads stay inside the module control-plane crate. Consumer modules receive
/// only the typed runtime port and therefore cannot bypass lifecycle ownership.
/// SQLite recognizes both native UUID blobs and canonical UUID text. If both
/// representations contain rows for the same tenant, the read fails closed.
#[derive(Clone)]
pub struct DatabaseStaticModuleSettingsReader {
    db: DatabaseConnection,
}

impl DatabaseStaticModuleSettingsReader {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub fn shared(db: DatabaseConnection) -> SharedStaticModuleSettingsReader {
        SharedStaticModuleSettingsReader(std::sync::Arc::new(Self::new(db)))
    }

    pub(crate) async fn settings_for_enablement(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<(serde_json::Value, Option<String>), PortError> {
        Ok(
            read_settings(&self.db, tenant_id, module_slug, SettingsRead::Enablement)
                .await?
                .map_or_else(
                    || (serde_json::json!({}), None),
                    |row| (row.settings, row.schema_digest),
                ),
        )
    }
}

struct StoredSettings {
    allowed: bool,
    enabled: Option<bool>,
    settings: serde_json::Value,
    schema_digest: Option<String>,
}

enum SettingsRead {
    Runtime,
    LockedRuntime,
    Enablement,
}

impl StoredSettings {
    fn snapshot(self) -> StaticModuleSettingsSnapshot {
        StaticModuleSettingsSnapshot {
            enabled: if self.allowed {
                self.enabled
            } else {
                Some(false)
            },
            settings: self.settings,
        }
    }

    fn grant(row: Option<Self>) -> StaticModuleSettingsGrant {
        match row {
            None => StaticModuleSettingsGrant::Absent,
            Some(row) if row.allowed => StaticModuleSettingsGrant::Granted(row.settings),
            Some(_) => StaticModuleSettingsGrant::Denied,
        }
    }
}

async fn read_settings(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    module_slug: &str,
    read: SettingsRead,
) -> Result<Option<StoredSettings>, PortError> {
    let backend = SupportedBackend::new(db.get_database_backend()).map_err(|_| {
        PortError::unavailable(
            "modules.static_settings_unavailable",
            "Static module settings are temporarily unavailable",
        )
    })?;
    let tenant_keys = crate::backend::sqlite_uuid_keys("?1", "?3");
    let with_schema = matches!(read, SettingsRead::Enablement);
    let schema_column = if with_schema {
        ", t.settings_schema_digest"
    } else {
        ""
    };
    let query = match backend {
        SupportedBackend::Sqlite => {
            format!(
                "WITH identity AS (SELECT COUNT(*) AS parent_count FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys})) \
                 SELECT t.module_slug AS matched_module, t.allowed, t.enabled, CAST(t.settings AS TEXT) AS settings_json{schema_column}, \
                 identity.parent_count, \
                 (t.tenant_id = (SELECT id FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys}) LIMIT 1)) AS matches_parent, \
                 (EXISTS(SELECT 1 FROM tenant_modules WHERE tenant_id COLLATE NOCASE = ?1) AND \
                  EXISTS(SELECT 1 FROM tenant_modules WHERE tenant_id COLLATE NOCASE = ?3)) AS mixed_identity, \
                 EXISTS(SELECT 1 FROM tenant_modules orphan WHERE orphan.tenant_id COLLATE NOCASE IN ({tenant_keys}) AND \
                  NOT EXISTS(SELECT 1 FROM tenant_identity_keys parent WHERE parent.id = orphan.tenant_id)) AS orphaned_identity \
                 FROM identity LEFT JOIN tenant_modules t \
                 ON t.tenant_id COLLATE NOCASE IN ({tenant_keys}) AND t.module_slug = ?2 LIMIT 2"
            )
        }
        SupportedBackend::Postgres => {
            let lock = if matches!(read, SettingsRead::LockedRuntime) {
                " FOR SHARE"
            } else {
                ""
            };
            format!(
                "SELECT t.allowed, t.enabled, t.settings::text AS settings_json{schema_column} FROM tenant_modules t WHERE t.tenant_id = $1 AND t.module_slug = $2 LIMIT 2{lock}"
            )
        }
    };

    let mut values = vec![backend.uuid_value(tenant_id), module_slug.into()];
    if matches!(backend, SupportedBackend::Sqlite) {
        values.push(tenant_id.into());
    }
    let mut rows = db
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            query,
            values,
        ))
        .await
        .map_err(|_| {
            PortError::unavailable(
                "modules.static_settings_unavailable",
                "Static module settings are temporarily unavailable",
            )
        })?;

    if rows.len() > 1 {
        return Err(PortError::invariant_violation(
            "modules.static_settings_ambiguous",
            "Static module settings have conflicting tenant identities",
        ));
    }
    let Some(row) = rows.pop() else {
        return Ok(None);
    };
    if matches!(backend, SupportedBackend::Sqlite)
        && !crate::backend::sqlite_tenant_module_identity(&row).map_err(|_| {
            PortError::invariant_violation(
                "modules.static_settings_ambiguous",
                "Static module settings have conflicting tenant identities",
            )
        })?
    {
        return Ok(None);
    }

    let allowed: bool = row.try_get("", "allowed").map_err(|_| {
        PortError::invariant_violation(
            "modules.static_settings_corrupt",
            "Static module grant is invalid",
        )
    })?;
    let enabled: Option<bool> = row.try_get("", "enabled").map_err(|_| {
        PortError::invariant_violation(
            "modules.static_settings_corrupt",
            "Static module lifecycle state is invalid",
        )
    })?;
    let encoded: String = row.try_get("", "settings_json").map_err(|_| {
        PortError::invariant_violation(
            "modules.static_settings_corrupt",
            "Static module settings state is invalid",
        )
    })?;
    let settings: serde_json::Value = serde_json::from_str(&encoded).map_err(|_| {
        PortError::invariant_violation(
            "modules.static_settings_corrupt",
            "Static module settings JSON is invalid",
        )
    })?;
    if !settings.is_object() {
        return Err(PortError::invariant_violation(
            "modules.static_settings_corrupt",
            "Static module settings must be a JSON object",
        ));
    }

    Ok(Some(StoredSettings {
        allowed,
        enabled,
        settings,
        schema_digest: if with_schema {
            row.try_get("", "settings_schema_digest").map_err(|_| {
                PortError::invariant_violation(
                    "modules.static_settings_corrupt",
                    "Static module schema identity is invalid",
                )
            })?
        } else {
            None
        },
    }))
}

async fn read_settings_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    module_slug: &str,
) -> Result<Option<StoredSettings>, PortError> {
    let backend = SupportedBackend::new(txn.get_database_backend()).map_err(|_| {
        PortError::unavailable(
            "modules.static_settings_unavailable",
            "Static module settings are temporarily unavailable",
        )
    })?;
    let postgres_lock_row = match backend {
        SupportedBackend::Sqlite => false,
        SupportedBackend::Postgres => {
            use rustok_core::module::PostgresModuleSettingsRead;
            match rustok_core::module::admit_postgres_module_settings_read(txn, module_slug)
                .await
                .map_err(|_| {
                    PortError::unavailable(
                        "modules.static_settings_unavailable",
                        "Static module settings are temporarily unavailable",
                    )
                })? {
                PostgresModuleSettingsRead::ReadOnly => false,
                PostgresModuleSettingsRead::Locked => true,
                PostgresModuleSettingsRead::Busy => {
                    return Err(PortError::unavailable(
                        "modules.static_settings_busy",
                        "Static module settings are changing; retry the operation",
                    ));
                }
                PostgresModuleSettingsRead::UnsupportedIsolation => {
                    return Err(PortError::invariant_violation(
                        "modules.static_settings_isolation",
                        "Static settings write admission requires PostgreSQL READ COMMITTED",
                    ));
                }
            }
        }
    };

    let read = if postgres_lock_row {
        SettingsRead::LockedRuntime
    } else {
        SettingsRead::Runtime
    };
    read_settings(txn, tenant_id, module_slug, read).await
}

#[async_trait]
impl StaticModuleSettingsReader for DatabaseStaticModuleSettingsReader {
    async fn settings(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        Ok(
            read_settings(&self.db, tenant_id, module_slug, SettingsRead::Runtime)
                .await?
                .map(StoredSettings::snapshot),
        )
    }

    async fn granted_settings(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<StaticModuleSettingsGrant, PortError> {
        Ok(StoredSettings::grant(
            read_settings(&self.db, tenant_id, module_slug, SettingsRead::Runtime).await?,
        ))
    }
}

#[async_trait]
impl StaticModuleSettingsTransactionReader for DatabaseStaticModuleSettingsReader {
    async fn settings_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        Ok(read_settings_in_tx(txn, tenant_id, module_slug)
            .await?
            .map(StoredSettings::snapshot))
    }

    async fn granted_settings_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<StaticModuleSettingsGrant, PortError> {
        Ok(StoredSettings::grant(
            read_settings_in_tx(txn, tenant_id, module_slug).await?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{ConnectionTrait, Database};

    async fn db() -> DatabaseConnection {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("database");
        db.execute_unprepared("CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL); CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants")
            .await
            .expect("tenant schema");
        db.execute_unprepared(
            "CREATE TABLE tenant_modules (
                allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id TEXT NOT NULL,
                module_slug TEXT NOT NULL,
                enabled BOOLEAN NULL,
                settings TEXT NOT NULL,
                PRIMARY KEY (tenant_id, module_slug)
            )",
        )
        .await
        .expect("schema");
        db.execute_unprepared(
            "CREATE TRIGGER fixture_tenant AFTER INSERT ON tenant_modules BEGIN \
             INSERT OR IGNORE INTO tenants (id) VALUES (NEW.tenant_id); END",
        )
        .await
        .expect("tenant fixture trigger");
        db
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL via RUSTOK_MODULES_TEST_DATABASE_URL"]
    async fn postgres_settings_gate_distinguishes_mutations_and_read_only_snapshots() {
        use sea_orm::{AccessMode, ConnectOptions, DbBackend, IsolationLevel, TransactionTrait};

        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").expect("PostgreSQL test URL");
        let mut options = ConnectOptions::new(url.clone());
        options.max_connections(1);
        let db = Database::connect(options).await.unwrap();
        let other = Database::connect(url).await.unwrap();
        db.execute_unprepared(
            "CREATE TEMP TABLE tenant_modules (
                tenant_id UUID NOT NULL, module_slug TEXT NOT NULL,
                enabled BOOLEAN, allowed BOOLEAN NOT NULL DEFAULT TRUE, settings JSONB NOT NULL,
                PRIMARY KEY (tenant_id, module_slug)
            )",
        )
        .await
        .unwrap();

        let tenant = Uuid::new_v4();
        let slug = format!("forum-test-{}", Uuid::new_v4().simple());
        let reader = DatabaseStaticModuleSettingsReader::new(db.clone());
        let owner_write = other.begin().await.unwrap();
        rustok_core::module::lock_postgres_module_slug_for_write(&owner_write, &slug)
            .await
            .unwrap();

        let write = db
            .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await
            .unwrap();
        let error = reader
            .settings_in_tx(&write, tenant, &slug)
            .await
            .unwrap_err();
        assert_eq!(error.code, "modules.static_settings_busy");
        assert!(error.retryable);
        let grant_error = reader
            .granted_settings_in_tx(&write, tenant, &slug)
            .await
            .unwrap_err();
        assert_eq!(grant_error.code, "modules.static_settings_busy");
        assert!(grant_error.retryable);
        write.rollback().await.unwrap();

        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"INSERT INTO tenant_modules (tenant_id, module_slug, settings)
               VALUES ($1, $2, '{"allow_anonymous_reading":false}'::jsonb)"#,
            [tenant.into(), slug.as_str().into()],
        ))
        .await
        .unwrap();
        let quote_snapshot = db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
            .unwrap();
        let settings = reader
            .settings_in_tx(&quote_snapshot, tenant, &slug)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(settings.settings["allow_anonymous_reading"], false);
        quote_snapshot.commit().await.unwrap();

        let stale_write = db
            .begin_with_config(Some(IsolationLevel::RepeatableRead), None)
            .await
            .unwrap();
        let error = reader
            .settings_in_tx(&stale_write, tenant, &slug)
            .await
            .unwrap_err();
        assert_eq!(error.code, "modules.static_settings_isolation");
        stale_write.rollback().await.unwrap();
        owner_write.commit().await.unwrap();

        let retry = db
            .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await
            .unwrap();
        assert!(
            reader
                .settings_in_tx(&retry, tenant, &slug)
                .await
                .unwrap()
                .is_some()
        );
        retry.commit().await.unwrap();
    }

    #[tokio::test]
    async fn settings_baseline_counts_reads_and_distinguishes_stored_shapes() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let mut db = db().await;
        let tenant = Uuid::new_v4();
        db.execute_unprepared(&format!(
            r#"INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES
            ('{tenant}', 'empty', NULL, '{{}}'),
            ('{tenant}', 'legacy', 0, '{{"unknown":true}}'),
            ('{tenant}', 'broken', 1, '{{'),
            ('{tenant}', 'wrong_shape', 1, '[]')"#
        ))
        .await
        .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        db.set_metric_callback(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        let reader = DatabaseStaticModuleSettingsReader::new(db);
        assert!(reader.settings(tenant, "missing").await.unwrap().is_none());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            reader
                .settings(tenant, "empty")
                .await
                .unwrap()
                .unwrap()
                .settings,
            serde_json::json!({})
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        let legacy = reader.settings(tenant, "legacy").await.unwrap().unwrap();
        assert_eq!(legacy.enabled, Some(false));
        assert_eq!(legacy.settings, serde_json::json!({"unknown": true}));
        for slug in ["broken", "wrong_shape"] {
            assert_eq!(
                reader.settings(tenant, slug).await.unwrap_err().code,
                "modules.static_settings_corrupt"
            );
        }
        assert_eq!(calls.load(Ordering::Relaxed), 5);
    }

    #[tokio::test]
    async fn exact_grant_distinguishes_disabled_intent_denial_and_missing_override() {
        use sea_orm::TransactionTrait;
        let db = db().await;
        let granted = Uuid::new_v4();
        let denied = Uuid::new_v4();
        let absent = Uuid::new_v4();
        db.execute_unprepared(&format!(r#"INSERT INTO tenant_modules (tenant_id, module_slug, allowed, enabled, settings) VALUES
            ('{granted}', 'pages', 1, 0, '{{"builder":{{"enabled":true}}}}'),
            ('{denied}', 'pages', 0, 1, '{{"builder":{{"enabled":true}}}}')"#)).await.unwrap();
        db.execute_unprepared(&format!("INSERT INTO tenants (id) VALUES ('{absent}')"))
            .await
            .unwrap();
        let reader = DatabaseStaticModuleSettingsReader::new(db.clone());
        let expected = serde_json::json!({"builder":{"enabled":true}});
        for tenant in [granted, denied] {
            assert_eq!(
                reader
                    .settings(tenant, "pages")
                    .await
                    .unwrap()
                    .unwrap()
                    .enabled,
                Some(false)
            );
        }
        let txn = db.begin().await.unwrap();
        for (tenant, expected) in [
            (granted, StaticModuleSettingsGrant::Granted(expected)),
            (denied, StaticModuleSettingsGrant::Denied),
            (absent, StaticModuleSettingsGrant::Absent),
        ] {
            // The transaction participant reads its caller's exact connection.
            assert_eq!(
                reader
                    .granted_settings_in_tx(&txn, tenant, "pages")
                    .await
                    .unwrap(),
                expected
            );
        }
        txn.rollback().await.unwrap();
        assert!(matches!(
            reader.granted_settings(granted, "pages").await.unwrap(),
            StaticModuleSettingsGrant::Granted(_)
        ));
        assert_eq!(
            reader.granted_settings(denied, "pages").await.unwrap(),
            StaticModuleSettingsGrant::Denied
        );
        assert_eq!(
            reader.granted_settings(absent, "pages").await.unwrap(),
            StaticModuleSettingsGrant::Absent
        );
    }

    #[tokio::test]
    async fn reader_returns_settings_and_enabled_state_for_exact_tenant_module() {
        let db = db().await;
        let tenant_id = Uuid::new_v4();
        let foreign_tenant_id = Uuid::new_v4();
        db.execute_unprepared(&format!(
            r#"INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES
            ('{tenant_id}', 'seo', 0, '{{"sitemap_enabled":false}}'),
            ('{foreign_tenant_id}', 'seo', 1, '{{"sitemap_enabled":true}}')"#
        ))
        .await
        .expect("rows");

        let reader = DatabaseStaticModuleSettingsReader::new(db);
        let snapshot = reader
            .settings(tenant_id, "seo")
            .await
            .expect("settings read")
            .expect("exact row");

        assert_eq!(snapshot.enabled, Some(false));
        assert_eq!(snapshot.settings["sitemap_enabled"], false);

        let foreign = reader
            .settings(foreign_tenant_id, "seo")
            .await
            .expect("foreign settings read")
            .expect("foreign exact row");
        assert_eq!(foreign.enabled, Some(true));
        assert_eq!(foreign.settings["sitemap_enabled"], true);
    }

    #[tokio::test]
    async fn reader_returns_none_for_missing_module_row() {
        let reader = DatabaseStaticModuleSettingsReader::new(db().await);
        assert!(
            reader
                .settings(Uuid::new_v4(), "missing")
                .await
                .expect("missing read")
                .is_none()
        );
    }

    #[tokio::test]
    async fn readers_handle_uuid_case_and_reject_orphans_and_duplicate_parents() {
        use sea_orm::TransactionTrait;

        let db = db().await;
        let tenant_id = Uuid::parse_str("abcdefab-cdef-4abc-8def-abcdefabcdef").unwrap();
        let uppercase = tenant_id.to_string().to_uppercase();
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?1, 'seo', 0, '{}')",
            vec![uppercase.clone().into()],
        )).await.unwrap();
        let reader = DatabaseStaticModuleSettingsReader::new(db.clone());
        assert_eq!(
            reader
                .settings(tenant_id, "seo")
                .await
                .unwrap()
                .unwrap()
                .enabled,
            Some(false)
        );
        let txn = db.begin().await.unwrap();
        assert_eq!(
            reader
                .settings_in_tx(&txn, tenant_id, "seo")
                .await
                .unwrap()
                .unwrap()
                .enabled,
            Some(false)
        );
        txn.rollback().await.unwrap();

        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?1)",
            vec![tenant_id.into()],
        ))
        .await
        .unwrap();
        assert_eq!(
            reader.settings(tenant_id, "seo").await.unwrap_err().code,
            "modules.static_settings_ambiguous"
        );
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "DELETE FROM tenants WHERE id = ?1",
            vec![tenant_id.into()],
        ))
        .await
        .unwrap();

        db.execute_unprepared("DROP TRIGGER fixture_tenant")
            .await
            .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?1, 'other', 1, '{}')",
            vec![tenant_id.to_string().into()],
        )).await.unwrap();
        assert_eq!(
            reader.settings(tenant_id, "seo").await.unwrap_err().code,
            "modules.static_settings_ambiguous"
        );
        assert_eq!(
            reader
                .settings(tenant_id, "missing")
                .await
                .unwrap_err()
                .code,
            "modules.static_settings_ambiguous"
        );
    }

    #[tokio::test]
    async fn readers_find_all_supported_text_uuid_forms() {
        use sea_orm::TransactionTrait;

        let tenant_id = Uuid::parse_str("abcdefab-cdef-4abc-8def-abcdefabcdef").unwrap();
        for stored in [
            tenant_id.simple().to_string(),
            format!("URN:UUID:{tenant_id}"),
            format!("{{{tenant_id}}}"),
        ] {
            let db = db().await;
            db.execute_raw(Statement::from_sql_and_values(
                sea_orm::DbBackend::Sqlite,
                "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?1, 'seo', 0, '{}')",
                vec![stored.into()],
            )).await.unwrap();
            let reader = DatabaseStaticModuleSettingsReader::new(db.clone());
            assert_eq!(
                reader
                    .settings(tenant_id, "seo")
                    .await
                    .unwrap()
                    .unwrap()
                    .enabled,
                Some(false)
            );
            let txn = db.begin().await.unwrap();
            assert_eq!(
                reader
                    .settings_in_tx(&txn, tenant_id, "seo")
                    .await
                    .unwrap()
                    .unwrap()
                    .enabled,
                Some(false)
            );
            txn.rollback().await.unwrap();
            db.execute_raw(Statement::from_sql_and_values(
                sea_orm::DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![tenant_id.into()],
            ))
            .await
            .unwrap();
            assert_eq!(
                reader.settings(tenant_id, "seo").await.unwrap_err().code,
                "modules.static_settings_ambiguous"
            );
        }
    }

    #[tokio::test]
    async fn readers_accept_native_uuid_and_reject_conflicting_representations() {
        use sea_orm::TransactionTrait;

        let db = db().await;
        let tenant_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?1, 'seo', 1, ?2)",
            vec![tenant_id.into(), r#"{"value":"native"}"#.into()],
        ))
        .await
        .expect("native UUID row");
        let reader = DatabaseStaticModuleSettingsReader::new(db.clone());
        assert_eq!(
            reader
                .settings(tenant_id, "seo")
                .await
                .unwrap()
                .unwrap()
                .settings["value"],
            "native"
        );
        let txn = db.begin().await.unwrap();
        assert_eq!(
            reader
                .settings_in_tx(&txn, tenant_id, "seo")
                .await
                .unwrap()
                .unwrap()
                .settings["value"],
            "native"
        );
        txn.rollback().await.unwrap();

        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?1)",
            vec![tenant_id.to_string().into()],
        ))
        .await
        .unwrap();
        assert_eq!(
            reader.settings(tenant_id, "seo").await.unwrap_err().code,
            "modules.static_settings_ambiguous"
        );
        assert_eq!(
            reader
                .settings(tenant_id, "missing")
                .await
                .unwrap_err()
                .code,
            "modules.static_settings_ambiguous"
        );
        let txn = db.begin().await.unwrap();
        assert_eq!(
            reader
                .settings_in_tx(&txn, tenant_id, "seo")
                .await
                .unwrap_err()
                .code,
            "modules.static_settings_ambiguous"
        );
        txn.rollback().await.unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "DELETE FROM tenants WHERE id = ?1",
            vec![tenant_id.to_string().into()],
        ))
        .await
        .unwrap();

        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?1, 'seo', 0, ?2)",
            vec![tenant_id.to_string().into(), r#"{"value":"text"}"#.into()],
        ))
        .await
        .expect("conflicting text UUID row");
        let error = reader.settings(tenant_id, "seo").await.unwrap_err();
        assert_eq!(error.kind, rustok_api::PortErrorKind::InvariantViolation);
        assert_eq!(error.code, "modules.static_settings_ambiguous");
        let txn = db.begin().await.unwrap();
        let error = reader
            .settings_in_tx(&txn, tenant_id, "seo")
            .await
            .unwrap_err();
        assert_eq!(error.code, "modules.static_settings_ambiguous");
        txn.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn transactional_reader_returns_disabled_state_and_exact_tenant_scope() {
        use sea_orm::TransactionTrait;

        let db = db().await;
        let tenant_id = Uuid::new_v4();
        let foreign_tenant_id = Uuid::new_v4();

        db.execute_unprepared(&format!(
            r#"INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES
            ('{tenant_id}', 'forum', 0, '{{"use_reactions":true}}'),
            ('{foreign_tenant_id}', 'forum', 1, '{{"use_reactions":false}}')"#
        ))
        .await
        .expect("rows");

        let reader = DatabaseStaticModuleSettingsReader::new(db.clone());
        let txn = db.begin().await.expect("transaction");

        let snapshot = reader
            .settings_in_tx(&txn, tenant_id, "forum")
            .await
            .expect("transaction settings read")
            .expect("exact disabled row");
        assert_eq!(snapshot.enabled, Some(false));
        assert_eq!(snapshot.settings["use_reactions"], true);

        let foreign = reader
            .settings_in_tx(&txn, foreign_tenant_id, "forum")
            .await
            .expect("foreign transaction settings read")
            .expect("foreign exact row");
        assert_eq!(foreign.enabled, Some(true));
        assert_eq!(foreign.settings["use_reactions"], false);

        txn.rollback().await.expect("rollback");
    }

    #[tokio::test]
    async fn reader_rejects_corrupt_settings_as_invariant_failure() {
        let db = db().await;
        let tenant_id = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES ('{tenant_id}', 'seo', 1, '[]')"
        ))
        .await
        .expect("row");

        let reader = DatabaseStaticModuleSettingsReader::new(db);
        let error = reader
            .settings(tenant_id, "seo")
            .await
            .expect_err("corrupt settings must fail closed");
        assert_eq!(error.kind, rustok_api::PortErrorKind::InvariantViolation);
    }
}
