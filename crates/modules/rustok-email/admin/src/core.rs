use serde::Deserialize;

#[derive(Clone, Deserialize)]
pub struct EmailSettings {
    pub enabled: bool,
    pub provider: String,
    pub from: String,
    pub reset_base_url: Option<String>,
    pub smtp: SmtpSettings,
}

#[derive(Clone, Deserialize)]
pub struct SmtpSettings {
    pub host: String,
    pub port: u16,
    pub username: String,
}

impl EmailSettings {
    pub fn parse(document: &str) -> Result<Self, &'static str> {
        let settings: Self = serde_json::from_str(document).map_err(|_| "email.loadError")?;
        if !matches!(settings.provider.as_str(), "smtp" | "none") {
            return Err("email.loadError");
        }
        Ok(settings)
    }
}
