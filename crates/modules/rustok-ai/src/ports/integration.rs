//! AI-owned tenant intent for optional integrations, independent of availability.

use rustok_api::PortError;

#[derive(Clone, Copy)]
pub enum AiIntegration {
    Blog,
    Product,
    Media,
}

impl AiIntegration {
    /// Target owner, retired connector, and reviewed inherited default key.
    pub fn composition_keys(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Blog => ("blog", "ai_blog_connector", "ai.blog_drafts"),
            Self::Product => ("product", "ai_product_connector", "ai.product_catalog"),
            Self::Media => ("media", "ai_media_connector", "ai.media_images"),
        }
    }

    pub fn enabled(
        self,
        settings: Option<&serde_json::Value>,
        inherited: bool,
    ) -> Result<bool, PortError> {
        let field = match self {
            Self::Blog => "blog_drafts",
            Self::Product => "product_catalog",
            Self::Media => "media_images",
        };
        resolve_intent(settings, field, inherited).ok_or_else(|| {
            PortError::unavailable(
                "ai_integration.settings_invalid",
                "AI integration settings are invalid",
            )
        })
    }
}

pub(super) fn resolve_intent(
    settings: Option<&serde_json::Value>,
    field: &str,
    inherited: bool,
) -> Option<bool> {
    let Some(settings) = settings else {
        return Some(inherited);
    };
    match settings
        .as_object()?
        .get(field)
        .map(serde_json::Value::as_str)
    {
        None | Some(Some("inherit")) => Some(inherited),
        Some(Some("enabled")) => Some(true),
        Some(Some("disabled")) => Some(false),
        _ => None,
    }
}
