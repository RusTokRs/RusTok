use std::{
    any::{Any, TypeId},
    collections::HashMap,
    sync::Arc,
};

use sea_orm::DatabaseConnection;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, Statement};
use uuid::Uuid;

use crate::module_lifecycle::{StaticModuleSettingsGrant, StaticModuleSettingsSnapshot};
use crate::ports::PortError;
use async_trait::async_trait;

/// Transaction-aware owner port for static/native tenant-module settings.
///
/// This runtime-only seam accepts the caller-owned SeaORM transaction so a
/// settings decision remains atomic with the domain mutation that consumes it.
/// PostgreSQL writes must use READ COMMITTED; on contention retry the whole
/// operation. Read-only callers use their existing transaction snapshot.
#[async_trait]
pub trait StaticModuleSettingsTransactionReader: Send + Sync {
    async fn settings_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError>;

    /// Read feature settings independently of lifecycle intent. Providers that
    /// only know effective enablement cannot safely infer a grant.
    async fn granted_settings_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _module_slug: &str,
    ) -> Result<StaticModuleSettingsGrant, PortError> {
        Err(PortError::unavailable(
            "modules.static_grant_unavailable",
            "Exact module grant is unavailable",
        ))
    }
}

/// Shared transaction-aware static settings reader published by the host.
#[derive(Clone)]
pub struct SharedStaticModuleSettingsTransactionReader(
    pub std::sync::Arc<dyn StaticModuleSettingsTransactionReader>,
);

impl std::fmt::Debug for SharedStaticModuleSettingsTransactionReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedStaticModuleSettingsTransactionReader")
            .finish()
    }
}

impl SharedStaticModuleSettingsTransactionReader {
    pub async fn settings_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        self.0.settings_in_tx(txn, tenant_id, module_slug).await
    }

    pub async fn granted_settings_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<StaticModuleSettingsGrant, PortError> {
        self.0
            .granted_settings_in_tx(txn, tenant_id, module_slug)
            .await
    }
}

/// Returns whether an optional module is explicitly enabled for the tenant
/// snapshot that owns the current request. A row without recorded enablement
/// intent (NULL) does not count as enabled: optional modules are off until
/// the tenant explicitly enables them.
///
/// This checks the stored override and tenant grant. Host-backed
/// GraphQL consults the Modules owner's policy instead; this raw check does not
/// account for deployment defaults, dependencies, channels, or maintenance.
pub async fn is_tenant_module_enabled(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    module_slug: &str,
) -> Result<bool, DbErr> {
    let backend = db.get_database_backend();
    let query = match backend {
        sea_orm::DbBackend::Sqlite => {
            "SELECT 1 FROM tenant_modules WHERE (tenant_id = ?1 OR tenant_id = ?2) AND module_slug = ?3 AND allowed = 1 AND enabled = 1 LIMIT 1"
        }
        _ => {
            "SELECT 1 FROM tenant_modules WHERE tenant_id = $1 AND module_slug = $2 AND allowed = TRUE AND enabled = true LIMIT 1"
        }
    };

    let values = match backend {
        sea_orm::DbBackend::Sqlite => {
            vec![
                tenant_id.to_string().into(),
                tenant_id.into(),
                module_slug.into(),
            ]
        }
        _ => {
            vec![tenant_id.into(), module_slug.into()]
        }
    };

    db.query_one_raw(Statement::from_sql_and_values(backend, query, values))
        .await
        .map(|row| row.is_some())
}

