use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// Missing leaves the field unchanged; null explicitly clears it.
fn deserialize_optional_optional<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BrandTranslationInput {
    pub locale: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct BrandTranslationDto {
    pub id: Uuid,
    pub locale: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CreateBrandInput {
    pub slug: String,
    pub logo_media_id: Option<Uuid>,
    pub banner_media_id: Option<Uuid>,
    pub website_url: Option<String>,
    pub is_active: Option<bool>,
    pub metadata: Option<serde_json::Value>,
    pub translations: Vec<BrandTranslationInput>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Default)]
pub struct UpdateBrandInput {
    pub slug: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub logo_media_id: Option<Option<Uuid>>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub banner_media_id: Option<Option<Uuid>>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional_optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub website_url: Option<Option<String>>,
    pub is_active: Option<bool>,
    pub metadata: Option<serde_json::Value>,
    pub translations: Option<Vec<BrandTranslationInput>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BrandDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub logo_media_id: Option<Uuid>,
    pub banner_media_id: Option<Uuid>,
    pub website_url: Option<String>,
    pub is_active: bool,
    pub metadata: serde_json::Value,
    pub translations: Vec<BrandTranslationDto>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct BrandFilter {
    pub search: Option<String>,
    pub is_active: Option<bool>,
    pub category_id: Option<Uuid>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BrandListResponse {
    pub items: Vec<BrandDto>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct BrandCategoryDto {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub brand_id: Uuid,
    pub category_id: Uuid,
    pub is_featured: bool,
    pub created_at: DateTime<Utc>,
}

/// Public selector projection; its rows do not attest product availability.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct StorefrontBrandOption {
    pub id: Uuid,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct StorefrontBrandDirectory {
    pub entries: Vec<StorefrontBrandOption>,
    pub has_more: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nullable_patch_preserves_omitted_clear_and_set() {
        let omitted: UpdateBrandInput = serde_json::from_value(serde_json::json!({})).unwrap();
        let cleared: UpdateBrandInput = serde_json::from_value(
            serde_json::json!({"logo_media_id":null,"banner_media_id":null,"website_url":null}),
        )
        .unwrap();
        let media_id = Uuid::new_v4();
        let assigned: UpdateBrandInput =
            serde_json::from_value(serde_json::json!({"logo_media_id":media_id})).unwrap();
        assert_eq!(omitted.logo_media_id, None);
        assert_eq!(cleared.logo_media_id, Some(None));
        assert_eq!(cleared.banner_media_id, Some(None));
        assert_eq!(cleared.website_url, Some(None));
        assert_eq!(assigned.logo_media_id, Some(Some(media_id)));
        assert_ne!(
            serde_json::to_value(omitted).unwrap(),
            serde_json::to_value(cleared).unwrap()
        );
    }
}
