//! Receipt-bound public create command for the selected attached-definition owner.
use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    CreateFieldDefinitionCommand, FieldDefinitionView, UpdateFieldDefinitionCommand,
    validate_generic_schema_scope,
};

const DEFINITION_COMMAND_NAMESPACE: Uuid = Uuid::from_u128(0x23c56f67_9637_48c9_b6ab_0cac9c771e78);
pub const MAX_DEFINITION_COMMAND_KEY_BYTES: usize = 256;

/// Tenant-scoped operation identity. Same key with different command or
/// actor must conflict, never acquire a new identity.
pub fn definition_operation_id(context: &PortContext) -> Result<Uuid, PortError> {
    context.require_write_semantics()?;
    let tenant = Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| PortError::validation("flex.tenant_id_invalid", "Flex tenant is invalid"))?;
    let key = context.idempotency_key.as_deref().unwrap_or_default();
    if key.len() > MAX_DEFINITION_COMMAND_KEY_BYTES || key.trim() != key {
        return Err(PortError::validation(
            "flex.definition_operation_key_invalid",
            "Flex definition operation key is invalid",
        ));
    }
    let scope = Uuid::new_v5(&DEFINITION_COMMAND_NAMESPACE, tenant.as_bytes());
    Ok(Uuid::new_v5(&scope, key.as_bytes()))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlexDefinitionCreateRequest {
    pub tenant_id: Uuid,
    pub entity_type: String,
    pub actor_id: Uuid,
    pub operation_id: Uuid,
    pub command: CreateFieldDefinitionCommand,
}

fn validate_command_scope(
    context: &PortContext,
    tenant_id: Uuid,
    entity_type: &str,
    actor_id: Uuid,
    operation_id: Uuid,
) -> Result<(), PortError> {
    validate_generic_schema_scope(tenant_id, entity_type)?;
    let expected_operation = definition_operation_id(context)?;
    if Uuid::parse_str(&context.tenant_id).ok() != Some(tenant_id)
        || context.actor.kind != PortActorKind::User
        || actor_id.is_nil()
        || Uuid::parse_str(&context.actor.id).ok() != Some(actor_id)
    {
        return Err(PortError::forbidden(
            "flex.definition_command_scope_mismatch",
            "Flex definition command requires the exact tenant and user",
        ));
    }
    if operation_id != expected_operation || operation_id.is_nil() {
        return Err(PortError::validation(
            "flex.definition_operation_id_invalid",
            "Flex definition operation identity is invalid",
        ));
    }
    Ok(())
}

impl FlexDefinitionCreateRequest {
    pub fn validate(&self, context: &PortContext) -> Result<(), PortError> {
        validate_command_scope(
            context,
            self.tenant_id,
            &self.entity_type,
            self.actor_id,
            self.operation_id,
        )
    }
}

/// Immutable snapshot persisted with the defining mutation and its Outbox
/// envelope. Later updates/deactivation cannot change this historical receipt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlexDefinitionCreateReceipt {
    pub request: FlexDefinitionCreateRequest,
    pub definition: FieldDefinitionView,
    pub event_id: Uuid,
}

impl FlexDefinitionCreateReceipt {
    pub fn verify_for(&self, request: &FlexDefinitionCreateRequest) -> Result<(), PortError> {
        let invalid = || {
            PortError::invariant_violation(
                "flex.definition_create_receipt_invalid",
                "Flex create receipt does not match the admitted command",
            )
        };
        let command = &request.command;
        let row = &self.definition;
        let label = serde_json::to_value(&command.label).map_err(|_| invalid())?;
        let description = command
            .description
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| invalid())?;
        let validation = command
            .validation
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| invalid())?;
        if &self.request != request
            || self.event_id.is_nil()
            || row.id.is_nil()
            || !row.is_active
            || row.field_key != command.field_key
            || row.field_type != command.field_type.as_str()
            || row.label != label
            || row.description != description
            || row.is_localized != command.is_localized
            || row.is_required != command.is_required
            || row.default_value != command.default_value
            || row.validation != validation
            || command
                .position
                .is_some_and(|position| position != row.position)
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[async_trait]
pub trait FlexDefinitionCreatePort: Send + Sync {
    async fn create_definition(
        &self,
        context: PortContext,
        request: FlexDefinitionCreateRequest,
    ) -> Result<FlexDefinitionCreateReceipt, PortError>;
}

pub type SharedFlexDefinitionCreatePort = Arc<dyn FlexDefinitionCreatePort>;