/// Returns the settings snapshot for one exact tenant module that is not
/// explicitly disabled, while participating in a caller-owned transaction.
/// A granted row without recorded enablement intent (NULL) exposes
/// its settings. An explicit disable or grant denial hides them.
///
/// PostgreSQL and MySQL use a shared row lock so a domain transaction cannot
/// decide on stale module intent while lifecycle state is being changed.
pub async fn tenant_module_settings_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    module_slug: &str,
) -> Result<Option<serde_json::Value>, DbErr> {
    let backend = txn.get_database_backend();
    let query = match backend {
        sea_orm::DbBackend::Sqlite => {
            "SELECT CAST(settings AS TEXT) AS settings_json FROM tenant_modules WHERE (tenant_id = ?1 OR tenant_id = ?2) AND module_slug = ?3 AND allowed = 1 AND enabled IS NOT 0 LIMIT 1"
        }
        sea_orm::DbBackend::Postgres => {
            "SELECT settings::text AS settings_json FROM tenant_modules WHERE tenant_id = $1 AND module_slug = $2 AND allowed IS TRUE AND enabled IS NOT FALSE LIMIT 1 FOR SHARE"
        }
        sea_orm::DbBackend::MySql => {
            "SELECT CAST(settings AS CHAR) AS settings_json FROM tenant_modules WHERE tenant_id = ? AND module_slug = ? AND allowed IS TRUE AND enabled IS NOT FALSE LIMIT 1 FOR SHARE"
        }
        _ => {
            return Err(DbErr::Custom(format!(
                "tenant module settings transaction read is unsupported for {backend:?}"
            )));
        }
    };

    let values = match backend {
        sea_orm::DbBackend::Sqlite => {
            vec![
                tenant_id.to_string().into(),
                tenant_id.into(),
                module_slug.into(),
            ]
        }
        _ => {
            vec![tenant_id.into(), module_slug.into()]
        }
    };

    let Some(row) = txn
        .query_one_raw(Statement::from_sql_and_values(backend, query, values))
        .await?
    else {
        return Ok(None);
    };

    let encoded: String = row.try_get("", "settings_json")?;
    serde_json::from_str(&encoded).map(Some).map_err(|error| {
        DbErr::Custom(format!(
            "tenant module `{module_slug}` settings are not valid JSON: {error}"
        ))
    })
}

/// Returns the settings snapshot for one exact tenant module that is not
/// explicitly disabled.
///
/// This is the read-only counterpart to [`is_tenant_module_enabled`]. Internal
/// GraphQL and native server-function adapters can consume the same persisted
/// tenant-module control-plane snapshot without importing tenant persistence
/// entities or inventing a parallel settings store. The caller must supply the
/// tenant id from a trusted request context; this helper only applies the exact
/// tenant/module/not-disabled-row lookup. Explicitly disabled or missing rows
/// return `None`; a row without recorded intent (NULL) exposes its settings.
pub async fn tenant_module_settings(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    module_slug: &str,
) -> Result<Option<serde_json::Value>, DbErr> {
    let backend = db.get_database_backend();
    let query = match backend {
        sea_orm::DbBackend::Sqlite => {
            "SELECT CAST(settings AS TEXT) AS settings_json FROM tenant_modules WHERE (tenant_id = ?1 OR tenant_id = ?2) AND module_slug = ?3 AND allowed = 1 AND enabled IS NOT 0 LIMIT 1"
        }
        sea_orm::DbBackend::Postgres => {
            "SELECT settings::text AS settings_json FROM tenant_modules WHERE tenant_id = $1 AND module_slug = $2 AND allowed IS TRUE AND enabled IS NOT FALSE LIMIT 1"
        }
        _ => {
            "SELECT CAST(settings AS CHAR) AS settings_json FROM tenant_modules WHERE tenant_id = ? AND module_slug = ? AND allowed IS TRUE AND enabled IS NOT FALSE LIMIT 1"
        }
    };

    let values = match backend {
        sea_orm::DbBackend::Sqlite => {
            vec![
                tenant_id.to_string().into(),
                tenant_id.into(),
                module_slug.into(),
            ]
        }
        _ => {
            vec![tenant_id.into(), module_slug.into()]
        }
    };

    let Some(row) = db
        .query_one_raw(Statement::from_sql_and_values(backend, query, values))
        .await?
    else {
        return Ok(None);
    };
    let encoded: String = row.try_get("", "settings_json")?;
    serde_json::from_str(&encoded).map(Some).map_err(|error| {
        DbErr::Custom(format!(
            "tenant module `{module_slug}` settings are not valid JSON: {error}"
        ))
    })
}

