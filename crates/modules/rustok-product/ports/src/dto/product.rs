use rust_decimal::Decimal;
use rustok_api::{Patch, TenantLocale};
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::{Validate, ValidationError};

use super::{CreateVariantInput, VariantAxisConfigResponse, VariantAxisInput, VariantResponse};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProductStatus {
    Draft,
    Active,
    Archived,
}

impl std::fmt::Display for ProductStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Draft => write!(f, "draft"),
            Self::Active => write!(f, "active"),
            Self::Archived => write!(f, "archived"),
        }
    }
}

/// Product-owned fulfillment requirement derived from the product kind. `virtual` remains a digital alias for legacy records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProductFulfillmentRequirement {
    Digital,
    Physical,
}

impl ProductFulfillmentRequirement {
    pub fn from_product_type(product_type: Option<&str>) -> Self {
        match product_type.map(str::trim) {
            Some(value)
                if value.eq_ignore_ascii_case("digital")
                    || value.eq_ignore_ascii_case("virtual") =>
            {
                Self::Digital
            }
            _ => Self::Physical,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Digital => "digital",
            Self::Physical => "physical",
        }
    }
}

fn deserialize_tenant_locale<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    TenantLocale::new(raw)
        .map(TenantLocale::into_inner)
        .map_err(serde::de::Error::custom)
}

fn validate_tenant_locale(locale: &str) -> Result<(), ValidationError> {
    match TenantLocale::new(locale) {
        Ok(canonical) if canonical.as_str() == locale => Ok(()),
        _ => Err(ValidationError::new("tenant_locale")),
    }
}

fn validate_product_translation_title(title: &str) -> Result<(), ValidationError> {
    super::validate_no_nul(title)?;
    if title.trim().is_empty() {
        return Err(ValidationError::new("product_translation_title"));
    }
    Ok(())
}

fn default_brand_role() -> String {
    "manufacturer".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema, Validate)]
pub struct ProductBrandInput {
    pub brand_id: Uuid,
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default = "default_brand_role")]
    #[validate(length(min = 1, max = 32, message = "Role must be 1-32 characters"))]
    #[validate(custom(function = "super::validate_no_nul"))]
    pub role: String,
    #[serde(default)]
    pub position: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProductBrandResponse {
    pub id: Uuid,
    pub brand_id: Uuid,
    pub is_primary: bool,
    pub role: String,
    pub position: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ProductAttributeValuePatchValue {
    Clear,
    Text(String),
    Integer(i64),
    Decimal(Decimal),
    Boolean(bool),
    Date(chrono::NaiveDate),
    Datetime(chrono::DateTime<chrono::Utc>),
    Select(Uuid),
    Multiselect(Vec<Uuid>),
    Json(serde_json::Value),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ProductAttributeValuePatch {
    pub attribute_id: Uuid,
    pub value: ProductAttributeValuePatchValue,
}

/// Typed value edits composed into the catalog owner transaction, not a nested command.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProductAttributeValueBatch {
    pub locale: String,
    pub patches: Vec<ProductAttributeValuePatch>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, Validate)]
pub struct CreateProductInput {
    #[serde(default)]
    pub attribute_values: Vec<ProductAttributeValueBatch>,
    #[validate(length(min = 1, message = "At least one translation required"))]
    #[validate(nested)]
    pub translations: Vec<ProductTranslationInput>,
    #[serde(default)]
    // Keep this literal aligned with MAX_VARIANT_AXES in dto/variant_axis.rs.
    #[validate(length(max = 32, message = "A Product can have at most 32 variant axes"))]
    #[validate(nested)]
    pub variant_axes: Vec<VariantAxisInput>,
    // Keep this literal aligned with MAX_PRODUCT_VARIANTS in dto/mod.rs.
    #[validate(length(max = 256, message = "A Product can have at most 256 variants"))]
    #[validate(nested)]
    pub variants: Vec<CreateVariantInput>,
    #[validate(length(max = 100, message = "Seller ID must be max 100 characters"))]
    #[validate(custom(function = "super::validate_no_nul"))]
    pub seller_id: Option<String>,
    #[validate(length(max = 255, message = "Vendor must be max 255 characters"))]
    #[validate(custom(function = "super::validate_no_nul"))]
    pub vendor: Option<String>,
    #[validate(length(max = 255, message = "Product type must be max 255 characters"))]
    #[validate(custom(function = "super::validate_no_nul"))]
    pub product_type: Option<String>,
    #[validate(length(
        min = 1,
        max = 64,
        message = "Shipping profile slug must be 1-64 characters"
    ))]
    #[validate(custom(function = "super::validate_no_nul"))]
    pub shipping_profile_slug: Option<String>,
    pub primary_category_id: Option<Uuid>,
    #[serde(default)]
    #[validate(nested)]
    pub brands: Vec<ProductBrandInput>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "empty_product_metadata")]
    pub metadata: serde_json::Value,
    #[serde(default)]
    pub publish: bool,
}
fn empty_product_metadata() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

