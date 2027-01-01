use async_graphql::{ComplexObject, Enum, InputObject, SimpleObject};
use serde_json::Value as JsonValue;
use uuid::Uuid;

use crate::{
    FieldDefinitionView, FlexAttachedFieldPolicyResolution, FlexDataClassification, FlexEntryView,
    FlexSchemaView, FlexStandaloneFieldPolicyResolution,
};

#[derive(Debug, Clone, SimpleObject)]
#[graphql(complex)]
pub struct FieldDefinitionObject {
    pub id: Uuid,
    pub field_key: String,
    pub field_type: String,
    pub label: JsonValue,
    pub description: Option<JsonValue>,
    pub is_localized: bool,
    pub is_required: bool,
    pub default_value: Option<JsonValue>,
    pub validation: Option<JsonValue>,
    pub position: i32,
    pub is_active: bool,
    pub created_at: String,
    pub updated_at: String,
    #[graphql(skip)]
    revision_proof: Result<String, rustok_api::PortError>,
}

impl From<FieldDefinitionView> for FieldDefinitionObject {
    fn from(view: FieldDefinitionView) -> Self {
        let revision_proof = flex_ports::definition_revision(&view);
        Self {
            id: view.id,
            field_key: view.field_key,
            field_type: view.field_type,
            label: view.label,
            description: view.description,
            is_localized: view.is_localized,
            is_required: view.is_required,
            default_value: view.default_value,
            validation: view.validation,
            position: view.position,
            is_active: view.is_active,
            created_at: view.created_at,
            updated_at: view.updated_at,
            revision_proof,
        }
    }
}