#[derive(Clone)]
pub struct HostRuntimeContext {
    db: DatabaseConnection,
    shared_values: Arc<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl std::fmt::Debug for HostRuntimeContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostRuntimeContext")
            .field("db_backend", &self.db.get_database_backend())
            .field("shared_values_count", &self.shared_values.len())
            .finish()
    }
}

impl HostRuntimeContext {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            shared_values: Arc::new(HashMap::new()),
        }
    }

    pub fn db(&self) -> &DatabaseConnection {
        &self.db
    }

    pub fn db_clone(&self) -> DatabaseConnection {
        self.db.clone()
    }

    pub fn with_shared_value<T>(mut self, value: T) -> Self
    where
        T: 'static + Send + Sync,
    {
        let mut shared_values = (*self.shared_values).clone();
        shared_values.insert(TypeId::of::<T>(), Arc::new(value));
        self.shared_values = Arc::new(shared_values);
        self
    }

    /// Adds typed values published by a module runtime extension registry.
    ///
    /// This remains a neutral platform seam: hosts transfer every registered
    /// value without importing capability-specific types. Existing host values
    /// win so deployments retain ownership of their infrastructure handles.
    pub fn with_extension_values(
        mut self,
        values: impl IntoIterator<Item = (TypeId, Arc<dyn Any + Send + Sync>)>,
    ) -> Self {
        let mut shared_values = (*self.shared_values).clone();
        for (type_id, value) in values {
            shared_values.entry(type_id).or_insert(value);
        }
        self.shared_values = Arc::new(shared_values);
        self
    }

    pub fn shared_get<T>(&self) -> Option<T>
    where
        T: 'static + Send + Sync + Clone,
    {
        self.shared_values
            .get(&TypeId::of::<T>())
            .and_then(|value| value.downcast_ref::<T>())
            .cloned()
    }
}

#[cfg(all(test, feature = "runtime"))]
mod tests {
    use super::*;
    use sea_orm::{Database, TransactionTrait};

    async fn runtime_module_db() -> DatabaseConnection {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("runtime module evidence SQLite should connect");
        db.execute_unprepared(
            r#"
CREATE TABLE tenant_modules (
    allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id TEXT NOT NULL,
    module_slug TEXT NOT NULL,
    enabled INTEGER NULL,
    settings TEXT NOT NULL DEFAULT '{}',
    PRIMARY KEY (tenant_id, module_slug)
);
"#,
        )
        .await
        .expect("tenant_modules evidence table should create");
        db
    }

