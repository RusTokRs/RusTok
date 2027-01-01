//! Raw definition shape shared by attached-field wire DTOs and model adapters.

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::HashMap;

/// Source shape for converting persisted rows into portable core field definitions.
pub trait FieldDefinitionSource {
    fn field_key(&self) -> &str;
    fn field_type(&self) -> &str;
    fn label(&self) -> &JsonValue;
    fn description(&self) -> Option<&JsonValue>;
    fn is_localized(&self) -> bool;
    fn is_required(&self) -> bool;
    fn default_value(&self) -> Option<&JsonValue>;
    fn validation(&self) -> Option<&JsonValue>;
    fn position(&self) -> i32;
    fn is_active(&self) -> bool;
}

#[macro_export]
macro_rules! impl_field_definition_source {
    ($model:ty) => {
        impl $crate::field_schema::FieldDefinitionSource for $model {
            fn field_key(&self) -> &str {
                &self.field_key
            }

            fn field_type(&self) -> &str {
                &self.field_type
            }

            fn label(&self) -> &serde_json::Value {
                &self.label
            }

            fn description(&self) -> Option<&serde_json::Value> {
                self.description.as_ref()
            }

            fn is_localized(&self) -> bool {
                self.is_localized
            }

            fn is_required(&self) -> bool {
                self.is_required
            }

            fn default_value(&self) -> Option<&serde_json::Value> {
                self.default_value.as_ref()
            }

            fn validation(&self) -> Option<&serde_json::Value> {
                self.validation.as_ref()
            }

            fn position(&self) -> i32 {
                self.position
            }

            fn is_active(&self) -> bool {
                self.is_active
            }
        }
    };
}

/// Supported field types for custom fields.
/// Shared platform contract — used by any module that needs
/// runtime-defined field types.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    /// Single-line text
    Text,
    /// Multi-line text
    Textarea,
    /// Integer number (i64)
    Integer,
    /// Decimal number (f64)
    Decimal,
    /// true/false
    Boolean,
    /// ISO 8601 date (YYYY-MM-DD)
    Date,
    /// ISO 8601 date-time
    DateTime,
    /// URL (format validated)
    Url,
    /// Email (format validated)
    Email,
    /// Phone (free-form with optional regex pattern)
    Phone,
    /// Single select from options list
    Select,
    /// Multi select from options list
    MultiSelect,
    /// Color hex (#RRGGBB)
    Color,
    /// Arbitrary JSON (any value accepted)
    Json,
}

impl FieldType {
    /// Returns the canonical snake_case string representation of this field type.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Textarea => "textarea",
            Self::Integer => "integer",
            Self::Decimal => "decimal",
            Self::Boolean => "boolean",
            Self::Date => "date",
            Self::DateTime => "date_time",
            Self::Url => "url",
            Self::Email => "email",
            Self::Phone => "phone",
            Self::Select => "select",
            Self::MultiSelect => "multi_select",
            Self::Color => "color",
            Self::Json => "json",
        }
    }

    /// Returns `true` if this type requires `options` in [`ValidationRule`].
    pub fn requires_options(&self) -> bool {
        matches!(self, Self::Select | Self::MultiSelect)
    }

    /// Returns `true` if `min`/`max` in [`ValidationRule`] applies to string
    /// length rather than numeric value. For [`FieldType::MultiSelect`] min/max
    /// instead applies to the number of selected items.
    pub fn min_max_is_length(&self) -> bool {
        matches!(
            self,
            Self::Text | Self::Textarea | Self::Url | Self::Email | Self::Phone
        )
    }

    /// Returns `true` if this type supports regex `pattern` validation.
    pub fn supports_pattern(&self) -> bool {
        matches!(self, Self::Text | Self::Textarea | Self::Phone)
    }
}

// ---------------------------------------------------------------------------
// ValidationRule & SelectOption
// ---------------------------------------------------------------------------

/// Validation constraints attached to a runtime field definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ValidationRule {
    /// Minimum value (numeric) or minimum length (string/array).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Maximum value (numeric) or maximum length (string/array).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// Regex pattern (Text, Textarea, Phone only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    /// Allowed options (Select, MultiSelect only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<SelectOption>>,
    /// Localized custom error message override: `{"en": "…", "ru": "…"}`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<HashMap<String, String>>,
}

/// A single selectable option for [`FieldType::Select`] / [`FieldType::MultiSelect`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectOption {
    /// Machine-readable value stored in metadata.
    pub value: String,
    /// Localized display labels: `{"en": "Male", "ru": "Мужской"}`.
    pub label: HashMap<String, String>,
}