impl Default for CreateProductInput {
    fn default() -> Self {
        Self {
            attribute_values: Vec::new(),
            translations: Vec::new(),
            variant_axes: Vec::new(),
            variants: Vec::new(),
            seller_id: None,
            vendor: None,
            product_type: None,
            shipping_profile_slug: None,
            primary_category_id: None,
            brands: Vec::new(),
            tags: Vec::new(),
            metadata: empty_product_metadata(),
            publish: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, Validate)]
pub struct ProductTranslationInput {
    #[serde(deserialize_with = "deserialize_tenant_locale")]
    #[validate(custom(function = "validate_tenant_locale"))]
    pub locale: String,
    #[validate(length(min = 1, max = 255, message = "Title must be 1-255 characters"))]
    #[validate(custom(function = "validate_product_translation_title"))]
    pub title: String,
    #[validate(length(max = 255, message = "Handle must be max 255 characters"))]
    #[validate(custom(function = "super::validate_no_nul"))]
    pub handle: Option<String>,
    #[validate(custom(function = "super::validate_no_nul"))]
    pub description: Option<String>,
    #[validate(length(max = 255, message = "Meta title must be max 255 characters"))]
    #[validate(custom(function = "super::validate_no_nul"))]
    pub meta_title: Option<String>,
    #[validate(length(max = 500, message = "Meta description must be max 500 characters"))]
    #[validate(custom(function = "super::validate_no_nul"))]
    pub meta_description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema, Validate)]
pub struct UpdateProductInput {
    #[serde(default)]
    pub attribute_values: Vec<ProductAttributeValueBatch>,
    #[validate(nested)]
    pub translations: Option<Vec<ProductTranslationInput>>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    #[schema(value_type = Option<String>)]
    pub seller_id: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    #[schema(value_type = Option<String>)]
    pub vendor: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    #[schema(value_type = Option<String>)]
    pub product_type: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    #[schema(value_type = Option<String>)]
    pub shipping_profile_slug: Patch<String>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    #[schema(value_type = Option<Uuid>)]
    pub primary_category_id: Patch<Uuid>,
    #[serde(default)]
    #[validate(nested)]
    pub brands: Option<Vec<ProductBrandInput>>,
    pub tags: Option<Vec<String>>,
    pub metadata: Option<serde_json::Value>,
    pub status: Option<ProductStatus>,
    /// Predecessor revision of the product aggregate.
    ///
    /// A transport that edits the product document must send the revision it read. `None` is an
    /// explicit unconditional write and is reserved for owner-internal callers; every external
    /// transport requires the field.
    pub expected_revision: Option<i32>,
}

impl UpdateProductInput {
    /// True when the input changes the product document rather than only its lifecycle.
    ///
    /// Lifecycle-only writes (`status`) are repeatable state transitions; every other field is an
    /// editorial change and therefore needs the predecessor revision of the document that was read.
    pub fn changes_document(&self) -> bool {
        self.attribute_values
            .iter()
            .any(|batch| !batch.patches.is_empty())
            || self
                .translations
                .as_ref()
                .is_some_and(|translations| !translations.is_empty())
            || self.brands.is_some()
            || self.tags.is_some()
            || self.metadata.is_some()
            || self.seller_id.is_changed()
            || self.vendor.is_changed()
            || self.product_type.is_changed()
            || self.shipping_profile_slug.is_changed()
            || self.primary_category_id.is_changed()
    }

    /// Structured reason one externally reachable update is refused before it reaches the owner.
    pub fn missing_expected_revision(&self) -> bool {
        self.changes_document() && self.expected_revision.is_none()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProductResponse {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub status: ProductStatus,
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub fulfillment_requirement: ProductFulfillmentRequirement,
    pub shipping_profile_slug: Option<String>,
    pub primary_category_id: Option<Uuid>,
    #[serde(default)]
    pub brands: Vec<ProductBrandResponse>,
    pub tags: Vec<String>,
    pub metadata: serde_json::Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub published_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Current editorial revision; send it back as `expected_revision` on the next update.
    pub revision: i32,
    pub translations: Vec<ProductTranslationResponse>,
    #[serde(default)]
    pub variant_axes: Vec<VariantAxisConfigResponse>,
    pub variants: Vec<VariantResponse>,
    pub images: Vec<ProductImageResponse>,
    /// Storefront-safe specifications: filled by the published storefront detail projection and
    /// empty on admin reads, which resolve attribute values through the catalog schema service.
    ///
    /// Every entry is already display-ready — localized label, ordered values, localized text or
    /// option label — so a storefront never joins `product_attribute*` tables or resolves option
    /// ids itself. Attributes that a cataloguer hid from the storefront, service attributes of
    /// other scopes and JSON payloads are absent by construction.
    #[serde(default)]
    pub storefront_attributes: Vec<StorefrontProductAttributeResponse>,
    /// Public tag identities from the same authorized projection as the tag labels.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub storefront_catalog_tags: Vec<StorefrontCatalogTag>,
}

/// Exact public tag attachment with the Taxonomy owner's resolved label.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct StorefrontCatalogTag {
    pub id: Uuid,
    pub name: String,
}

/// One display-ready value of a storefront attribute.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct StorefrontProductAttributeValueResponse {
    /// Localized text, option label or formatted number/date. Booleans keep the `true`/`false`
    /// vocabulary so each storefront renders its own localized yes/no copy.
    pub text: String,
}

