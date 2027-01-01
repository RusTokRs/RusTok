use serde_json::Value as JsonValue;
use uuid::Uuid;

/// Service-layer representation of a field definition.
///
/// Kept outside GraphQL types so registry contracts stay transport-agnostic.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FieldDefinitionView {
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
}

rustok_api::impl_field_definition_source!(FieldDefinitionView);

/// Source shape for converting persisted field-definition rows into Flex views.
pub trait FieldDefinitionViewSource {
    fn id(&self) -> Uuid;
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
    fn created_at(&self) -> String;
    fn updated_at(&self) -> String;
}

impl FieldDefinitionView {
    pub fn from_source<T: FieldDefinitionViewSource>(source: &T) -> Self {
        Self {
            id: source.id(),
            field_key: source.field_key().to_string(),
            field_type: source.field_type().to_string(),
            label: source.label().clone(),
            description: source.description().cloned(),
            is_localized: source.is_localized(),
            is_required: source.is_required(),
            default_value: source.default_value().cloned(),
            validation: source.validation().cloned(),
            position: source.position(),
            is_active: source.is_active(),
            created_at: source.created_at(),
            updated_at: source.updated_at(),
        }
    }
}

/// Transport-agnostic input for creating a field definition.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CreateFieldDefinitionCommand {
    pub field_key: String,
    pub field_type: rustok_api::field_schema::FieldType,
    pub label: std::collections::HashMap<String, String>,
    pub description: Option<std::collections::HashMap<String, String>>,
    pub is_localized: bool,
    pub is_required: bool,
    pub default_value: Option<JsonValue>,
    pub validation: Option<rustok_api::field_schema::ValidationRule>,
    pub position: Option<i32>,
}

/// Transport-agnostic input for updating a field definition.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UpdateFieldDefinitionCommand {
    pub label: Option<std::collections::HashMap<String, String>>,
    pub description: Option<std::collections::HashMap<String, String>>,
    pub is_localized: Option<bool>,
    pub is_required: Option<bool>,
    pub default_value: Option<JsonValue>,
    pub validation: Option<rustok_api::field_schema::ValidationRule>,
    pub position: Option<i32>,
    pub is_active: Option<bool>,
    /// Explicit request to prove existing values under the selected owner fence.
    pub verify_existing_values: bool,
}

/// Retained inactive definitions are included in the administrative directory.
pub const MAX_TOTAL_ATTACHED_FIELDS: usize = 500;

/// This directory differs from the active schema used by aggregate writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FlexDefinitionLookup {
    All,
    ById(Uuid),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FlexDefinitionReadRequest {
    pub tenant_id: Uuid,
    pub entity_type: String,
    pub lookup: FlexDefinitionLookup,
}

impl FlexDefinitionReadRequest {
    pub fn validate(&self, context: &rustok_api::PortContext) -> Result<(), rustok_api::PortError> {
        use rustok_api::PortError;
        context.require_read_semantics()?;
        crate::validate_generic_schema_scope(self.tenant_id, &self.entity_type)?;
        if Uuid::parse_str(&context.tenant_id).ok() != Some(self.tenant_id) {
            return Err(PortError::forbidden(
                "flex.definition_tenant_mismatch",
                "Flex definition tenant does not match caller",
            ));
        }
        if matches!(self.lookup, FlexDefinitionLookup::ById(id) if id.is_nil()) {
            return Err(PortError::validation(
                "flex.definition_identity_invalid",
                "Flex definition identity is invalid",
            ));
        }
        Ok(())
    }
}

/// Even an empty list or missing point read proves which scope was observed.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FlexDefinitionReadProjection {
    pub request: FlexDefinitionReadRequest,
    pub definitions: Vec<FieldDefinitionView>,
}

