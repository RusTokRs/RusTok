use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSnapshot {
    pub settings: EmailSettings,
    pub schema_version: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailSettings {
    pub enabled: bool,
    pub provider: String,
    pub from: String,
    pub reset_base_url: Option<String>,
    pub smtp: SmtpSettings,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SmtpSettings {
    pub host: String,
    pub port: u16,
    pub username: String,
}

#[cfg(feature = "ssr")]
impl From<rustok_email::ports::EmailAdminSettingsSnapshot> for SettingsSnapshot {
    fn from(snapshot: rustok_email::ports::EmailAdminSettingsSnapshot) -> Self {
        let settings = snapshot.settings;
        Self {
            settings: EmailSettings {
                enabled: settings.enabled,
                provider: settings.provider,
                from: settings.from,
                reset_base_url: settings.reset_base_url,
                smtp: SmtpSettings {
                    host: settings.smtp.host,
                    port: settings.smtp.port,
                    username: settings.smtp.username,
                },
            },
            schema_version: snapshot.schema_version,
        }
    }
}