/// One storefront-safe product attribute with its resolved values.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct StorefrontProductAttributeResponse {
    pub code: String,
    /// Localized attribute label (`product_attribute_translations`) with the attribute code as the
    /// last resort.
    pub label: String,
    /// Stored value type, e.g. `select`; drives storefront-side presentation of booleans.
    pub value_type: String,
    pub is_localized: bool,
    pub values: Vec<StorefrontProductAttributeValueResponse>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProductTranslationResponse {
    pub locale: String,
    pub title: String,
    pub handle: String,
    pub description: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProductImageResponse {
    pub id: Uuid,
    pub media_id: Uuid,
    pub url: String,
    pub alt_text: Option<String>,
    pub position: i32,
    #[serde(default)]
    pub translations: Vec<ProductImageTranslationResponse>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProductImageTranslationResponse {
    pub locale: String,
    pub alt_text: Option<String>,
}

/// Lean product read model for SEO consumers (target state loads, bulk summaries,
/// sitemap candidates): only the fields the SEO projection consumes — identity,
/// publication flags, translations, and images — so SEO scans never pay for variants,
/// prices, inventory, or attribute resolution.
#[derive(Debug, Clone)]
pub struct ProductSeoProjection {
    pub id: Uuid,
    pub status: ProductStatus,
    pub published_at: Option<chrono::DateTime<chrono::Utc>>,
    pub translations: Vec<ProductTranslationResponse>,
    pub images: Vec<ProductImageResponse>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AddProductImageInput {
    pub media_id: Uuid,
    pub position: Option<i32>,
    pub alt_text: Option<String>,
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateProductImageInput {
    pub position: Option<i32>,
    pub alt_text: Option<String>,
    pub locale: Option<String>,
}

impl UpdateProductImageInput {
    /// Locale selects the translation to read/write; it is not a mutation by itself.
    pub fn has_changes(&self) -> bool {
        self.position.is_some() || self.alt_text.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PriceResponse {
    pub currency_code: String,
    pub amount: Decimal,
    pub compare_at_amount: Option<Decimal>,
    pub on_sale: bool,
}

#[cfg(test)]
mod tests {
    use super::{
        CreateProductInput, CreateVariantInput, ProductAttributeValueBatch,
        ProductAttributeValuePatch, ProductAttributeValuePatchValue, ProductTranslationInput,
        UpdateProductImageInput, UpdateProductInput, VariantAxisInput,
    };
    use crate::dto::{MAX_PRODUCT_VARIANTS, MAX_VARIANT_AXES};
    use serde_json::json;
    use uuid::Uuid;
    use validator::Validate;

    #[test]
    fn product_and_translation_text_rejects_embedded_nul() {
        for field in [
            "title",
            "handle",
            "description",
            "meta_title",
            "meta_description",
        ] {
            let mut input = json!({"locale": "en", "title": "Product"});
            input[field] = json!("a\0b");
            let translation: ProductTranslationInput = serde_json::from_value(input).unwrap();
            assert!(translation.validate().is_err(), "{field}");
        }
        for field in [
            "seller_id",
            "vendor",
            "product_type",
            "shipping_profile_slug",
        ] {
            let mut input = json!({
                "translations": [{"locale": "en", "title": "Product"}],
                "variants": [],
            });
            input[field] = json!("a\0b");
            let product: CreateProductInput = serde_json::from_value(input).unwrap();
            assert!(product.validate().is_err(), "{field}");
        }
    }

    #[test]
    fn product_translation_input_uses_tenant_locale_contract() {
        let input: ProductTranslationInput = serde_json::from_value(json!({
            "locale": " pt_br ",
            "title": "Title",
            "handle": null,
            "description": null,
            "meta_title": null,
            "meta_description": null
        }))
        .expect("canonical tenant locale");

        assert_eq!(input.locale, "pt-BR");
        assert!(input.validate().is_ok());

        let whitespace_title = ProductTranslationInput {
            locale: "en".to_string(),
            title: " \t\n".to_string(),
            handle: None,
            description: None,
            meta_title: None,
            meta_description: None,
        };
        assert!(
            whitespace_title.validate().is_err(),
            "whitespace-only titles must not create rows that block locale migrations"
        );

        let invalid: Result<ProductTranslationInput, _> = serde_json::from_value(json!({
            "locale": "und",
            "title": "Title",
            "handle": null,
            "description": null,
            "meta_title": null,
            "meta_description": null
        }));
        assert!(invalid.is_err());

        let direct = ProductTranslationInput {
            locale: "und".to_string(),
            title: "Title".to_string(),
            handle: None,
            description: None,
            meta_title: None,
            meta_description: None,
        };
        assert!(direct.validate().is_err());

        let noncanonical_direct = ProductTranslationInput {
            locale: "pt_br".to_string(),
            title: "Title".to_string(),
            handle: None,
            description: None,
            meta_title: None,
            meta_description: None,
        };
        assert!(noncanonical_direct.validate().is_err());
    }

    fn valid_variant() -> CreateVariantInput {
        CreateVariantInput {
            sku: None,
            barcode: None,
            shipping_profile_slug: None,
            axis_values: Vec::new(),
            attribute_values: Vec::new(),
            prices: Vec::new(),
            inventory_quantity: 0,
            inventory_policy: "deny".to_owned(),
            weight: None,
            weight_unit: None,
        }
    }

    fn valid_axis() -> VariantAxisInput {
        VariantAxisInput {
            attribute_id: Uuid::new_v4(),
            position: 0,
            allowed_option_ids: vec![Uuid::new_v4()],
        }
    }

    #[test]
    fn create_product_omitted_metadata_is_an_empty_object_not_explicit_null() {
        assert_eq!(
            CreateProductInput::default().metadata,
            serde_json::json!({})
        );
        let mut wire = serde_json::to_value(valid_product_input()).unwrap();
        wire.as_object_mut().unwrap().remove("metadata");
        assert_eq!(
            serde_json::from_value::<CreateProductInput>(wire.clone())
                .unwrap()
                .metadata,
            serde_json::json!({})
        );
        wire["metadata"] = serde_json::Value::Null;
        assert_eq!(
            serde_json::from_value::<CreateProductInput>(wire)
                .unwrap()
                .metadata,
            serde_json::Value::Null
        );
    }

    fn valid_product_input() -> CreateProductInput {
        CreateProductInput {
            translations: vec![ProductTranslationInput {
                locale: "en".to_owned(),
                title: "Product".to_owned(),
                handle: None,
                description: None,
                meta_title: None,
                meta_description: None,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn empty_attribute_locale_batches_do_not_count_as_product_document_changes() {
        let empty = UpdateProductInput {
            attribute_values: vec![ProductAttributeValueBatch {
                locale: "en".to_owned(),
                patches: Vec::new(),
            }],
            ..Default::default()
        };
        assert!(!empty.changes_document());
        assert!(!empty.missing_expected_revision());

        let empty_translations = UpdateProductInput {
            translations: Some(Vec::new()),
            ..Default::default()
        };
        assert!(!empty_translations.changes_document());
        assert!(!empty_translations.missing_expected_revision());

        let changed = UpdateProductInput {
            attribute_values: vec![ProductAttributeValueBatch {
                locale: "en".to_owned(),
                patches: vec![ProductAttributeValuePatch {
                    attribute_id: Uuid::new_v4(),
                    value: ProductAttributeValuePatchValue::Clear,
                }],
            }],
            ..Default::default()
        };
        assert!(changed.changes_document());
        assert!(changed.missing_expected_revision());
    }

    #[test]
    fn image_locale_alone_is_not_a_product_image_mutation() {
        let locale_only = UpdateProductImageInput {
            position: None,
            alt_text: None,
            locale: Some("en".to_owned()),
        };
        assert!(!locale_only.has_changes());

        let position_change = UpdateProductImageInput {
            position: Some(0),
            alt_text: None,
            locale: None,
        };
        assert!(position_change.has_changes());

        let alt_text_change = UpdateProductImageInput {
            position: None,
            alt_text: Some("Front view".to_owned()),
            locale: Some("en".to_owned()),
        };
        assert!(alt_text_change.has_changes());
    }

    #[test]
    fn product_create_dto_bounds_variant_and_axis_batches() {
        let mut variants = valid_product_input();
        variants.variants = vec![valid_variant(); MAX_PRODUCT_VARIANTS];
        assert!(variants.validate().is_ok());
        variants.variants.push(valid_variant());
        assert!(variants.validate().is_err());

        let mut axes = valid_product_input();
        axes.variant_axes = vec![valid_axis(); MAX_VARIANT_AXES];
        assert!(axes.validate().is_ok());
        axes.variant_axes.push(valid_axis());
        assert!(axes.validate().is_err());
    }
}
