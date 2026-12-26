use rustok_email::ports::{
    EmailAdminDeploymentSettings, EmailAdminSettingsSnapshot, EmailAdminSmtpSettings,
};

use crate::common::settings::{EmailProvider, EmailSettings};
use crate::services::server_runtime_context::ServerRuntimeContext;

pub(crate) fn shared(ctx: &ServerRuntimeContext) -> EmailAdminSettingsSnapshot {
    ctx.shared_get().unwrap_or_else(|| {
        ctx.shared_get_or_insert_with(|| EmailAdminSettingsSnapshot {
            settings: deployment_projection(&ctx.settings().email),
            schema_version: EmailAdminSettingsSnapshot::SCHEMA_VERSION,
        })
    })
}

/// The common credential-free projection for Admin and legacy category reads.
fn deployment_projection(email: &EmailSettings) -> EmailAdminDeploymentSettings {
    let reset_base_url = url::Url::parse(&email.reset_base_url)
        .ok()
        .filter(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
        .map(|mut url| {
            url.set_query(None);
            url.set_fragment(None);
            url.to_string()
        });
    let provider = match email.provider {
        EmailProvider::Smtp => "smtp",
        EmailProvider::None => "none",
    };

    EmailAdminDeploymentSettings {
        enabled: email.enabled,
        provider: provider.into(),
        from: email.from.clone(),
        reset_base_url,
        smtp: EmailAdminSmtpSettings {
            host: email.smtp.host.clone(),
            port: email.smtp.port,
            username: email.smtp.username.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::settings::RustokSettings;
    use crate::services::settings_service::{SettingsService, category};

    #[tokio::test]
    async fn owner_and_legacy_email_settings_use_the_same_projection_without_tables() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let mut settings = RustokSettings::default();
        settings.email.smtp.password = "fixture-value-not-for-display".into();
        let ctx = ServerRuntimeContext::new(db, settings);
        let tenant = uuid::Uuid::new_v4();
        let native = shared(&ctx);
        let legacy = SettingsService::get_snapshot(&ctx, tenant, category::EMAIL)
            .await
            .expect("legacy Platform Settings read");

        assert_eq!(native.schema_version, legacy.schema_version);
        let native = serde_json::to_value(native.settings).expect("serialize Email projection");
        assert_eq!(native, legacy.settings);
        assert!(native["smtp"].get("password").is_none());
        assert!(!native.to_string().contains("fixture-value-not-for-display"));
    }
}
