//! Admission shared by the embedded AI writer bindings and the Product reader.

pub(super) use rustok_ai::ports::integration::AiIntegration as Integration;
use rustok_api::{
    HostRuntimeContext, Permission, PortError, SharedStaticModuleSettingsReader,
    has_effective_permission,
    module_policy::{SharedActiveModuleCompositionReader, SharedModuleEffectivePolicyReader},
    tenant_rbac::{PersistedUserAuthority, SharedPersistedUserAuthorityReader},
};
#[cfg(any(feature = "mod-blog", feature = "mod-product"))]
use rustok_api::{PortActorKind, PortContext};
use uuid::Uuid;

#[derive(Clone)]
pub(super) struct Admission {
    integration: Integration,
    policy: SharedModuleEffectivePolicyReader,
    composition: SharedActiveModuleCompositionReader,
    settings: SharedStaticModuleSettingsReader,
    authority: SharedPersistedUserAuthorityReader,
}

impl Admission {
    pub(super) fn from_host(
        context: &HostRuntimeContext,
        integration: Integration,
    ) -> Option<Self> {
        Some(Self {
            integration,
            policy: context.shared_get()?,
            composition: context.shared_get()?,
            settings: context.shared_get()?,
            authority: context.shared_get()?,
        })
    }

    #[cfg(feature = "mod-product")]
    pub(super) async fn admit_request(
        &self,
        context: &PortContext,
        permissions: &[Permission],
        required: &[Permission],
    ) -> Result<(Uuid, Uuid), PortError> {
        let (tenant, user) = request_scope(context)?;
        self.authorize(tenant, user, permissions, required, false)
            .await?;
        Ok((tenant, user))
    }

    #[cfg(feature = "mod-blog")]
    pub(super) async fn admit_request_with_role(
        &self,
        context: &PortContext,
        permissions: &[Permission],
        required: &[Permission],
    ) -> Result<String, PortError> {
        let (tenant, user) = request_scope(context)?;
        self.authorize(tenant, user, permissions, required, true)
            .await?
            .role_slug
            .ok_or_else(blog_scope_unavailable)
    }

    #[cfg(feature = "mod-media")]
    pub(super) async fn admit(
        &self,
        tenant: Uuid,
        user: Uuid,
        permissions: &[Permission],
        required: &[Permission],
    ) -> Result<(), PortError> {
        self.authorize(tenant, user, permissions, required, false)
            .await
            .map(|_| ())
    }

    async fn authorize(
        &self,
        tenant: Uuid,
        user: Uuid,
        permissions: &[Permission],
        required: &[Permission],
        include_role: bool,
    ) -> Result<PersistedUserAuthority, PortError> {
        let grants_all = |grants: &[Permission]| {
            required
                .iter()
                .all(|permission| has_effective_permission(grants, permission))
        };
        if tenant.is_nil() || user.is_nil() || !grants_all(permissions) {
            return Err(permission_denied());
        }
        let (owner, retired, default_key) = self.integration.composition_keys();
        let unavailable = || {
            PortError::unavailable(
                "ai_integration.disabled",
                "AI integration is unavailable for this tenant",
            )
        };
        let transition = || {
            PortError::unavailable(
                "ai_integration.transition_required",
                "A retired AI integration still requires reconciliation",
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

        let profile = self
            .composition
            .0
            .integration_profile(owner, retired, default_key)
            .await;
        let profile = match profile {
            Ok(profile) => profile,
            Err(error) if error.code == "modules.integration_defaults_invalid" => {
                // Preserve the unresolved-installation gate even when the defaults are malformed.
                if self.settings.0.settings(tenant, retired).await?.is_some() {
                    return Err(transition());
                }
                return Err(PortError::unavailable(
                    "ai_integration.settings_invalid",
                    "AI integration settings are invalid",
                ));
            }
            Err(_) => return Err(unavailable()),
        };
        if profile.retired_selected || self.settings.0.settings(tenant, retired).await?.is_some() {
            return Err(transition());
        }
        if !profile.ai_selected || !profile.owner_selected {
            return Err(unavailable());
        }
        let settings = self.settings.0.settings(tenant, "ai").await?;
        if !self.integration.enabled(
            settings.as_ref().map(|row| &row.settings),
            profile.default_enabled.unwrap_or(false),
        )? {
            return Err(unavailable());
        }

        let current = self
            .authority
            .0
            .read(tenant, user, include_role)
            .await
            .map_err(|error| {
                #[cfg(feature = "mod-blog")]
                if include_role && error.code == "rbac.persisted_role_unavailable" {
                    return blog_scope_unavailable();
                }
                let _ = error;
                PortError::unavailable(
                    "ai_integration.grants_unavailable",
                    "Current grants are unavailable",
                )
            })?;
        if !grants_all(&current.permissions) {
            return Err(permission_denied());
        }
        Ok(current)
    }
}

#[cfg(any(feature = "mod-blog", feature = "mod-product"))]
fn request_scope(context: &PortContext) -> Result<(Uuid, Uuid), PortError> {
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
    Ok((tenant, user))
}

#[cfg(feature = "mod-blog")]
fn blog_scope_unavailable() -> PortError {
    PortError::unavailable(
        "blog.editorial_scope_unavailable",
        "Blog scope is unavailable",
    )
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
    use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, Value};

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
            "CREATE TABLE IF NOT EXISTS tenants (id UUID PRIMARY KEY, is_active BOOLEAN NOT NULL DEFAULT TRUE);
             CREATE TABLE IF NOT EXISTS users (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, status TEXT NOT NULL DEFAULT 'active');
             CREATE TABLE IF NOT EXISTS roles (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, slug TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS user_roles (user_id UUID NOT NULL, role_id UUID NOT NULL);
             CREATE TABLE role_permissions (role_id UUID, permission_id UUID);
             CREATE TABLE permissions (id UUID, tenant_id UUID, resource TEXT, action TEXT);
             CREATE TABLE tenant_identity_keys (id UUID PRIMARY KEY);
             CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id UUID, module_slug TEXT, enabled BOOLEAN, settings TEXT);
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
            "INSERT OR IGNORE INTO tenants (id) VALUES (?)",
            [tenant.into()],
        )
        .await;
        execute(
            db,
            "INSERT OR IGNORE INTO tenant_identity_keys VALUES (?)",
            [tenant.into()],
        )
        .await;
        execute(
            db,
            "INSERT OR IGNORE INTO users (id, tenant_id) VALUES (?, ?)",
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

    pub(crate) fn owner_readers(
        host: HostRuntimeContext,
        db: &DatabaseConnection,
    ) -> HostRuntimeContext {
        host.with_shared_value(rustok_modules::DatabaseStaticModuleSettingsReader::shared(
            db.clone(),
        ))
        .with_shared_value(
            rustok_modules::DatabaseActiveModuleCompositionReader::shared(db.clone()),
        )
        .with_shared_value(rustok_rbac::DatabasePersistedUserAuthorityReader::shared(
            db.clone(),
        ))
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
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?, 'ai', NULL, ?)",
            [
                tenant.into(),
                serde_json::json!({(field): intent}).to_string().into(),
            ],
        )
        .await;
    }
}
