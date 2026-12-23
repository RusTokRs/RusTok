//! Narrow public Auth owner contracts; no credential engine or secret model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthApplicationOption {
    pub id: uuid::Uuid,
    pub slug: String,
    pub name: String,
    pub app_type: String,
    pub is_active: bool,
}

#[cfg(feature = "embedded-reference")]
pub mod embedded;
