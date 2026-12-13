//! Admission shared by the embedded AI writer bindings and the Product reader.

use rustok_api::{
    HostRuntimeContext, Permission, PortError, SharedStaticModuleSettingsReader,
    has_effective_permission, module_policy::SharedModuleEffectivePolicyReader,
};
#[cfg(any(feature = "mod-blog", feature = "mod-product"))]
use rustok_api::{PortActorKind, PortContext};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) enum Integration {
    #[cfg(feature = "mod-blog")]
    Blog,
    #[cfg(feature = "mod-product")]
    Product,
    #[cfg(feature = "mod-media")]
    Media,
}

impl Integration {
    fn declaration(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            #[cfg(feature = "mod-blog")]
            Self::Blog => ("blog", "blog_drafts", "ai.blog_drafts", "ai_blog_connector"),
            #[cfg(feature = "mod-product")]
            Self::Product => (
                "product",
                "product_catalog",
                "ai.product_catalog",
                "ai_product_connector",
            ),
            #[cfg(feature = "mod-media")]
            Self::Media => (
                "media",
                "media_images",
                "ai.media_images",
                "ai_media_connector",
            ),
        }
    }
}

#[derive(Clone)]
pub(super) struct Admission {
    integration: Integration,
    policy: SharedModuleEffectivePolicyReader,
    settings: SharedStaticModuleSettingsReader,
    db: DatabaseConnection,
}

impl Admission {
    pub(super) fn from_host(
        context: &HostRuntimeContext,
        integration: Integration,
    ) -> Option<Self> {
        Some(Self {
            integration,
            policy: context.shared_get()?,
            settings: context.shared_get()?,
            db: context.db_clone(),
        })
    }

    #[cfg(any(feature = "mod-blog", feature = "mod-product"))]
    pub(super) async fn admit_request(
        &self,
        context: &PortContext,
        permissions: &[Permission],
        required: &[Permission],
    ) -> Result<(Uuid, Uuid), PortError> {
        let user = Uuid::parse_str(&context.actor.id)
            .ok()
            .filter(|_| context.actor.kind == PortActorKind::User)
            .ok_or_else(permission_denied)?;
        let tenant = Uuid::parse_str(&context.tenant_id).map_err(|_| {
            PortError::validation(
                "ai_integration.invalid_tenant",
                "A valid tenant is required",
            )
        })?;
        self.admit(tenant, user, permissions, required).await?;
        Ok((tenant, user))
    }

    pub(super) async fn admit(
        &self,
        tenant: Uuid,
        user: Uuid,
        permissions: &[Permission],
        required: &[Permission],
    ) -> Result<(), PortError> {
        let grants_all = |grants: &[Permission]| {
            required
                .iter()
                .all(|permission| has_effective_permission(grants, permission))
        };
        if tenant.is_nil() || user.is_nil() || !grants_all(permissions) {
            return Err(permission_denied());
        }
        let (owner, field, default_key, retired) = self.integration.declaration();
        let unavailable = || {
            PortError::unavailable(
                "ai_integration.disabled",
                "AI integration is unavailable for this tenant",
            )
        };
        let policy = self
            .policy
            .0
            .resolve(tenant)
            .await
            .map_err(|_| unavailable())?;
        if ["ai", owner].into_iter().any(|slug| {
            !policy
                .decisions
                .iter()
                .any(|entry| entry.module_slug == slug && entry.enabled)
        }) {
            return Err(unavailable());
        }

        let composition = rustok_modules::ModuleControlPlane::new(self.db.clone())
            .composition()
            .active_snapshot()
            .await
            .map_err(|_| unavailable())?;
        let manifest = &composition.manifest;
        if manifest["modules"].get(retired).is_some()
            || self.settings.0.settings(tenant, retired).await?.is_some()
        {
            return Err(PortError::unavailable(
                "ai_integration.transition_required",
                "A retired AI integration still requires reconciliation",
            ));
        }
        if !manifest["modules"]["ai"].is_object() || !manifest["modules"][owner].is_object() {
            return Err(unavailable());
        }
        let defaults = &manifest["settings"]["integration_defaults"];
        let invalid = || {
            PortError::unavailable(
                "ai_integration.settings_invalid",
                "AI integration settings are invalid",
            )
        };
        if !defaults.is_null() && !defaults.is_object() {
            return Err(invalid());
        }
        let inherited = match defaults.get(default_key) {
            None => false,
            Some(value) => value.as_bool().ok_or_else(invalid)?,
        };
        let settings = self.settings.0.settings(tenant, "ai").await?;
        let values = settings
            .as_ref()
            .map(|row| row.settings.as_object().ok_or_else(invalid))
            .transpose()?;
        let enabled = match values.and_then(|fields| fields.get(field)) {
            None => inherited,
            Some(value) => match value.as_str() {
                Some("inherit") => inherited,
                Some("enabled") => true,
                Some("disabled") => false,
                _ => return Err(invalid()),
            },
        };
        if !enabled {
            return Err(unavailable());
        }

        let current = rustok_rbac::resolve_persisted_permissions_on(&self.db, &tenant, &user)
            .await
            .map_err(|_| {
                PortError::unavailable(
                    "ai_integration.grants_unavailable",
                    "Current grants are unavailable",
                )
            })?;
        if !grants_all(&current) {
            return Err(permission_denied());
        }
        Ok(())
    }
}