#[ComplexObject]
impl FieldDefinitionObject {
    /// Opaque predecessor token for receipt-bound definition mutations.
    async fn revision(&self) -> async_graphql::Result<String> {
        self.revision_proof
            .clone()
            .map_err(super::map_flex_definition_read_error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum AttachedFieldDataClassification {
    Public,
    TenantPrivate,
    Personal,
    Sensitive,
    Secret,
    ImmutableTransaction,
}

impl From<FlexDataClassification> for AttachedFieldDataClassification {
    fn from(value: FlexDataClassification) -> Self {
        match value {
            FlexDataClassification::Public => Self::Public,
            FlexDataClassification::TenantPrivate => Self::TenantPrivate,
            FlexDataClassification::Personal => Self::Personal,
            FlexDataClassification::Sensitive => Self::Sensitive,
            FlexDataClassification::Secret => Self::Secret,
            FlexDataClassification::ImmutableTransaction => Self::ImmutableTransaction,
        }
    }
}

impl From<AttachedFieldDataClassification> for FlexDataClassification {
    fn from(value: AttachedFieldDataClassification) -> Self {
        match value {
            AttachedFieldDataClassification::Public => Self::Public,
            AttachedFieldDataClassification::TenantPrivate => Self::TenantPrivate,
            AttachedFieldDataClassification::Personal => Self::Personal,
            AttachedFieldDataClassification::Sensitive => Self::Sensitive,
            AttachedFieldDataClassification::Secret => Self::Secret,
            AttachedFieldDataClassification::ImmutableTransaction => Self::ImmutableTransaction,
        }
    }
}

#[derive(Debug, Clone, SimpleObject)]
pub struct AttachedFieldPolicyObject {
    pub entity_type: String,
    pub field_key: String,
    pub classification: AttachedFieldDataClassification,
    pub ai_export_allowed: bool,
    /// False means the effective fail-closed default is in force and no policy row exists.
    pub explicit: bool,
}

impl AttachedFieldPolicyObject {
    pub(crate) fn from_resolution(
        entity_type: String,
        field_key: String,
        resolution: FlexAttachedFieldPolicyResolution,
    ) -> Self {
        Self {
            entity_type,
            field_key,
            classification: resolution.policy.classification.into(),
            ai_export_allowed: resolution.policy.ai_export_allowed,
            explicit: resolution.explicit,
        }
    }
}

#[derive(Debug, Clone, InputObject)]
pub struct SetAttachedFieldPolicyInput {
    pub entity_type: Option<String>,
    pub field_key: String,
    pub classification: AttachedFieldDataClassification,
    pub ai_export_allowed: bool,
}

#[derive(Debug, Clone, InputObject)]
pub struct ResetAttachedFieldPolicyInput {
    pub entity_type: Option<String>,
    pub field_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum StandaloneFieldDataClassification {
    Public,
    TenantPrivate,
    Personal,
    Sensitive,
    Secret,
    ImmutableTransaction,
}

impl From<FlexDataClassification> for StandaloneFieldDataClassification {
    fn from(value: FlexDataClassification) -> Self {
        match value {
            FlexDataClassification::Public => Self::Public,
            FlexDataClassification::TenantPrivate => Self::TenantPrivate,
            FlexDataClassification::Personal => Self::Personal,
            FlexDataClassification::Sensitive => Self::Sensitive,
            FlexDataClassification::Secret => Self::Secret,
            FlexDataClassification::ImmutableTransaction => Self::ImmutableTransaction,
        }
    }
}

impl From<StandaloneFieldDataClassification> for FlexDataClassification {
    fn from(value: StandaloneFieldDataClassification) -> Self {
        match value {
            StandaloneFieldDataClassification::Public => Self::Public,
            StandaloneFieldDataClassification::TenantPrivate => Self::TenantPrivate,
            StandaloneFieldDataClassification::Personal => Self::Personal,
            StandaloneFieldDataClassification::Sensitive => Self::Sensitive,
            StandaloneFieldDataClassification::Secret => Self::Secret,
            StandaloneFieldDataClassification::ImmutableTransaction => Self::ImmutableTransaction,
        }
    }
}

#[derive(Debug, Clone, SimpleObject)]
pub struct StandaloneFieldPolicyObject {
    pub schema_id: Uuid,
    pub field_key: String,
    pub classification: StandaloneFieldDataClassification,
    pub ai_export_allowed: bool,
    /// False means the effective fail-closed default is in force and no policy row exists.
    pub explicit: bool,
}

impl StandaloneFieldPolicyObject {
    pub(crate) fn from_resolution(
        schema_id: Uuid,
        field_key: String,
        resolution: FlexStandaloneFieldPolicyResolution,
    ) -> Self {
        Self {
            schema_id,
            field_key,
            classification: resolution.policy.classification.into(),
            ai_export_allowed: resolution.policy.ai_export_allowed,
            explicit: resolution.explicit,
        }
    }
}

#[derive(Debug, Clone, InputObject)]
pub struct SetStandaloneFieldPolicyInput {
    pub schema_id: Uuid,
    pub field_key: String,
    pub classification: StandaloneFieldDataClassification,
    pub ai_export_allowed: bool,
}

#[derive(Debug, Clone, InputObject)]
pub struct ResetStandaloneFieldPolicyInput {
    pub schema_id: Uuid,
    pub field_key: String,
}

#[derive(Debug, Clone, SimpleObject)]
pub struct AttachedValuesObject {
    pub entity_type: String,
    pub entity_id: Uuid,
    pub values: Option<JsonValue>,
}

#[derive(Debug, Clone, SimpleObject)]
pub struct FlexSchemaObject {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub fields_config: JsonValue,
    pub settings: JsonValue,
    pub is_active: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl From<FlexSchemaView> for FlexSchemaObject {
    fn from(view: FlexSchemaView) -> Self {
        Self {
            id: view.id,
            slug: view.slug,
            name: view.name,
            description: view.description,
            fields_config: serde_json::to_value(view.fields_config)
                .unwrap_or_else(|_| JsonValue::Array(Vec::new())),
            settings: view.settings,
            is_active: view.is_active,
            created_at: view.created_at,
            updated_at: view.updated_at,
        }
    }
}

#[derive(Debug, Clone, SimpleObject)]
pub struct FlexEntryObject {
    pub id: Uuid,
    pub schema_id: Uuid,
    pub entity_type: Option<String>,
    pub entity_id: Option<Uuid>,
    pub data: JsonValue,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

impl From<FlexEntryView> for FlexEntryObject {
    fn from(view: FlexEntryView) -> Self {
        Self {
            id: view.id,
            schema_id: view.schema_id,
            entity_type: view.entity_type,
            entity_id: view.entity_id,
            data: view.data,
            status: view.status,
            created_at: view.created_at,
            updated_at: view.updated_at,
        }
    }
}

#[derive(Debug, Clone, InputObject)]
pub struct CreateFlexSchemaInput {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub fields_config: JsonValue,
    pub settings: Option<JsonValue>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone, InputObject)]
pub struct UpdateFlexSchemaInput {
    pub name: Option<String>,
    pub description: Option<String>,
    pub fields_config: Option<JsonValue>,
    pub settings: Option<JsonValue>,
    pub is_active: Option<bool>,
    /// Prove all retained exact values before admitting narrower constraints.
    pub verify_existing_values: Option<bool>,
}

#[derive(Debug, Clone, InputObject)]
pub struct CreateFlexEntryInput {
    pub schema_id: Uuid,
    pub entity_type: Option<String>,
    pub entity_id: Option<Uuid>,
    pub data: JsonValue,
    pub status: Option<String>,
}

#[derive(Debug, Clone, InputObject)]
pub struct UpdateFlexEntryInput {
    pub data: Option<JsonValue>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, InputObject)]
pub struct UpdateAttachedValuesInput {
    pub entity_type: Option<String>,
    pub entity_id: Uuid,
    pub locale: String,
    pub values: Option<JsonValue>,
}

#[derive(Debug, Clone, SimpleObject)]
pub struct DeleteFlexPayload {
    pub success: bool,
}

#[derive(Debug, Clone, SimpleObject)]
pub struct DeleteFieldDefinitionPayload {
    pub success: bool,
}

#[derive(Debug, Clone, InputObject)]
pub struct CreateFieldDefinitionInput {
    /// Stable caller-owned identity for retries of the exact creation.
    pub idempotency_key: String,
    pub entity_type: Option<String>,
    pub field_key: String,
    pub field_type: String,
    pub label: JsonValue,
    pub description: Option<JsonValue>,
    #[graphql(default)]
    pub is_localized: bool,
    #[graphql(default)]
    pub is_required: bool,
    pub default_value: Option<JsonValue>,
    pub validation: Option<JsonValue>,
    pub position: Option<i32>,
}

#[derive(Debug, Clone, InputObject)]
pub struct FlexDefinitionOrderInput {
    pub definition_id: Uuid,
    pub expected_revision: String,
}

#[derive(Debug, Clone, InputObject)]
pub struct UpdateFieldDefinitionInput {
    /// Stable caller-owned key for exact update replay.
    pub idempotency_key: String,
    /// Revision read from the current FieldDefinition Object.
    pub expected_revision: String,
    pub entity_type: Option<String>,
    pub label: Option<JsonValue>,
    pub description: Option<JsonValue>,
    pub is_localized: Option<bool>,
    pub is_required: Option<bool>,
    pub default_value: Option<JsonValue>,
    pub validation: Option<JsonValue>,
    pub position: Option<i32>,
    pub is_active: Option<bool>,
    /// Prove all retained exact values before admitting narrower constraints.
    pub verify_existing_values: Option<bool>,
}