/// Canonical compare-and-swap token for the complete persisted definition.
/// This uses the shared sorted JSON digest, not an untrusted client timestamp
/// or a digest of only the changed fields.
pub fn definition_revision(view: &FieldDefinitionView) -> Result<String, PortError> {
    rustok_api::manifest_hash::hash_manifest(&("flex.definition.snapshot.v1", view)).map_err(|_| {
        PortError::invariant_violation(
            "flex.definition_revision_invalid",
            "Flex definition revision cannot be verified",
        )
    })
}

fn valid_revision(revision: &str) -> bool {
    revision.len() == 64
        && revision
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlexDefinitionUpdateRequest {
    pub tenant_id: Uuid,
    pub entity_type: String,
    pub actor_id: Uuid,
    pub operation_id: Uuid,
    pub definition_id: Uuid,
    pub expected_revision: String,
    pub command: UpdateFieldDefinitionCommand,
}

impl FlexDefinitionUpdateRequest {
    pub fn validate(&self, context: &PortContext) -> Result<(), PortError> {
        validate_command_scope(
            context,
            self.tenant_id,
            &self.entity_type,
            self.actor_id,
            self.operation_id,
        )?;
        if self.definition_id.is_nil() || !valid_revision(&self.expected_revision) {
            return Err(PortError::validation(
                "flex.definition_predecessor_invalid",
                "Flex update requires an exact expected definition revision",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlexDefinitionUpdateReceipt {
    pub request: FlexDefinitionUpdateRequest,
    pub previous: FieldDefinitionView,
    pub definition: FieldDefinitionView,
    pub event_id: Uuid,
}

impl FlexDefinitionUpdateReceipt {
    pub fn verify_for(&self, request: &FlexDefinitionUpdateRequest) -> Result<(), PortError> {
        let invalid = || {
            PortError::invariant_violation(
                "flex.definition_update_receipt_invalid",
                "Flex update receipt does not match the admitted command",
            )
        };
        let before = &self.previous;
        let after = &self.definition;
        let cmd = &request.command;
        let label = cmd
            .label
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| invalid())?
            .unwrap_or_else(|| before.label.clone());
        let description = cmd
            .description
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| invalid())?
            .or_else(|| before.description.clone());
        let validation = cmd
            .validation
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| invalid())?
            .or_else(|| before.validation.clone());
        if &self.request != request
            || self.event_id.is_nil()
            || before.id != request.definition_id
            || after.id != before.id
            || after.field_key != before.field_key
            || after.field_type != before.field_type
            || after.created_at != before.created_at
            || definition_revision(before)? != request.expected_revision
            || definition_revision(after)? == request.expected_revision
            || after.label != label
            || after.description != description
            || after.validation != validation
            || after.default_value
                != cmd
                    .default_value
                    .clone()
                    .or_else(|| before.default_value.clone())
            || after.is_localized != cmd.is_localized.unwrap_or(before.is_localized)
            || after.is_required != cmd.is_required.unwrap_or(before.is_required)
            || after.position != cmd.position.unwrap_or(before.position)
            || after.is_active != cmd.is_active.unwrap_or(before.is_active)
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[async_trait]
pub trait FlexDefinitionUpdatePort: Send + Sync {
    async fn update_definition(
        &self,
        context: PortContext,
        request: FlexDefinitionUpdateRequest,
    ) -> Result<FlexDefinitionUpdateReceipt, PortError>;
}
pub type SharedFlexDefinitionUpdatePort = Arc<dyn FlexDefinitionUpdatePort>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexDefinitionDeactivateRequest {
    pub tenant_id: Uuid,
    pub entity_type: String,
    pub actor_id: Uuid,
    pub operation_id: Uuid,
    pub definition_id: Uuid,
    pub expected_revision: String,
}

impl FlexDefinitionDeactivateRequest {
    pub fn validate(&self, context: &PortContext) -> Result<(), PortError> {
        validate_command_scope(
            context,
            self.tenant_id,
            &self.entity_type,
            self.actor_id,
            self.operation_id,
        )?;
        if self.definition_id.is_nil() || !valid_revision(&self.expected_revision) {
            return Err(PortError::validation(
                "flex.definition_predecessor_invalid",
                "Flex deactivation requires an exact expected definition revision",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlexDefinitionDeactivateReceipt {
    pub request: FlexDefinitionDeactivateRequest,
    pub previous: FieldDefinitionView,
    pub definition: FieldDefinitionView,
    pub event_id: Uuid,
}

impl FlexDefinitionDeactivateReceipt {
    pub fn verify_for(&self, request: &FlexDefinitionDeactivateRequest) -> Result<(), PortError> {
        let invalid = || {
            PortError::invariant_violation(
                "flex.definition_deactivate_receipt_invalid",
                "Flex deactivation receipt does not match the admitted command",
            )
        };
        let mut expected = self.previous.clone();
        expected.is_active = false;
        expected.updated_at = self.definition.updated_at.clone();
        if &self.request != request
            || self.event_id.is_nil()
            || self.previous.id != request.definition_id
            || definition_revision(&self.previous)? != request.expected_revision
            || definition_revision(&self.definition)? == request.expected_revision
            || self.definition != expected
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[async_trait]
pub trait FlexDefinitionDeactivatePort: Send + Sync {
    async fn deactivate_definition(
        &self,
        context: PortContext,
        request: FlexDefinitionDeactivateRequest,
    ) -> Result<FlexDefinitionDeactivateReceipt, PortError>;
}
pub type SharedFlexDefinitionDeactivatePort = Arc<dyn FlexDefinitionDeactivatePort>;

/// Desired ordering and exact revision of each member of the full directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexDefinitionOrderItem {
    pub definition_id: Uuid,
    pub expected_revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexDefinitionReorderRequest {
    pub tenant_id: Uuid,
    pub entity_type: String,
    pub actor_id: Uuid,
    pub operation_id: Uuid,
    pub items: Vec<FlexDefinitionOrderItem>,
}

impl FlexDefinitionReorderRequest {
    pub fn validate(&self, context: &PortContext) -> Result<(), PortError> {
        validate_command_scope(
            context,
            self.tenant_id,
            &self.entity_type,
            self.actor_id,
            self.operation_id,
        )?;
        let mut ids = std::collections::HashSet::new();
        if self.items.len() > crate::MAX_TOTAL_ATTACHED_FIELDS
            || self.items.iter().any(|item| {
                item.definition_id.is_nil()
                    || !valid_revision(&item.expected_revision)
                    || !ids.insert(item.definition_id)
            })
        {
            return Err(PortError::validation(
                "flex.definition_reorder_invalid",
                "Flex reorder requires a bounded unique list of exact definition revisions",
            ));
        }
        Ok(())
    }

    /// Compare the whole locked directory, including inactive definitions.
    /// Missing, extra, duplicate, or changed members cannot admit mutations.
    pub fn verify_predecessors(&self, rows: &[FieldDefinitionView]) -> Result<(), PortError> {
        use std::collections::{HashMap, HashSet};
        let conflict = || {
            PortError::conflict(
                "flex.definition_reorder_conflict",
                "Flex definition directory changed; reload all revisions",
            )
        };
        if rows.len() != self.items.len() || rows.len() > crate::MAX_TOTAL_ATTACHED_FIELDS {
            return Err(conflict());
        }
        let mut by_id = HashMap::with_capacity(rows.len());
        let mut keys = HashSet::new();
        for row in rows {
            if row.id.is_nil()
                || !keys.insert(row.field_key.as_str())
                || by_id.insert(row.id, row).is_some()
            {
                return Err(conflict());
            }
        }
        for item in &self.items {
            let row = by_id.remove(&item.definition_id).ok_or_else(conflict)?;
            if definition_revision(row)? != item.expected_revision {
                return Err(conflict());
            }
        }
        if !by_id.is_empty() {
            return Err(conflict());
        }
        Ok(())
    }
}

/// All reordered rows and their corresponding Outbox event IDs in requested
/// order; the original directory is retained for exact immutable replay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlexDefinitionReorderReceipt {
    pub request: FlexDefinitionReorderRequest,
    pub previous: Vec<FieldDefinitionView>,
    pub definitions: Vec<FieldDefinitionView>,
    pub event_ids: Vec<Uuid>,
}

impl FlexDefinitionReorderReceipt {
    pub fn verify_for(&self, request: &FlexDefinitionReorderRequest) -> Result<(), PortError> {
        use std::collections::{HashMap, HashSet};
        let invalid = || {
            PortError::invariant_violation(
                "flex.definition_reorder_receipt_invalid",
                "Flex reorder receipt does not match the admitted directory",
            )
        };
        if &self.request != request
            || self.definitions.len() != request.items.len()
            || self.event_ids.len() != request.items.len()
            || self.event_ids.iter().copied().collect::<HashSet<_>>().len() != self.event_ids.len()
            || self.event_ids.iter().any(Uuid::is_nil)
        {
            return Err(invalid());
        }
        request
            .verify_predecessors(&self.previous)
            .map_err(|_| invalid())?;
        if self.previous.windows(2).any(|rows| {
            (rows[0].position, rows[0].field_key.as_str(), rows[0].id)
                > (rows[1].position, rows[1].field_key.as_str(), rows[1].id)
        }) {
            return Err(invalid());
        }
        let mut by_id: HashMap<_, _> = self.previous.iter().map(|row| (row.id, row)).collect();
        for (position, (item, row)) in request.items.iter().zip(&self.definitions).enumerate() {
            let before = by_id.remove(&item.definition_id).ok_or_else(invalid)?;
            let mut expected = before.clone();
            expected.position = position as i32;
            expected.updated_at = row.updated_at.clone();
            if row != &expected || definition_revision(row)? == item.expected_revision {
                return Err(invalid());
            }
        }
        if !by_id.is_empty() {
            return Err(invalid());
        }
        Ok(())
    }
}

#[async_trait]
pub trait FlexDefinitionReorderPort: Send + Sync {
    async fn reorder_definitions(
        &self,
        context: PortContext,
        request: FlexDefinitionReorderRequest,
    ) -> Result<FlexDefinitionReorderReceipt, PortError>;
}
pub type SharedFlexDefinitionReorderPort = Arc<dyn FlexDefinitionReorderPort>;

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::field_schema::FieldType;
    use rustok_api::{PortActor, PortErrorKind};
    use std::{collections::HashMap, time::Duration};

    #[test]
    fn update_receipt_rejects_wrong_predecessor_and_unchanged_field_substitution() {
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "update-test",
        )
        .with_deadline(Duration::from_secs(1))
        .with_idempotency_key("update");
        let before = FieldDefinitionView {
            id: Uuid::new_v4(),
            field_key: "copy".into(),
            field_type: "text".into(),
            label: serde_json::json!({"en": "Copy", "fr": "Copie"}),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position: 1,
            is_active: false,
            created_at: "2027-01-01T00:00:00Z".into(),
            updated_at: "2027-01-01T00:00:01Z".into(),
        };
        let request = FlexDefinitionUpdateRequest {
            tenant_id: tenant,
            actor_id: actor,
            entity_type: "product".into(),
            operation_id: definition_operation_id(&context).unwrap(),
            definition_id: before.id,
            expected_revision: definition_revision(&before).unwrap(),
            command: UpdateFieldDefinitionCommand {
                is_active: Some(true),
                ..Default::default()
            },
        };
        request.validate(&context).unwrap();
        let mut after = before.clone();
        after.is_active = true;
        after.updated_at = "2027-01-01T00:00:02Z".into();
        let mut receipt = FlexDefinitionUpdateReceipt {
            request: request.clone(),
            previous: before,
            definition: after,
            event_id: Uuid::new_v4(),
        };
        receipt.verify_for(&request).unwrap();
        receipt.definition.label = serde_json::json!({"en": "Substituted"});
        assert!(receipt.verify_for(&request).is_err());
        receipt.definition.label = receipt.previous.label.clone();
        receipt.previous.position += 1;
        assert!(receipt.verify_for(&request).is_err());
    }

    #[test]
    fn creation_identity_and_receipt_bind_exact_actor_scope_command_and_effect() {
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "receipt-test",
        )
        .with_deadline(Duration::from_secs(1))
        .with_idempotency_key("create-field");
        let request = FlexDefinitionCreateRequest {
            tenant_id: tenant,
            entity_type: "product".into(),
            actor_id: actor,
            operation_id: definition_operation_id(&context).unwrap(),
            command: CreateFieldDefinitionCommand {
                field_key: "sku_copy".into(),
                field_type: FieldType::Text,
                label: HashMap::from([("en".into(), "Copy".into())]),
                description: None,
                is_localized: false,
                is_required: false,
                default_value: None,
                validation: None,
                position: Some(2),
            },
        };
        request.validate(&context).unwrap();
        let mut foreign = context.clone();
        foreign.actor = PortActor::user(Uuid::new_v4().to_string());
        assert_eq!(
            request.validate(&foreign).unwrap_err().kind,
            PortErrorKind::Forbidden
        );
        let mut different_key = context.clone();
        different_key.idempotency_key = Some("other".into());
        assert!(request.validate(&different_key).is_err());
        let mut receipt = FlexDefinitionCreateReceipt {
            request: request.clone(),
            event_id: Uuid::new_v4(),
            definition: FieldDefinitionView {
                id: Uuid::new_v4(),
                field_key: "sku_copy".into(),
                field_type: "text".into(),
                label: serde_json::json!({"en": "Copy"}),
                description: None,
                is_localized: false,
                is_required: false,
                default_value: None,
                validation: None,
                position: 2,
                is_active: true,
                created_at: "2027-01-01T00:00:00Z".into(),
                updated_at: "2027-01-01T00:00:00Z".into(),
            },
        };
        receipt.verify_for(&request).unwrap();
        receipt.definition.position = 3;
        assert_eq!(
            receipt.verify_for(&request).unwrap_err().kind,
            PortErrorKind::InvariantViolation
        );
        receipt.definition.position = 2;
        receipt.event_id = Uuid::nil();
        assert!(receipt.verify_for(&request).is_err());
    }
}
