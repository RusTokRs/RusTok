use std::fmt::Display;
use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{
    AuthContext, Permission, PortError, SharedStaticModuleSettingsAdminReader,
    StaticModuleSettingsAdminReader, StaticTenantModuleView, TenantContext,
    has_effective_permission,
};
use rustok_core::ModuleRegistry;
use rustok_modules::{ModuleControlPlane, ModuleLifecycleDbWriterError};
use sea_orm::DatabaseConnection;

use crate::modules::ManifestManager;
use crate::services::platform_composition::PlatformCompositionService;
use crate::services::rbac_service::RbacService;

/// Host composition requirements for fields integrating Pages with another module.
pub(crate) fn required_modules_for_setting(
    module_slug: &str,
    key: &str,
) -> &'static [&'static str] {
    match (module_slug, key) {
        ("pages", "storefront_category_layout_page_id")
        | ("commerce", "storefront_home_page_id") => &["pages", "commerce", "product"],
        ("commerce", "storefront_shop_urls") => &["commerce", "product"],
        ("blog", "storefront_home_page_id") => &["pages", "blog"],
        ("forum", "storefront_home_page_id") => &["pages", "forum"],
        _ => &[],
    }
}

pub(crate) struct ServerStaticModuleSettingsAdminReader {
    db: DatabaseConnection,
    registry: ModuleRegistry,
}

impl ServerStaticModuleSettingsAdminReader {
    pub(crate) fn new(db: DatabaseConnection, registry: ModuleRegistry) -> Self {
        Self { db, registry }
    }

    pub(crate) fn shared(
        db: DatabaseConnection,
        registry: ModuleRegistry,
    ) -> SharedStaticModuleSettingsAdminReader {
        SharedStaticModuleSettingsAdminReader(Arc::new(Self::new(db, registry)))
    }
}

#[async_trait]
impl StaticModuleSettingsAdminReader for ServerStaticModuleSettingsAdminReader {
    async fn read(
        &self,
        tenant: &TenantContext,
        auth: &AuthContext,
        module_slug: &str,
    ) -> Result<StaticTenantModuleView, PortError> {
        if !tenant.is_active
            || tenant.id.is_nil()
            || auth.user_id.is_nil()
            || auth.tenant_id != tenant.id
            || !has_effective_permission(&auth.permissions, &Permission::MODULES_MANAGE)
            || !RbacService::has_permission(
                &self.db,
                &tenant.id,
                &auth.user_id,
                &Permission::MODULES_MANAGE,
            )
            .await
            .map_err(unavailable)?
        {
            return Err(PortError::forbidden(
                "PERMISSION_DENIED",
                "Module settings require modules:manage",
            ));
        }
        if !rustok_api::is_valid_module_slug(module_slug) {
            return Err(PortError::validation(
                "BAD_USER_INPUT",
                "Invalid module slug",
            ));
        }

        self.read_view(tenant.id, module_slug).await
    }
}

impl ServerStaticModuleSettingsAdminReader {
    async fn read_view(
        &self,
        tenant_id: uuid::Uuid,
        module_slug: &str,
    ) -> Result<StaticTenantModuleView, PortError> {
        let manifest = PlatformCompositionService::active_manifest(&self.db)
            .await
            .map_err(unavailable)?;
        if !manifest.modules.contains_key(module_slug) {
            return Err(PortError::not_found("NOT_FOUND", "Static module not found"));
        }
        let co_requisites =
            ManifestManager::module_policy_corequisites(&manifest).map_err(unavailable)?;
        ModuleControlPlane::new(self.db.clone())
            .lifecycle(&self.registry, manifest.settings.default_enabled)
            .with_corequisites(co_requisites)
            .static_tenant_module_view(tenant_id, module_slug)
            .await
            .map_err(|error| match error {
                ModuleLifecycleDbWriterError::UnknownModule(_)
                | ModuleLifecycleDbWriterError::ArtifactSettings { .. } => {
                    PortError::not_found("NOT_FOUND", "Static module not found")
                }
                other => unavailable(other),
            })
    }
}

#[cfg(feature = "mod-seo")]
pub(crate) struct ServerSeoDefaultsAdminWriter {
    settings: ServerStaticModuleSettingsAdminReader,
    events: rustok_core::events::TransactionalEventBus,
}

#[cfg(feature = "mod-seo")]
impl ServerSeoDefaultsAdminWriter {
    pub(crate) fn shared(
        db: DatabaseConnection,
        registry: ModuleRegistry,
        events: rustok_core::events::TransactionalEventBus,
    ) -> rustok_seo::SharedSeoDefaultsAdminWriter {
        rustok_seo::SharedSeoDefaultsAdminWriter(Arc::new(Self {
            settings: ServerStaticModuleSettingsAdminReader::new(db, registry),
            events,
        }))
    }
}