impl FlexDefinitionReadProjection {
    pub fn verify_for(
        &self,
        request: &FlexDefinitionReadRequest,
    ) -> Result<(), rustok_api::PortError> {
        use std::collections::HashSet;
        let invalid = || {
            rustok_api::PortError::invariant_violation(
                "flex.definition_projection_invalid",
                "Flex definition directory evidence is invalid",
            )
        };
        if &self.request != request || self.definitions.len() > MAX_TOTAL_ATTACHED_FIELDS {
            return Err(invalid());
        }
        if let FlexDefinitionLookup::ById(id) = request.lookup {
            if self.definitions.len() > 1 || self.definitions.iter().any(|row| row.id != id) {
                return Err(invalid());
            }
        }
        let mut keys = HashSet::with_capacity(self.definitions.len());
        let mut ids = HashSet::with_capacity(self.definitions.len());
        if self.definitions.iter().any(|row| {
            row.id.is_nil()
                || row.field_key.is_empty()
                || !ids.insert(row.id)
                || !keys.insert(row.field_key.as_str())
        }) || self.definitions.windows(2).any(|rows| {
            (rows[0].position, rows[0].field_key.as_str())
                > (rows[1].position, rows[1].field_key.as_str())
        }) {
            return Err(invalid());
        }
        Ok(())
    }
}

/// Selected administrative observation, not a replacement for a transactional
/// schema lease or permission to perform a mutation.
#[async_trait::async_trait]
pub trait FlexDefinitionReadPort: Send + Sync {
    async fn read_definitions(
        &self,
        context: rustok_api::PortContext,
        request: FlexDefinitionReadRequest,
    ) -> Result<FlexDefinitionReadProjection, rustok_api::PortError>;
}
pub type SharedFlexDefinitionReadPort = std::sync::Arc<dyn FlexDefinitionReadPort>;

#[cfg(test)]
mod directory_tests {
    use super::*;
    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use std::time::Duration;

    fn context(tenant: Uuid) -> PortContext {
        PortContext::new(
            tenant.to_string(),
            PortActor::system(),
            "en",
            "definition-read",
        )
        .with_deadline(Duration::from_secs(1))
    }

    fn row(id: Uuid, key: &str, position: i32) -> FieldDefinitionView {
        FieldDefinitionView {
            id,
            field_key: key.into(),
            field_type: "text".into(),
            label: serde_json::json!({"en": "Label"}),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position,
            is_active: false,
            created_at: "2027-01-01T00:00:00Z".into(),
            updated_at: "2027-01-01T00:00:00Z".into(),
        }
    }

    #[test]
    fn directory_scope_and_missing_point_are_exact() {
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        let request = FlexDefinitionReadRequest {
            tenant_id: tenant,
            entity_type: "product".into(),
            lookup: FlexDefinitionLookup::ById(id),
        };
        request.validate(&context(tenant)).unwrap();
        assert_eq!(
            request.validate(&context(Uuid::new_v4())).unwrap_err().kind,
            PortErrorKind::Forbidden
        );
        let mut result = FlexDefinitionReadProjection {
            request: request.clone(),
            definitions: vec![],
        };
        result.verify_for(&request).unwrap();
        result.request.entity_type = "taxonomy.category".into();
        assert!(result.verify_for(&request).is_err());
        result.request = request.clone();
        result.definitions.push(row(Uuid::new_v4(), "other", 0));
        assert!(result.verify_for(&request).is_err());
        result.definitions = vec![row(id, "inactive", 0)];
        result.verify_for(&request).unwrap();
    }

    #[test]
    fn directory_is_bounded_unique_and_ordered_including_inactive_rows() {
        let request = FlexDefinitionReadRequest {
            tenant_id: Uuid::new_v4(),
            entity_type: "taxonomy.category".into(),
            lookup: FlexDefinitionLookup::All,
        };
        let a = row(Uuid::new_v4(), "first", 1);
        let b = row(Uuid::new_v4(), "second", 2);
        let mut result = FlexDefinitionReadProjection {
            request: request.clone(),
            definitions: vec![a.clone(), b.clone()],
        };
        result.verify_for(&request).unwrap();
        result.definitions.reverse();
        assert!(result.verify_for(&request).is_err());
        result.definitions = vec![a.clone(), a.clone()];
        assert!(result.verify_for(&request).is_err());
        result.definitions = (0..=MAX_TOTAL_ATTACHED_FIELDS)
            .map(|i| row(Uuid::new_v4(), &format!("row_{i}"), i as i32))
            .collect();
        assert!(result.verify_for(&request).is_err());
    }
}
