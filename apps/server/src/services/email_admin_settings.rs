use async_trait::async_trait;
use rustok_api::PortError;
use rustok_email::ports::{
    EmailAdminSettings, EmailAdminSettingsSnapshot, SharedEmailAdminSettings,
};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::settings_service::{
    SettingsService, SettingsSnapshot, ValidatorRegistry, category,
};

struct ServerEmailAdminSettings(ServerRuntimeContext);

pub(super) fn shared(ctx: &ServerRuntimeContext) -> SharedEmailAdminSettings {
    SharedEmailAdminSettings(Arc::new(ServerEmailAdminSettings(ctx.clone())))
}

#[async_trait]
impl EmailAdminSettings for ServerEmailAdminSettings {
    async fn read(&self, tenant_id: Uuid) -> Result<EmailAdminSettingsSnapshot, PortError> {
        let snapshot = SettingsService::get_snapshot(&self.0, tenant_id, category::EMAIL)
            .await
            .map_err(|_| {
                PortError::unavailable("email.settings_read", "Email settings are unavailable")
            })?;
        Ok(project_email_admin_snapshot(snapshot))
    }

    async fn write(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        settings: Value,
        expected_schema_version: i32,
    ) -> Result<EmailAdminSettingsSnapshot, PortError> {
        let event_bus = crate::services::event_bus::transactional_event_bus_from_context(&self.0);
        let snapshot = SettingsService::update_if_current(
            &self.0,
            &event_bus,
            tenant_id,
            category::EMAIL,
            settings,
            Some(actor_id),
            &ValidatorRegistry::default(),
            expected_schema_version,
        )
        .await
        .map_err(|_| {
            PortError::validation("email.settings_read_only", "Email transport settings are deployment-owned and read-only")
        })?;
        Ok(project_email_admin_snapshot(snapshot))
    }
}

fn project_email_admin_snapshot(snapshot: SettingsSnapshot) -> EmailAdminSettingsSnapshot {
    EmailAdminSettingsSnapshot {
        settings: snapshot.settings,
        schema_version: snapshot.schema_version,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::settings::RustokSettings;
    use rustok_migrations::SqliteTestMigrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::ActiveModelTrait;

    #[tokio::test]
    async fn native_email_settings_use_the_same_redacted_view_as_graphql() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let mut settings = RustokSettings::default();
        settings.email.smtp.password = "fixture-value-not-for-display".into();
        let ctx = ServerRuntimeContext::new(db, settings);
        let tenant = crate::models::tenants::ActiveModel::new("Email tenant", "email-check")
            .insert(ctx.db())
            .await
            .expect("insert tenant");
        let native = shared(&ctx)
            .0
            .read(tenant.id)
            .await
            .expect("Email admin read");
        let owner = SettingsService::get_snapshot(&ctx, tenant.id, category::EMAIL)
            .await
            .expect("Platform Settings owner read");

        assert_eq!(native.schema_version, owner.schema_version);
        assert_eq!(native.settings, owner.settings);
        assert!(native.settings["smtp"].get("password").is_none());
        assert!(
            !native
                .settings
                .to_string()
                .contains("fixture-value-not-for-display")
        );
    }
}