#[cfg(feature = "mod-seo")]
#[async_trait]
impl rustok_seo::SeoDefaultsAdminWriter for ServerSeoDefaultsAdminWriter {
    async fn save_defaults(
        &self,
        tenant: &TenantContext,
        auth: &AuthContext,
        input: rustok_seo::SeoModuleSettings,
    ) -> Result<rustok_seo::SeoModuleSettings, PortError> {
        use crate::services::module_lifecycle::{
            ModuleLifecycleService, UpdateModuleSettingsError,
        };
        use rustok_modules::ModuleCommandContext;
        use rustok_seo::SeoSettingsService;

        let permission = Permission::SEO_UPDATE;
        if !tenant.is_active
            || tenant.id.is_nil()
            || auth.user_id.is_nil()
            || auth.tenant_id != tenant.id
            || !rustok_api::has_effective_permission(&auth.permissions, &permission)
            || !RbacService::has_permission(
                &self.settings.db,
                &tenant.id,
                &auth.user_id,
                &permission,
            )
            .await
            .map_err(unavailable)?
        {
            return Err(PortError::forbidden(
                "PERMISSION_DENIED",
                "SEO settings access denied",
            ));
        }

        // Module identity is fixed by the capability, never by form data.
        let current = self.settings.read_view(tenant.id, "seo").await?;
        let expected_revision = u64::try_from(current.revision).map_err(unavailable)?;
        let raw = serde_json::from_str(&current.settings).map_err(unavailable)?;
        let settings = SeoSettingsService::apply_admin_defaults(raw, input).map_err(|error| {
            tracing::warn!(error = %error, "SEO defaults did not produce valid settings");
            PortError::validation("BAD_USER_INPUT", "Invalid SEO settings")
        })?;
        let key = rustok_core::generate_id();
        let trace_id = rustok_telemetry::current_trace_id()
            .filter(|trace_id| !trace_id.trim().is_empty())
            .unwrap_or_else(|| format!("seo-admin:{key}"));
        let result = ModuleLifecycleService::update_module_settings(
            &self.settings.db,
            Arc::new(self.events.clone()),
            &self.settings.registry,
            tenant.id,
            "seo",
            settings,
            ModuleCommandContext {
                actor_id: auth.user_id,
                tenant_id: Some(tenant.id),
                trace_id,
                correlation_id: key,
                idempotency_key: key,
            },
            expected_revision,
        )
        .await
        .map_err(|error| match error {
            UpdateModuleSettingsError::RevisionConflict { .. }
            | UpdateModuleSettingsError::RevisionConflictRecorded
            | UpdateModuleSettingsError::SettingsSnapshotConflict
            | UpdateModuleSettingsError::OperationInProgress => PortError::conflict(
                "MODULE_SETTINGS_CONFLICT",
                "SEO module settings or lifecycle changed. Reload before saving again.",
            ),
            UpdateModuleSettingsError::InvalidSettings
            | UpdateModuleSettingsError::Validation(_) => {
                PortError::validation("BAD_USER_INPUT", "Invalid SEO settings")
            }
            error => unavailable(error),
        })?;

        // Return the actual committed command result, not a second read which
        // could already contain another operator's settings.
        SeoSettingsService::decode_settings(result.settings).map_err(unavailable)
    }
}

fn unavailable(error: impl Display) -> PortError {
    tracing::error!(error = %error, "Static module operator settings read failed");
    PortError::unavailable("INTERNAL_ERROR", "Module settings are unavailable")
}

#[cfg(test)]
mod tests {
    use super::required_modules_for_setting;

    #[test]
    fn section_home_fields_are_optional_without_coupling_the_site_home() {
        assert!(required_modules_for_setting("pages", "storefront_home_page_id").is_empty());
        assert_eq!(
            required_modules_for_setting("commerce", "storefront_home_page_id"),
            &["pages", "commerce", "product"],
        );
        assert_eq!(
            required_modules_for_setting("pages", "storefront_category_layout_page_id"),
            &["pages", "commerce", "product"],
        );
        assert_eq!(
            required_modules_for_setting("blog", "storefront_home_page_id"),
            &["pages", "blog"],
        );
        assert_eq!(
            required_modules_for_setting("forum", "storefront_home_page_id"),
            &["pages", "forum"],
        );
        assert!(required_modules_for_setting("forms", "storefront_home_page_id").is_empty());
    }
}
