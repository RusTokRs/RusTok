//! Storage-neutral Product catalog schema and lifecycle contracts.
use crate::{
    ProductAttributeValuePatch, ProductResolvedAttributeFilter,
    ProductStorefrontAttributeFilterResolutionRequest, VariantAxisPolicy,
};
use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const MAX_PRODUCT_JSON_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogCategoryKind {
    Structural,
    Collection,
    Virtual,
}

impl CatalogCategoryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Structural => "structural",
            Self::Collection => "collection",
            Self::Virtual => "virtual",
        }
    }

    pub fn from_storage(value: &str) -> Result<Self, SchemaResolutionError> {
        match value {
            "structural" => Ok(Self::Structural),
            "collection" => Ok(Self::Collection),
            "virtual" => Ok(Self::Virtual),
            _ => Err(SchemaResolutionError::InvalidStorageValue {
                field: "catalog_categories.kind",
                value: value.to_string(),
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeValueType {
    Text,
    Textarea,
    Richtext,
    Integer,
    Decimal,
    Boolean,
    Date,
    Datetime,
    Select,
    Multiselect,
    Json,
}

impl AttributeValueType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Textarea => "textarea",
            Self::Richtext => "richtext",
            Self::Integer => "integer",
            Self::Decimal => "decimal",
            Self::Boolean => "boolean",
            Self::Date => "date",
            Self::Datetime => "datetime",
            Self::Select => "select",
            Self::Multiselect => "multiselect",
            Self::Json => "json",
        }
    }

    pub fn from_storage(value: &str) -> Result<Self, SchemaResolutionError> {
        match value {
            "text" => Ok(Self::Text),
            "textarea" => Ok(Self::Textarea),
            "richtext" => Ok(Self::Richtext),
            "integer" => Ok(Self::Integer),
            "decimal" => Ok(Self::Decimal),
            "boolean" => Ok(Self::Boolean),
            "date" => Ok(Self::Date),
            "datetime" => Ok(Self::Datetime),
            "select" => Ok(Self::Select),
            "multiselect" => Ok(Self::Multiselect),
            "json" => Ok(Self::Json),
            _ => Err(SchemaResolutionError::InvalidStorageValue {
                field: "product_attributes.value_type",
                value: value.to_string(),
            }),
        }
    }

    /// True when a `code=value` attribute filter can be executed against this value type.
    ///
    /// `json` attributes are opaque payloads: they have no typed value column, no option dictionary
    /// and no localized projection, so every filter boundary refuses them up front instead of
    /// silently matching nothing.
    pub fn is_attribute_filterable(self) -> bool {
        !matches!(self, Self::Json)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CategorySchemaMode {
    Inherit,
    UseSchema,
    CloneFromCategory,
    Custom,
}

impl CategorySchemaMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::UseSchema => "use_schema",
            Self::CloneFromCategory => "clone_from_category",
            Self::Custom => "custom",
        }
    }

    pub fn from_storage(value: &str) -> Result<Self, SchemaResolutionError> {
        match value {
            "inherit" => Ok(Self::Inherit),
            "use_schema" => Ok(Self::UseSchema),
            "clone_from_category" => Ok(Self::CloneFromCategory),
            "custom" => Ok(Self::Custom),
            _ => Err(SchemaResolutionError::InvalidStorageValue {
                field: "category_attribute_schema_assignments.mode",
                value: value.to_string(),
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CategoryAttributeBindingKind {
    Addition,
    Override,
    Removal,
}

impl CategoryAttributeBindingKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Addition => "addition",
            Self::Override => "override",
            Self::Removal => "removal",
        }
    }

    pub fn from_storage(value: &str) -> Result<Self, SchemaResolutionError> {
        match value {
            "addition" => Ok(Self::Addition),
            "override" => Ok(Self::Override),
            "removal" => Ok(Self::Removal),
            _ => Err(SchemaResolutionError::InvalidStorageValue {
                field: "category_attributes.binding_kind",
                value: value.to_string(),
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectiveAttributeSource {
    Schema,
    Inherited,
    CloneSnapshot,
    CategoryLocal,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SchemaResolutionError {
    CategoryNotFound(Uuid),
    ParentCycle(Uuid),
    SchemaNotFound(Uuid),
    NonStructuralPrimaryCategory(Uuid),
    InvalidStorageValue { field: &'static str, value: String },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AttributeTranslationInput {
    pub locale: String,
    pub label: String,
    pub help_text: Option<String>,
    pub facet_label: Option<String>,
    pub seo_label: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateProductAttributeInput {
    pub code: String,
    pub value_type: AttributeValueType,
    pub scope: String,
    pub is_localized: bool,
    pub is_filterable: bool,
    pub is_searchable: bool,
    pub is_sortable: bool,
    pub is_comparable: bool,
    pub show_on_storefront: bool,
    pub show_in_admin_grid: bool,
    pub search_weight: i32,
    pub filter_display: Option<String>,
    pub facet_mode: Option<String>,
    pub position: i32,
    pub validation: Value,
    pub default_value: Option<Value>,
    pub metadata: Value,
    pub translations: Vec<AttributeTranslationInput>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProductAttributeRecord {
    pub id: Uuid,
    pub code: String,
    pub value_type: AttributeValueType,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProductAttributeListRecord {
    pub id: Uuid,
    pub code: String,
    pub value_type: AttributeValueType,
    pub scope: String,
    pub is_localized: bool,
    pub is_filterable: bool,
    pub is_searchable: bool,
    pub is_sortable: bool,
    pub show_on_storefront: bool,
    pub label: String,
}

impl ProductAttributeListRecord {
    /// Convert an attribute that can filter Product-level Search results into a value and label.
    pub fn into_search_filter_option(self) -> Option<(String, String)> {
        if !self.is_filterable || !matches!(self.scope.as_str(), "product" | "both") {
            return None;
        }
        let label = if self.label.trim().is_empty() {
            &self.code
        } else {
            &self.label
        };
        let label = format!("{label} ({})", self.code);
        Some((self.code, label))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AttributeOptionTranslationInput {
    pub locale: String,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateProductAttributeOptionInput {
    pub attribute_id: Uuid,
    pub code: String,
    pub position: i32,
    pub metadata: Value,
    pub translations: Vec<AttributeOptionTranslationInput>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProductAttributeOptionRecord {
    pub id: Uuid,
    pub attribute_id: Uuid,
    pub code: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProductAttributeOptionListRecord {
    pub id: Uuid,
    pub attribute_id: Uuid,
    pub code: String,
    pub label: String,
    pub position: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CategoryTranslationInput {
    pub locale: String,
    pub name: String,
    pub description: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateCatalogCategoryInput {
    pub parent_id: Option<Uuid>,
    pub code: String,
    pub slug: String,
    pub kind: CatalogCategoryKind,
    pub position: i32,
    pub rule_config: Value,
    pub metadata: Value,
    pub translations: Vec<CategoryTranslationInput>,
}

impl CreateCatalogCategoryInput {
    /// Decode rule text from admin transports without narrowing JSON numbers in the client.
    pub fn decode_rule_json(rule_json: Option<&str>) -> Result<Value, String> {
        let Some(rule_json) = rule_json else {
            return Ok(serde_json::json!({}));
        };
        if rule_json.len() > MAX_PRODUCT_JSON_BYTES {
            return Err("category rule JSON must not exceed 64 KiB".to_owned());
        }
        serde_json::from_str(rule_json).map_err(|error| {
            format!(
                "invalid category rule JSON at line {}, column {}",
                error.line(),
                error.column()
            )
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CatalogCategoryRecord {
    pub id: Uuid,
    pub code: String,
    pub slug: String,
    pub path: String,
    pub kind: CatalogCategoryKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CatalogCategoryListRecord {
    /// Internal Taxonomy-owned reference, never a browser URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_media_id: Option<Uuid>,
    pub id: Uuid,
    pub parent_id: Option<Uuid>,
    pub code: String,
    pub slug: String,
    pub path: String,
    pub kind: CatalogCategoryKind,
    pub name: String,
}

impl CatalogCategoryListRecord {
    /// Convert a structural category into the exact category ID and label accepted by Search.
    pub fn into_search_filter_option(self) -> Option<(String, String)> {
        if self.kind != CatalogCategoryKind::Structural {
            return None;
        }
        let label = [self.path, self.name, self.code]
            .into_iter()
            .find(|value| !value.trim().is_empty())
            .unwrap_or_default();
        Some((self.id.to_string(), label))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorefrontCategoryOption {
    pub(crate) image_media_id: Option<Uuid>,
    pub value: String,
    pub label: String,
    pub name: String,
    pub parent_id: Option<String>,
}

/// Preserve owner ordering and only publish parent links to selectable categories.
pub fn storefront_category_options(
    categories: impl IntoIterator<Item = CatalogCategoryListRecord>,
) -> Vec<StorefrontCategoryOption> {
    let mut ids = std::collections::HashSet::new();
    let entries: Vec<_> = categories
        .into_iter()
        .filter_map(|category| {
            let id = category.id;
            let parent_id = category.parent_id;
            let name = category.name.clone();
            let image_media_id = category.image_media_id;
            let (value, label) = category.into_search_filter_option()?;
            ids.insert(id);
            let name = if name.trim().is_empty() {
                label.clone()
            } else {
                name
            };
            Some((id, parent_id, value, label, name, image_media_id))
        })
        .collect();

    entries
        .into_iter()
        .map(
            |(id, parent_id, value, label, name, image_media_id)| StorefrontCategoryOption {
                image_media_id,
                value,
                label,
                name,
                parent_id: parent_id
                    .filter(|parent| *parent != id && ids.contains(parent))
                    .map(|parent| parent.to_string()),
            },
        )
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SchemaTranslationInput {
    pub locale: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateProductAttributeSchemaInput {
    pub code: String,
    pub metadata: Value,
    pub translations: Vec<SchemaTranslationInput>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProductAttributeSchemaRecord {
    pub id: Uuid,
    pub code: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProductAttributeSchemaListRecord {
    pub id: Uuid,
    pub code: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AttributeGroupTranslationInput {
    pub locale: String,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateProductAttributeSchemaGroupInput {
    pub schema_id: Uuid,
    pub code: String,
    pub position: i32,
    pub metadata: Value,
    pub translations: Vec<AttributeGroupTranslationInput>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateCategoryAttributeGroupInput {
    pub category_id: Uuid,
    pub code: String,
    pub position: i32,
    pub metadata: Value,
    pub translations: Vec<AttributeGroupTranslationInput>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProductAttributeGroupRecord {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub code: String,
}

/// Known owner-local dependencies observed in a single delete preflight snapshot.
/// An empty list is not permission to delete: host capability and route cleanup
/// still require a transaction-bound owner command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogCategoryDeleteDependency {
    ChildCategory,
    PrimaryProduct,
    ProductAssignment,
    VirtualProductAssignment,
    VirtualSubtreeRule,
    ClonedSchemaSource,
    InheritedAttributeGroup,
    ExternalAttributeGroupBinding,
    LocalSchemaAssignment,
    LocalAttributeGroup,
    LocalAttributeBinding,
    LocalSeo,
    Image,
    Cover,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCategoryDeletePreflight {
    pub category_id: Uuid,
    pub dependencies: Vec<CatalogCategoryDeleteDependency>,
}

/// Conservative hard delete of a leaf with no known Product-owned dependencies.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeleteCatalogCategoryInput {
    pub category_id: Uuid,
    pub expected_owner_revision: i64,
    pub expected_parent_id: Option<Uuid>,
    pub expected_position: i32,
}

/// Product-owned localized SEO, separate from Taxonomy copy and SEO-module overrides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCategorySeoCopy {
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCategorySeoSnapshot {
    pub category_id: Uuid,
    pub locale: String,
    /// Opaque monotonic aggregate revision, including when no locale copy exists.
    pub resource_revision: String,
    pub copy: Option<CatalogCategorySeoCopy>,
}

/// Replace both fields for one exact locale. Null or blank clears each field.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpdateCatalogCategorySeoInput {
    pub category_id: Uuid,
    pub locale: String,
    pub expected_resource_revision: String,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
}

/// Replace canonical copy for one exact locale. None description clears it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpdateCatalogCategoryCopyInput {
    pub category_id: Uuid,
    pub locale: String,
    pub expected_owner_revision: i64,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
}

/// Compare the observed placement, canonical owner revision and exact ordered destination
/// sibling snapshot before changing the hierarchy. Positions are zero-based sibling indices.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MoveCatalogCategoryInput {
    pub category_id: Uuid,
    pub expected_parent_id: Option<Uuid>,
    pub expected_position: i32,
    pub expected_owner_revision: i64,
    pub expected_destination_parent_id: Option<Uuid>,
    /// Ordered destination siblings, excluding the category being moved.
    pub expected_destination_sibling_ids: Vec<Uuid>,
    pub parent_id: Option<Uuid>,
    pub position: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCategoryPlacementRecord {
    pub category_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub position: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCategoryMoveSnapshot {
    pub category_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub position: i32,
    pub owner_revision: i64,
    pub destination_parent_id: Option<Uuid>,
    /// Current destination sibling identities in canonical order, excluding this category.
    pub destination_sibling_ids: Vec<Uuid>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SetCategorySchemaModeInput {
    pub category_id: Uuid,
    pub mode: CategorySchemaMode,
    pub schema_id: Option<Uuid>,
    pub clone_from_category_id: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BindSchemaAttributeInput {
    pub schema_id: Uuid,
    pub attribute_id: Uuid,
    pub group_code: Option<String>,
    pub is_required: bool,
    pub is_disabled: bool,
    pub position: i32,
    pub visibility_overrides: Value,
    pub validation_overrides: Value,
    pub metadata: Value,
    /// Omission preserves an existing binding; a new binding defaults to forbidden.
    #[serde(default)]
    pub variant_axis_policy: Option<VariantAxisPolicy>,
    #[serde(default)]
    pub default_variant_axis: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BindCategoryAttributeInput {
    pub category_id: Uuid,
    pub attribute_id: Uuid,
    pub group_code: Option<String>,
    pub binding_kind: CategoryAttributeBindingKind,
    pub is_required: Option<bool>,
    pub is_disabled: bool,
    pub position: Option<i32>,
    pub visibility_overrides: Value,
    pub validation_overrides: Value,
    pub metadata: Value,
    /// Omission preserves an existing binding; a new binding defaults to forbidden.
    #[serde(default)]
    pub variant_axis_policy: Option<VariantAxisPolicy>,
    #[serde(default)]
    pub default_variant_axis: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ProductAttributeValue {
    Text(String),
    Integer(i64),
    Decimal(Decimal),
    Boolean(bool),
    Date(NaiveDate),
    Datetime(DateTime<Utc>),
    Select(Uuid),
    Multiselect(Vec<Uuid>),
    Json(Value),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProductAttributeValueRecord {
    pub attribute_id: Uuid,
    pub value: Option<ProductAttributeValue>,
    pub detached: bool,
}

// Definition lifecycle contracts originally owned by Product lifecycle service.
pub const MAX_ATTRIBUTE_LIFECYCLE_ROWS: usize = 1000;
pub const MAX_ATTRIBUTE_REFERENCE_EXAMPLES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttributeDefinitionCopy {
    pub label: String,
    pub help_text: Option<String>,
    pub facet_label: Option<String>,
    pub seo_label: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttributeDefinitionPatch {
    pub translation: Option<AttributeDefinitionCopy>,
    pub is_filterable: Option<bool>,
    pub is_searchable: Option<bool>,
    pub is_sortable: Option<bool>,
    pub is_comparable: Option<bool>,
    pub show_on_storefront: Option<bool>,
    pub show_in_admin_grid: Option<bool>,
    pub search_weight: Option<i32>,
    pub position: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttributeOptionDefinitionPatch {
    pub label: Option<String>,
    pub position: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeDefinitionAction {
    Update,
    Archive,
    Restore,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateAttributeDefinitionInput {
    pub attribute_id: Uuid,
    pub option_id: Option<Uuid>,
    pub locale: String,
    pub expected_state: String,
    pub action: AttributeDefinitionAction,
    pub attribute_patch: Option<AttributeDefinitionPatch>,
    pub option_patch: Option<AttributeOptionDefinitionPatch>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttributeLifecycleRequest {
    pub attribute_id: Option<Uuid>,
    pub option_id: Option<Uuid>,
    pub include_archived: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttributeDefinition {
    pub id: Uuid,
    pub code: String,
    pub value_type: String,
    pub scope: String,
    pub is_localized: bool,
    pub is_filterable: bool,
    pub is_searchable: bool,
    pub is_sortable: bool,
    pub is_comparable: bool,
    pub show_on_storefront: bool,
    pub show_in_admin_grid: bool,
    pub search_weight: i32,
    pub position: i32,
    pub is_archived: bool,
    pub translation: Option<AttributeDefinitionCopy>,
    pub state_token: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttributeOptionDefinition {
    pub id: Uuid,
    pub attribute_id: Uuid,
    pub code: String,
    pub position: i32,
    pub is_archived: bool,
    pub attribute_archived: bool,
    /// Exact locale only. `None` is not an empty or fallback translation.
    pub label: Option<String>,
    pub state_token: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeReferenceKind {
    ProductValue,
    VariantValue,
    SchemaBinding,
    CategoryBinding,
    CloneSnapshot,
    VariantAxis,
    AllowedOption,
    AttributeGroup,
    ChannelSetting,
    OptionRule,
    VirtualCategory,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttributeReference {
    pub kind: AttributeReferenceKind,
    pub resource_id: Uuid,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttributeReferenceImpact {
    pub references: Vec<AttributeReference>,
    pub has_more: bool,
    /// False is a refusal to prove unused, never an empty successful inspection.
    pub inspection_complete: bool,
}

impl AttributeReferenceImpact {
    pub fn can_archive(&self) -> bool {
        self.inspection_complete && self.references.is_empty() && !self.has_more
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttributeLifecycleWorkspace {
    pub attributes: Vec<AttributeDefinition>,
    /// Only selected-attribute requests load this collection, including archived children.
    pub options: Option<Vec<AttributeOptionDefinition>>,
    pub impact: Option<AttributeReferenceImpact>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeDefinitionRefusal {
    Stale,
    InUse,
    InspectionLimit,
    NotFound,
    ParentArchived,
}

/// Both positive and negative decisions are durable owner receipt results. Technical/commit
/// failures remain errors and do not masquerade as an authoritative negative decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttributeDefinitionResult {
    pub attribute_id: Uuid,
    pub option_id: Option<Uuid>,
    pub applied: bool,
    pub state_token: Option<String>,
    pub refusal: Option<AttributeDefinitionRefusal>,
    pub impact: Option<AttributeReferenceImpact>,
}

/// Exact locale copy, never populated from fallback text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductTaxonomyCategoryCopy {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductTaxonomyCategoryCopySnapshot {
    pub category_id: Uuid,
    pub locale: String,
    pub owner_revision: i64,
    pub copy: Option<ProductTaxonomyCategoryCopy>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProductEffectiveFormSubject {
    Product { product_id: Uuid },
    Category { category_id: Uuid },
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ProductEffectiveFormRequest {
    pub subject: ProductEffectiveFormSubject,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProductEffectiveFormProjection {
    pub category_id: Uuid,
    pub attributes: Vec<ProductEffectiveFormAttributeProjection>,
    pub detached_attribute_ids: Vec<Uuid>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProductEffectiveFormAttributeProjection {
    pub attribute_id: Uuid,
    pub code: String,
    pub label: String,
    pub value_type: AttributeValueType,
    pub scope: String,
    pub is_localized: bool,
    pub options: Vec<ProductAttributeOptionListRecord>,
    pub group_code: Option<String>,
    pub group_label: Option<String>,
    pub is_required: bool,
    pub is_disabled: bool,
    pub position: i32,
    pub source: EffectiveAttributeSource,
    pub variant_axis_policy: String,
    pub default_variant_axis: bool,
    /// Effective validation rule object: the attribute-level `validation` merged with every
    /// schema/category `validation_overrides` that applies to this binding.
    #[serde(default)]
    pub validation: serde_json::Value,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ProductAttributeValuesRequest {
    pub product_id: Uuid,
}

/// Optional Product-owned read boundary for catalog schema directory, effective-form,
/// Product/Variant attribute-value projections, and Storefront attribute-filter resolution.
#[async_trait]
pub trait ProductCatalogSchemaReadPort: Send + Sync {
    /// Bounded administration projection, including retained archived definitions on request.
    async fn read_attribute_lifecycle(
        &self,
        context: PortContext,
        request: AttributeLifecycleRequest,
    ) -> Result<AttributeLifecycleWorkspace, PortError>;

    async fn list_attributes(
        &self,
        context: PortContext,
    ) -> Result<Vec<ProductAttributeListRecord>, PortError>;

    async fn list_categories(
        &self,
        context: PortContext,
    ) -> Result<Vec<CatalogCategoryListRecord>, PortError>;

    /// Advisory owner-local category deletion dependency snapshot.
    async fn read_category_delete_preflight(
        &self,
        _context: PortContext,
        _category_id: Uuid,
    ) -> Result<CatalogCategoryDeletePreflight, PortError> {
        Err(PortError::unavailable(
            "product.category_delete_preflight_unavailable",
            "product category deletion preflight is unavailable",
        ))
    }

    /// Exact Product SEO locale and revision, with no fallback.
    async fn read_category_seo(
        &self,
        _context: PortContext,
        _category_id: Uuid,
    ) -> Result<CatalogCategorySeoSnapshot, PortError> {
        Err(PortError::unavailable(
            "product.category_seo_unavailable",
            "product category SEO is unavailable",
        ))
    }

    /// Optional exact localized category copy and owner revision for editing.
    async fn read_category_copy(
        &self,
        _context: PortContext,
        _category_id: Uuid,
    ) -> Result<ProductTaxonomyCategoryCopySnapshot, PortError> {
        Err(PortError::unavailable(
            "product.category_copy_unavailable",
            "product category copy is unavailable",
        ))
    }

    /// Optional exact placement read for the category move compare contract.
    async fn read_category_placement(
        &self,
        _context: PortContext,
        _category_id: Uuid,
    ) -> Result<CatalogCategoryPlacementRecord, PortError> {
        Err(PortError::unavailable(
            "product.category_placement_unavailable",
            "product category placement is unavailable",
        ))
    }

    async fn read_category_move_snapshot(
        &self,
        _context: PortContext,
        _category_id: Uuid,
        _destination_parent_id: Option<Option<Uuid>>,
    ) -> Result<CatalogCategoryMoveSnapshot, PortError> {
        Err(PortError::unavailable(
            "product.category_move_snapshot_unavailable",
            "product category move snapshot is unavailable",
        ))
    }

    async fn list_schemas(
        &self,
        context: PortContext,
    ) -> Result<Vec<ProductAttributeSchemaListRecord>, PortError>;

    /// Optional effective-form projection. Existing schema-directory adapters remain
    /// source-compatible until they explicitly support this aggregate projection.
    async fn read_effective_form(
        &self,
        _context: PortContext,
        _request: ProductEffectiveFormRequest,
    ) -> Result<Option<ProductEffectiveFormProjection>, PortError> {
        Err(PortError::unavailable(
            "product.effective_form_unavailable",
            "product effective form is unavailable",
        ))
    }

    /// Optional product attribute-value projection. Existing schema-directory adapters
    /// remain source-compatible until they explicitly support this owner read.
    async fn read_product_attribute_values(
        &self,
        _context: PortContext,
        _request: ProductAttributeValuesRequest,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        Err(PortError::unavailable(
            "product.attribute_values_unavailable",
            "product attribute values are unavailable",
        ))
    }

    /// Optional Variant attribute-value projection. Existing schema-directory adapters
    /// remain source-compatible until they explicitly support this owner read.
    async fn read_variant_attribute_values(
        &self,
        _context: PortContext,
        _variant_id: Uuid,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        Err(PortError::unavailable(
            "product.variant_attribute_values_unavailable",
            "product variant attribute values are unavailable",
        ))
    }

    /// Resolves the current structural subtree; an empty result matches no products.
    async fn resolve_storefront_category_subtree(
        &self,
        _context: PortContext,
        _category_id: Uuid,
    ) -> Result<Vec<Uuid>, PortError> {
        Err(PortError::unavailable(
            "product.storefront_category_subtree_unavailable",
            "product storefront category resolution is unavailable",
        ))
    }

    /// Optional Product-owned Storefront filter resolver. Consumers receive canonical Product term
    /// expressions and never resolve attribute/option storage identities themselves.
    async fn resolve_storefront_attribute_filters(
        &self,
        _context: PortContext,
        _request: ProductStorefrontAttributeFilterResolutionRequest,
    ) -> Result<Vec<ProductResolvedAttributeFilter>, PortError> {
        Err(PortError::unavailable(
            "product.storefront_attribute_filter_resolution_unavailable",
            "product storefront attribute filter resolution is unavailable",
        ))
    }
}

/// Namespace of caller-scoped owner idempotency keys for Product mutations.
///
/// The mounted GraphQL resolvers and the Product Admin native server functions derive keys
/// through [`scoped_caller_idempotency_key`], so a native attempt and its GraphQL fallback
/// for one logical operation reach the owner with the same receipt identity.
pub const PRODUCT_CALLER_IDEMPOTENCY_NAMESPACE: &str = "commerce-graphql-product";

/// Derives the owner idempotency key for a caller-supplied key.
///
/// The digest binds tenant, actor, operation, optional product, and the trimmed caller key.
/// This deployed Product namespace deliberately retains its original digest framing: receipt keys
/// are durable, so changing their formula would orphan in-flight and replayable Product receipts
/// after an upgrade. A transition to a new framing must support both receipt identities atomically,
/// rather than silently replacing this formula. Callers must validate the caller key (non-empty,
/// bounded length) before calling this.
pub fn scoped_caller_idempotency_key(
    tenant_id: Uuid,
    user_id: Uuid,
    operation: &str,
    product_id: Option<Uuid>,
    caller_key: &str,
) -> String {
    let mut digest = Sha256::new();
    digest.update(tenant_id.as_bytes());
    digest.update(user_id.as_bytes());
    digest.update(operation.as_bytes());
    if let Some(product_id) = product_id {
        digest.update(product_id.as_bytes());
    }
    digest.update(caller_key.trim().as_bytes());
    format!(
        "{PRODUCT_CALLER_IDEMPOTENCY_NAMESPACE}:{operation}:{}",
        hex::encode(digest.finalize())
    )
}

/// Transport-neutral owner boundary for Product catalog schema writes.
///
/// Every call requires `PortCallPolicy::write()`, including a non-empty caller-owned
/// idempotency identity and deadline. Consumers must receive this capability from host
/// composition rather than constructing `ProductCatalogSchemaService` directly.
///
/// The embedded adapter durably binds all fourteen mounted Product schema writes to the
/// shared owner-operation receipt ledger. Receipt completion is committed in the same
/// Product transaction as schema/EAV rows and outbox publication using the actual result
/// recorded by the owner write method. Attribute-value writes capture their exact
/// completed projection from that active owner transaction before commit.
#[async_trait]
pub trait ProductCatalogSchemaWritePort: Send + Sync {
    /// Presentation update / reversible archive / restore of a canonical dictionary row.
    async fn update_attribute_definition(
        &self,
        context: PortContext,
        input: UpdateAttributeDefinitionInput,
    ) -> Result<AttributeDefinitionResult, PortError>;

    async fn create_attribute(
        &self,
        context: PortContext,
        input: CreateProductAttributeInput,
    ) -> Result<ProductAttributeRecord, PortError>;

    async fn create_attribute_option(
        &self,
        context: PortContext,
        input: CreateProductAttributeOptionInput,
    ) -> Result<ProductAttributeOptionRecord, PortError>;

    async fn create_category(
        &self,
        context: PortContext,
        input: CreateCatalogCategoryInput,
    ) -> Result<CatalogCategoryRecord, PortError>;

    async fn delete_category(
        &self,
        _context: PortContext,
        _input: DeleteCatalogCategoryInput,
    ) -> Result<bool, PortError> {
        Err(PortError::unavailable(
            "product.category_delete_unavailable",
            "product category deletion is unavailable",
        ))
    }

    async fn update_category_seo(
        &self,
        _context: PortContext,
        _input: UpdateCatalogCategorySeoInput,
    ) -> Result<CatalogCategorySeoSnapshot, PortError> {
        Err(PortError::unavailable(
            "product.category_seo_unavailable",
            "product category SEO is unavailable",
        ))
    }

    async fn update_category_copy(
        &self,
        _context: PortContext,
        _input: UpdateCatalogCategoryCopyInput,
    ) -> Result<ProductTaxonomyCategoryCopySnapshot, PortError> {
        Err(PortError::unavailable(
            "product.category_copy_unavailable",
            "product category copy is unavailable",
        ))
    }

    async fn move_category(
        &self,
        _context: PortContext,
        _input: MoveCatalogCategoryInput,
    ) -> Result<CatalogCategoryPlacementRecord, PortError> {
        Err(PortError::unavailable(
            "product.category_move_unavailable",
            "product category move is unavailable",
        ))
    }

    async fn create_schema(
        &self,
        context: PortContext,
        input: CreateProductAttributeSchemaInput,
    ) -> Result<ProductAttributeSchemaRecord, PortError>;

    async fn create_schema_group(
        &self,
        context: PortContext,
        input: CreateProductAttributeSchemaGroupInput,
    ) -> Result<ProductAttributeGroupRecord, PortError>;

    async fn create_category_group(
        &self,
        context: PortContext,
        input: CreateCategoryAttributeGroupInput,
    ) -> Result<ProductAttributeGroupRecord, PortError>;

    async fn set_category_schema_mode(
        &self,
        context: PortContext,
        input: SetCategorySchemaModeInput,
    ) -> Result<(), PortError>;

    async fn bind_schema_attribute(
        &self,
        context: PortContext,
        input: BindSchemaAttributeInput,
    ) -> Result<(), PortError>;

    async fn bind_category_attribute(
        &self,
        context: PortContext,
        input: BindCategoryAttributeInput,
    ) -> Result<(), PortError>;

    async fn save_product_attribute_values(
        &self,
        context: PortContext,
        product_id: Uuid,
        locale: String,
        patches: Vec<ProductAttributeValuePatch>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError>;

    async fn clear_detached_product_attribute_values(
        &self,
        context: PortContext,
        product_id: Uuid,
        locale: String,
        attribute_ids: Vec<Uuid>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError>;

    async fn save_variant_attribute_values(
        &self,
        _context: PortContext,
        _variant_id: Uuid,
        _locale: String,
        _patches: Vec<ProductAttributeValuePatch>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        Err(PortError::unavailable(
            "product.variant_attribute_values_unavailable",
            "product variant attribute values are unavailable",
        ))
    }

    async fn clear_detached_variant_attribute_values(
        &self,
        _context: PortContext,
        _variant_id: Uuid,
        _locale: String,
        _attribute_ids: Vec<Uuid>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        Err(PortError::unavailable(
            "product.variant_attribute_values_unavailable",
            "product variant attribute values are unavailable",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deployed_caller_key_is_byte_for_byte_stable() {
        let key = scoped_caller_idempotency_key(
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            "create_attribute",
            Some(Uuid::from_u128(3)),
            " key ",
        );
        assert_eq!(
            key,
            "commerce-graphql-product:create_attribute:f92c4ad007e0638bd89cf2db4d959a103773aa29913bfda082358a4371d11560"
        );
        assert_ne!(
            key,
            scoped_caller_idempotency_key(
                Uuid::from_u128(1),
                Uuid::from_u128(2),
                "create_attribute",
                None,
                "key",
            )
        );
    }

    #[test]
    fn rule_json_remains_bounded_and_preserves_integer_precision() {
        assert_eq!(
            CreateCatalogCategoryInput::decode_rule_json(None).unwrap(),
            serde_json::json!({})
        );
        let rule =
            CreateCatalogCategoryInput::decode_rule_json(Some(r#"{"price_min":9007199254740993}"#))
                .unwrap();
        assert_eq!(rule["price_min"].as_i64(), Some(9007199254740993));
        assert!(CreateCatalogCategoryInput::decode_rule_json(Some("{")).is_err());
        assert!(
            CreateCatalogCategoryInput::decode_rule_json(Some(
                &" ".repeat(MAX_PRODUCT_JSON_BYTES + 1)
            ))
            .is_err()
        );
    }

    #[test]
    fn lifecycle_dto_keeps_strict_camel_case_and_refusal_shape() {
        let input = AttributeLifecycleRequest {
            attribute_id: Some(Uuid::from_u128(1)),
            option_id: None,
            include_archived: true,
        };
        let json = serde_json::to_value(&input).unwrap();
        assert_eq!(json["includeArchived"], true);
        assert!(json.get("include_archived").is_none());
        let mut extra = json.clone();
        extra["unknown"] = serde_json::json!(true);
        assert!(serde_json::from_value::<AttributeLifecycleRequest>(extra).is_err());
        assert_eq!(
            serde_json::to_value(AttributeDefinitionRefusal::ParentArchived).unwrap(),
            "parent_archived"
        );
        assert!(!AttributeReferenceImpact::default().can_archive());
    }
}