    #[tokio::test]
    async fn tenant_module_enablement_is_exact_and_fail_closed() {
        let db = runtime_module_db().await;
        let tenant_id = Uuid::new_v4();
        let foreign_tenant_id = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled) VALUES \
             ('{tenant_id}', 'forum', 1), \
             ('{tenant_id}', 'pages', 0), \
             ('{foreign_tenant_id}', 'forum', 1)"
        ))
        .await
        .expect("tenant module evidence rows should insert");

        assert!(
            is_tenant_module_enabled(&db, tenant_id, "forum")
                .await
                .expect("enabled Forum lookup should succeed")
        );
        assert!(
            !is_tenant_module_enabled(&db, tenant_id, "pages")
                .await
                .expect("disabled module lookup should succeed")
        );
        assert!(
            !is_tenant_module_enabled(&db, Uuid::new_v4(), "forum")
                .await
                .expect("foreign tenant lookup should succeed")
        );
        assert!(
            !is_tenant_module_enabled(&db, tenant_id, "missing")
                .await
                .expect("missing module lookup should succeed")
        );
    }

    #[tokio::test]
    async fn tenant_module_settings_in_tx_uses_the_exact_tenant_and_enabled_row() {
        let db = runtime_module_db().await;
        let tenant_id = Uuid::new_v4();
        let foreign_tenant_id = Uuid::new_v4();
        db.execute_unprepared(&format!(
            r#"INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES
             ('{tenant_id}', 'forum', 1, '{{"use_reactions":true}}'),
             ('{tenant_id}', 'forum-disabled', 0, '{{"use_reactions":true}}'),
             ('{tenant_id}', 'forum-inherited', NULL, '{{"use_reactions":true}}'),
             ('{foreign_tenant_id}', 'forum', 1, '{{"use_reactions":false}}')"#
        ))
        .await
        .expect("transaction settings evidence rows should insert");

        let txn = db.begin().await.expect("transaction should begin");
        assert_eq!(
            tenant_module_settings_in_tx(&txn, tenant_id, "forum")
                .await
                .expect("transaction settings lookup should succeed")
                .expect("enabled exact row should be visible")["use_reactions"],
            true
        );
        assert!(
            tenant_module_settings_in_tx(&txn, tenant_id, "forum-disabled")
                .await
                .expect("disabled settings lookup should succeed")
                .is_none()
        );
        // A row without recorded intent still exposes its settings.
        assert_eq!(
            tenant_module_settings_in_tx(&txn, tenant_id, "forum-inherited")
                .await
                .expect("inherited settings lookup should succeed")
                .expect("row without intent should be visible")["use_reactions"],
            true
        );
        assert_eq!(
            tenant_module_settings_in_tx(&txn, foreign_tenant_id, "forum")
                .await
                .expect("foreign tenant settings lookup should succeed")
                .expect("foreign tenant row should be visible")["use_reactions"],
            false
        );
        txn.rollback().await.expect("transaction rollback");

        // ... but does not count as explicitly enabled.
        assert!(
            !is_tenant_module_enabled(&db, tenant_id, "forum-inherited")
                .await
                .expect("inherited enablement lookup should succeed")
        );
    }

    #[tokio::test]
    async fn tenant_module_settings_returns_only_the_exact_enabled_row() {
        let db = runtime_module_db().await;
        let tenant_id = Uuid::new_v4();
        let foreign_tenant_id = Uuid::new_v4();
        db.execute_unprepared(&format!(
            r#"INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES
             ('{tenant_id}', 'pages', 1, '{{"builder":{{"enabled":false,"preview":{{"enabled":false}},"properties":{{"enabled":true}},"publish":{{"enabled":false}}}}}}'),
             ('{tenant_id}', 'forum', 0, '{{"builder":{{"enabled":true}}}}'),
             ('{foreign_tenant_id}', 'pages', 1, '{{"builder":{{"enabled":true}}}}')"#
        ))
        .await
        .expect("tenant module settings evidence rows should insert");

        let settings = tenant_module_settings(&db, tenant_id, "pages")
            .await
            .expect("enabled Pages settings lookup should succeed")
            .expect("enabled Pages row should expose settings");
        assert_eq!(settings["builder"]["enabled"], false);
        assert_eq!(settings["builder"]["preview"]["enabled"], false);
        assert_eq!(settings["builder"]["properties"]["enabled"], true);
        assert_eq!(settings["builder"]["publish"]["enabled"], false);

        let other_tenant_settings = tenant_module_settings(&db, foreign_tenant_id, "pages")
            .await
            .expect("other exact tenant Pages lookup should succeed")
            .expect("other exact enabled Pages row should expose its own settings");
        assert_eq!(other_tenant_settings["builder"]["enabled"], true);

        assert_eq!(
            tenant_module_settings(&db, tenant_id, "forum")
                .await
                .expect("disabled Forum settings lookup should succeed"),
            None
        );
        assert_eq!(
            tenant_module_settings(&db, tenant_id, "missing")
                .await
                .expect("missing module settings lookup should succeed"),
            None
        );
    }
}
