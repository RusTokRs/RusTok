use chrono::{DateTime, Utc};
use rustok_api::Patch;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateCategoryInput {
    pub locale: String,
    #[schema(max_length = 120)]
    pub name: String,
    #[schema(max_length = 120)]
    pub slug: Option<String>,
    #[schema(max_length = 1000)]
    pub description: Option<String>,
    pub parent_id: Option<Uuid>,
    pub position: Option<i32>,
    /// Extension settings must be a JSON object no larger than 64 KiB when encoded.
    #[serde(default = "default_settings")]
    pub settings: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
pub struct UpdateCategoryInput {
    pub locale: String,
    #[schema(max_length = 120)]
    pub name: Option<String>,
    #[schema(max_length = 120)]
    pub slug: Option<String>,
    /// Missing field keeps the current description, an explicit `null`
    /// clears it, and a string replaces it.
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    #[schema(value_type = Option<String>, max_length = 1000)]
    pub description: Patch<String>,
    /// Extension settings must be a JSON object no larger than 64 KiB when encoded.
    pub settings: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CategoryResponse {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub locale: String,
    pub effective_locale: String,
    pub available_locales: Vec<String>,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub parent_id: Option<Uuid>,
    pub position: i32,
    pub settings: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CategoryListItem {
    pub id: Uuid,
    pub locale: String,
    pub effective_locale: String,
    pub name: String,
    pub slug: String,
    /// Canonical localized description of the Taxonomy-owned Category copy.
    pub description: Option<String>,
    pub parent_id: Option<Uuid>,
    pub position: i32,
    pub settings: serde_json::Value,
    pub created_at: DateTime<Utc>,
    /// Last change of the Blog-owned membership row.
    pub updated_at: DateTime<Utc>,
}

/// Localized, public navigation data, with no Blog settings or draft fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlogCategoryDirectoryEntry {
    pub id: Uuid,
    pub name: String,
    pub effective_locale: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CategoryListResponse {
    pub items: Vec<CategoryListItem>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, IntoParams)]
pub struct ListCategoriesFilter {
    pub locale: Option<String>,
    #[serde(default = "default_page")]
    #[param(minimum = 1)]
    pub page: u64,
    #[serde(default = "default_per_page")]
    #[param(minimum = 1, maximum = 100)]
    pub per_page: u64,
}

impl Default for ListCategoriesFilter {
    fn default() -> Self {
        Self {
            locale: None,
            page: default_page(),
            per_page: default_per_page(),
        }
    }
}

fn default_settings() -> serde_json::Value {
    serde_json::json!({})
}

fn default_page() -> u64 {
    1
}

fn default_per_page() -> u64 {
    20
}