fn permission_denied() -> PortError {
    PortError::forbidden(
        "ai_integration.permission_denied",
        "Integration permissions are required",
    )
}

#[cfg(test)]
pub(super) mod fixtures {
    use super::*;
    use sea_orm::{ConnectionTrait, DbBackend, Statement, Value};

    pub(crate) async fn execute(
        db: &DatabaseConnection,
        sql: &str,
        values: impl IntoIterator<Item = Value>,
    ) {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            sql,
            values,
        ))
        .await
        .unwrap();
    }

    pub(crate) async fn prepare(db: &DatabaseConnection, owner: &str, key: &str) {
        db.execute_unprepared(
            "CREATE TABLE IF NOT EXISTS users (id UUID PRIMARY KEY, tenant_id UUID NOT NULL);
             CREATE TABLE IF NOT EXISTS roles (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, slug TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS user_roles (user_id UUID NOT NULL, role_id UUID NOT NULL);
             CREATE TABLE role_permissions (role_id UUID, permission_id UUID);
             CREATE TABLE permissions (id UUID, tenant_id UUID, resource TEXT, action TEXT);
             CREATE TABLE tenant_identity_keys (id UUID PRIMARY KEY);
             CREATE TABLE tenant_modules (tenant_id UUID, module_slug TEXT, enabled BOOLEAN, settings TEXT);
             CREATE TABLE platform_state (id TEXT PRIMARY KEY, revision INTEGER, manifest_json TEXT,
               manifest_hash TEXT, updated_by TEXT, created_at TEXT, updated_at TEXT)",
        ).await.unwrap();
        let mut manifest = serde_json::json!({"modules": {"ai": {}}, "settings": {
            "integration_defaults": { (key): true }
        }});
        manifest["modules"][owner] = serde_json::json!({});
        rustok_modules::ModuleControlPlane::new(db.clone())
            .composition()
            .ensure_active_snapshot(&manifest, "test")
            .await
            .unwrap();
    }

    pub(crate) async fn grant(
        db: &DatabaseConnection,
        tenant: Uuid,
        user: Uuid,
        role: &str,
        permissions: &[Permission],
    ) {
        execute(
            db,
            "INSERT OR IGNORE INTO tenant_identity_keys VALUES (?)",
            [tenant.into()],
        )
        .await;
        execute(
            db,
            "INSERT OR IGNORE INTO users VALUES (?, ?)",
            [user.into(), tenant.into()],
        )
        .await;
        let role_id = Uuid::new_v4();
        execute(
            db,
            "INSERT INTO roles VALUES (?, ?, ?)",
            [role_id.into(), tenant.into(), role.into()],
        )
        .await;
        execute(
            db,
            "INSERT INTO user_roles VALUES (?, ?)",
            [user.into(), role_id.into()],
        )
        .await;
        for permission in permissions {
            let id = Uuid::new_v4();
            execute(
                db,
                "INSERT INTO permissions VALUES (?, ?, ?, ?)",
                [
                    id.into(),
                    tenant.into(),
                    permission.resource.to_string().into(),
                    permission.action.to_string().into(),
                ],
            )
            .await;
            execute(
                db,
                "INSERT INTO role_permissions VALUES (?, ?)",
                [role_id.into(), id.into()],
            )
            .await;
        }
    }

    pub(crate) fn settings(db: &DatabaseConnection) -> SharedStaticModuleSettingsReader {
        rustok_modules::DatabaseStaticModuleSettingsReader::shared(db.clone())
    }

    pub(crate) async fn set_intent(
        db: &DatabaseConnection,
        tenant: Uuid,
        field: &str,
        intent: &str,
    ) {
        execute(
            db,
            "DELETE FROM tenant_modules WHERE tenant_id = ? AND module_slug = 'ai'",
            [tenant.into()],
        )
        .await;
        execute(
            db,
            "INSERT INTO tenant_modules VALUES (?, 'ai', NULL, ?)",
            [
                tenant.into(),
                serde_json::json!({(field): intent}).to_string().into(),
            ],
        )
        .await;
    }
}
