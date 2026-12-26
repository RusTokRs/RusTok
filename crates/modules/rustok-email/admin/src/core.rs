use crate::model::{EmailSettings, SettingsSnapshot};

pub fn active_settings(snapshot: SettingsSnapshot) -> Result<EmailSettings, String> {
    if snapshot.schema_version != 0
        || !matches!(snapshot.settings.provider.as_str(), "smtp" | "none")
    {
        return Err("Invalid Email deployment settings".into());
    }
    Ok(snapshot.settings)
}

pub fn delivery_enabled(settings: &EmailSettings) -> bool {
    settings.enabled && settings.provider == "smtp"
}
