//! The selected definition command authority. Receipt and Outbox are in the
//! original defining transaction; the immutable receipt is the replay source.
use async_trait::async_trait;
use flex_ports::{
    FlexDefinitionCreatePort, FlexDefinitionCreateReceipt, FlexDefinitionCreateRequest,
    FlexDefinitionDeactivatePort, FlexDefinitionDeactivateReceipt, FlexDefinitionDeactivateRequest,
    FlexDefinitionReorderPort, FlexDefinitionReorderReceipt, FlexDefinitionReorderRequest,
    FlexDefinitionUpdatePort, FlexDefinitionUpdateReceipt, FlexDefinitionUpdateRequest,
    definition_revision,
};
use rustok_api::{Action, Permission, PortContext, PortError, has_effective_permission};
use rustok_core::field_schema::FlexError;
use rustok_events::DomainEvent;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, DatabaseConnection, DatabaseTransaction, EntityTrait,
};

use crate::{FieldDefRegistry, FieldDefinitionService};
use std::sync::Arc;
use uuid::Uuid;

mod receipt_storage {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "flex_definition_command_receipts")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub tenant_id: Uuid,
        #[sea_orm(primary_key, auto_increment = false)]
        pub operation_id: Uuid,
        pub receipt: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

/// Operation discriminator is durable, so other definition commands can
/// join the same receipt table without reinterpreting create history.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "operation", content = "receipt", rename_all = "snake_case")]
enum StoredDefinitionReceipt {
    Create(FlexDefinitionCreateReceipt),
    Update(FlexDefinitionUpdateReceipt),
    Deactivate(FlexDefinitionDeactivateReceipt),
    Reorder(FlexDefinitionReorderReceipt),
}

impl StoredDefinitionReceipt {
    fn identity(&self) -> (Uuid, Uuid) {
        match self {
            Self::Create(receipt) => (receipt.request.tenant_id, receipt.request.operation_id),
            Self::Update(receipt) => (receipt.request.tenant_id, receipt.request.operation_id),
            Self::Deactivate(receipt) => (receipt.request.tenant_id, receipt.request.operation_id),
            Self::Reorder(receipt) => (receipt.request.tenant_id, receipt.request.operation_id),
        }
    }

    fn verify(&self) -> Result<(), PortError> {
        match self {
            Self::Create(receipt) => receipt.verify_for(&receipt.request),
            Self::Update(receipt) => receipt.verify_for(&receipt.request),
            Self::Deactivate(receipt) => receipt.verify_for(&receipt.request),
            Self::Reorder(receipt) => receipt.verify_for(&receipt.request),
        }
    }
}

/// One selected native authority, with independent public capability slots
/// for each command. All command kinds share admission and storage.
pub struct NativeFlexDefinitionCommands {
    db: DatabaseConnection,
    registry: FieldDefRegistry,
}

impl NativeFlexDefinitionCommands {
    pub fn new(db: DatabaseConnection, registry: FieldDefRegistry) -> Self {
        Self { db, registry }
    }

    fn authorize(
        &self,
        context: &PortContext,
        entity_type: &str,
        permission: Permission,
    ) -> Result<Arc<dyn FieldDefinitionService>, PortError> {
        let descriptor = self.registry.donor_descriptor(entity_type).ok_or_else(|| {
            PortError::unavailable(
                "flex.definition_donor_unavailable",
                "Flex definition owner is not selected",
            )
        })?;
        let claims = context
            .claims
            .iter()
            .filter_map(|claim| claim.parse::<Permission>().ok())
            .collect::<Vec<_>>();
        if !has_effective_permission(&claims, &permission)
            || descriptor.resource.is_some_and(|resource| {
                !has_effective_permission(&claims, &Permission::new(resource, Action::Manage))
            })
        {
            return Err(PortError::forbidden(
                "flex.definition_command_denied",
                "Flex definition command is not permitted",
            ));
        }
        self.registry.get(entity_type).map_err(command_error)
    }
}

#[async_trait]
impl FlexDefinitionCreatePort for NativeFlexDefinitionCommands {
    async fn create_definition(
        &self,
        context: PortContext,
        request: FlexDefinitionCreateRequest,
    ) -> Result<FlexDefinitionCreateReceipt, PortError> {
        request.validate(&context)?;
        let service = self.authorize(
            &context,
            &request.entity_type,
            Permission::FLEX_SCHEMAS_CREATE,
        )?;
        let txn = service
            .begin_create(&self.db, request.tenant_id, &request.command)
            .await
            .map_err(command_error)?;
        let outcome = async {
            if let Some(stored) = find_receipt(&txn, request.tenant_id, request.operation_id).await? {
                return match stored {
                    StoredDefinitionReceipt::Create(receipt) if receipt.request == request => Ok(receipt),
                    _ => Err(operation_conflict()),
                };
            }
            let (definition, event) = service.create_in_admitted_tx(
                &txn, request.tenant_id, Some(request.actor_id), request.command.clone(),
            ).await.map_err(command_error)?;
            let exact_event = matches!(
                &event.event,
                DomainEvent::FieldDefinitionCreated { tenant_id, entity_type, field_key, field_type }
                if *tenant_id == request.tenant_id && entity_type == &request.entity_type
                    && field_key == &request.command.field_key && field_type == request.command.field_type.as_str()
            );
            if !exact_event || event.tenant_id != request.tenant_id || event.actor_id != Some(request.actor_id) {
                return Err(invalid_receipt());
            }
            // Read back the persisted row in the same original transaction
            // rather than exposing a timestamp with adapter-only precision.
            let definition = service.read_for_update_in_tx(&txn, request.tenant_id, definition.id)
                .await.map_err(command_error)?.ok_or_else(invalid_receipt)?;
            let receipt = FlexDefinitionCreateReceipt { request: request.clone(), definition, event_id: event.id };
            receipt.verify_for(&request)?;
            persist_receipt(&txn, StoredDefinitionReceipt::Create(receipt.clone())).await?;
            Ok(receipt)
        }.await;
        finish_command(txn, outcome).await
    }
}

#[async_trait]
impl FlexDefinitionUpdatePort for NativeFlexDefinitionCommands {
    async fn update_definition(
        &self,
        context: PortContext,
        request: FlexDefinitionUpdateRequest,
    ) -> Result<FlexDefinitionUpdateReceipt, PortError> {
        request.validate(&context)?;
        let service = self.authorize(
            &context,
            &request.entity_type,
            Permission::FLEX_SCHEMAS_UPDATE,
        )?;
        let txn = service
            .begin_definition_write(&self.db, request.tenant_id)
            .await
            .map_err(command_error)?;
        let outcome = async {
            // Replay is historical evidence, not a fresh write: check the
            // selected receipt before looking at the current predecessor.
            if let Some(stored) = find_receipt(&txn, request.tenant_id, request.operation_id).await? {
                return match stored {
                    StoredDefinitionReceipt::Update(receipt) if receipt.request == request => Ok(receipt),
                    _ => Err(operation_conflict()),
                };
            }
            let previous = service.read_for_update_in_tx(&txn, request.tenant_id, request.definition_id)
                .await.map_err(command_error)?.ok_or_else(|| PortError::not_found(
                    "flex.definition_not_found", "Flex definition was not found"))?;
            if previous.id != request.definition_id || definition_revision(&previous)? != request.expected_revision {
                return Err(PortError::conflict(
                    "flex.definition_revision_conflict", "Flex definition changed; reload the current revision"));
            }
            let (updated, event) = service.update_in_admitted_tx(
                &txn, request.tenant_id, Some(request.actor_id), request.definition_id, request.command.clone(),
            ).await.map_err(command_error)?;
            let exact_event = matches!(
                &event.event,
                DomainEvent::FieldDefinitionUpdated { tenant_id, entity_type, field_key }
                if *tenant_id == request.tenant_id && entity_type == &request.entity_type && field_key == &previous.field_key
            );
            if !exact_event || event.tenant_id != request.tenant_id || event.actor_id != Some(request.actor_id)
                || updated.id != request.definition_id
            {
                return Err(invalid_receipt());
            }
            let definition = service.read_for_update_in_tx(&txn, request.tenant_id, request.definition_id)
                .await.map_err(command_error)?.ok_or_else(invalid_receipt)?;
            let receipt = FlexDefinitionUpdateReceipt {
                request: request.clone(), previous, definition, event_id: event.id,
            };
            receipt.verify_for(&request)?;
            persist_receipt(&txn, StoredDefinitionReceipt::Update(receipt.clone())).await?;
            Ok(receipt)
        }.await;
        finish_command(txn, outcome).await
    }
}

#[async_trait]
impl FlexDefinitionDeactivatePort for NativeFlexDefinitionCommands {
    async fn deactivate_definition(
        &self,
        context: PortContext,
        request: FlexDefinitionDeactivateRequest,
    ) -> Result<FlexDefinitionDeactivateReceipt, PortError> {
        request.validate(&context)?;
        let service = self.authorize(
            &context,
            &request.entity_type,
            Permission::FLEX_SCHEMAS_DELETE,
        )?;
        let txn = service
            .begin_definition_write(&self.db, request.tenant_id)
            .await
            .map_err(command_error)?;
        let outcome = async {
            if let Some(stored) = find_receipt(&txn, request.tenant_id, request.operation_id).await? {
                return match stored {
                    StoredDefinitionReceipt::Deactivate(receipt) if receipt.request == request => Ok(receipt),
                    _ => Err(operation_conflict()),
                };
            }
            let previous = service.read_for_update_in_tx(&txn, request.tenant_id, request.definition_id)
                .await.map_err(command_error)?.ok_or_else(|| PortError::not_found(
                    "flex.definition_not_found", "Flex definition was not found"))?;
            if previous.id != request.definition_id || definition_revision(&previous)? != request.expected_revision {
                return Err(PortError::conflict(
                    "flex.definition_revision_conflict", "Flex definition changed; reload the current revision"));
            }
            let event = service.deactivate_in_admitted_tx(
                &txn, request.tenant_id, Some(request.actor_id), request.definition_id,
            ).await.map_err(command_error)?;
            let exact_event = matches!(&event.event,
                DomainEvent::FieldDefinitionDeleted { tenant_id, entity_type, field_key }
                if *tenant_id == request.tenant_id && entity_type == &request.entity_type && field_key == &previous.field_key
            );
            if !exact_event || event.tenant_id != request.tenant_id || event.actor_id != Some(request.actor_id) {
                return Err(invalid_receipt());
            }
            let definition = service.read_for_update_in_tx(&txn, request.tenant_id, request.definition_id)
                .await.map_err(command_error)?.ok_or_else(invalid_receipt)?;
            let receipt = FlexDefinitionDeactivateReceipt { request: request.clone(), previous, definition, event_id: event.id };
            receipt.verify_for(&request)?;
            persist_receipt(&txn, StoredDefinitionReceipt::Deactivate(receipt.clone())).await?;
            Ok(receipt)
        }.await;
        finish_command(txn, outcome).await
    }
}

#[async_trait]
impl FlexDefinitionReorderPort for NativeFlexDefinitionCommands {
    async fn reorder_definitions(
        &self,
        context: PortContext,
        request: FlexDefinitionReorderRequest,
    ) -> Result<FlexDefinitionReorderReceipt, PortError> {
        request.validate(&context)?;
        let service = self.authorize(
            &context,
            &request.entity_type,
            Permission::FLEX_SCHEMAS_UPDATE,
        )?;
        let txn = service
            .begin_definition_write(&self.db, request.tenant_id)
            .await
            .map_err(command_error)?;
        let outcome = async {
            if let Some(stored) = find_receipt(&txn, request.tenant_id, request.operation_id).await? {
                return match stored {
                    StoredDefinitionReceipt::Reorder(receipt) if receipt.request == request => Ok(receipt),
                    _ => Err(operation_conflict()),
                };
            }
            let mut previous = service.list_for_update_in_tx(&txn, request.tenant_id).await.map_err(command_error)?;
            request.verify_predecessors(&previous)?;
            previous.sort_by(|a,b| (a.position, a.field_key.as_str(), a.id).cmp(&(b.position,b.field_key.as_str(),b.id)));
            let ids = request.items.iter().map(|item| item.definition_id).collect::<Vec<_>>();
            let (updated, events) = service.reorder_in_admitted_tx(&txn, request.tenant_id, Some(request.actor_id), &ids)
                .await.map_err(command_error)?;
            if updated.len() != ids.len() || events.len() != ids.len()
                || updated.iter().zip(&ids).any(|(row,id)| row.id != *id)
            {
                return Err(invalid_receipt());
            }
            let after = service.list_for_update_in_tx(&txn, request.tenant_id).await.map_err(command_error)?;
            if after.len() != ids.len() { return Err(invalid_receipt()); }
            let mut by_id = after.into_iter().map(|row| (row.id,row)).collect::<std::collections::HashMap<_,_>>();
            if by_id.len() != ids.len() { return Err(invalid_receipt()); }
            let mut definitions = Vec::with_capacity(ids.len());
            let mut event_ids = Vec::with_capacity(ids.len());
            for (id,event) in ids.iter().zip(events) {
                let row = by_id.remove(id).ok_or_else(invalid_receipt)?;
                let exact_event = matches!(&event.event,
                    DomainEvent::FieldDefinitionUpdated { tenant_id, entity_type, field_key }
                    if *tenant_id == request.tenant_id && entity_type == &request.entity_type && field_key == &row.field_key
                );
                if !exact_event || event.tenant_id != request.tenant_id || event.actor_id != Some(request.actor_id) {
                    return Err(invalid_receipt());
                }
                event_ids.push(event.id);
                definitions.push(row);
            }
            if !by_id.is_empty() { return Err(invalid_receipt()); }
            let receipt = FlexDefinitionReorderReceipt { request: request.clone(), previous, definitions, event_ids };
            receipt.verify_for(&request)?;
            persist_receipt(&txn, StoredDefinitionReceipt::Reorder(receipt.clone())).await?;
            Ok(receipt)
        }.await;
        finish_command(txn, outcome).await
    }
}

async fn find_receipt(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    operation_id: Uuid,
) -> Result<Option<StoredDefinitionReceipt>, PortError> {
    let Some(row) = receipt_storage::Entity::find_by_id((tenant_id, operation_id))
        .one(txn)
        .await
        .map_err(|_| unavailable())?
    else {
        return Ok(None);
    };
    let receipt: StoredDefinitionReceipt =
        serde_json::from_str(&row.receipt).map_err(|_| invalid_receipt())?;
    if receipt.identity() != (tenant_id, operation_id) {
        return Err(invalid_receipt());
    }
    receipt.verify()?;
    Ok(Some(receipt))
}

async fn persist_receipt(
    txn: &DatabaseTransaction,
    receipt: StoredDefinitionReceipt,
) -> Result<(), PortError> {
    let (tenant_id, operation_id) = receipt.identity();
    receipt.verify()?;
    receipt_storage::ActiveModel {
        tenant_id: Set(tenant_id),
        operation_id: Set(operation_id),
        receipt: Set(serde_json::to_string(&receipt).map_err(|_| invalid_receipt())?),
    }
    .insert(txn)
    .await
    .map_err(|_| unavailable())?;
    Ok(())
}

async fn finish_command<T>(
    txn: DatabaseTransaction,
    outcome: Result<T, PortError>,
) -> Result<T, PortError> {
    match outcome {
        Ok(result) => {
            txn.commit().await.map_err(|_| unavailable())?;
            Ok(result)
        }
        Err(error) => {
            txn.rollback().await.map_err(|_| unavailable())?;
            Err(error)
        }
    }
}

fn operation_conflict() -> PortError {
    PortError::conflict(
        "flex.definition_operation_conflict",
        "Flex definition operation was already used for a different command",
    )
}

fn invalid_receipt() -> PortError {
    PortError::invariant_violation(
        "flex.definition_command_receipt_invalid",
        "Flex definition command receipt is invalid",
    )
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "flex.definition_command_unavailable",
        "Flex definition command could not be confirmed; retry the same operation",
    )
}

fn command_error(error: FlexError) -> PortError {
    match error {
        FlexError::UnknownEntityType(_) => PortError::unavailable(
            "flex.definition_donor_unavailable",
            "Flex definition owner is not selected",
        ),
        FlexError::NotFound(_) => PortError::not_found(
            "flex.definition_owner_not_found",
            "Flex definition owner was not found",
        ),
        FlexError::DuplicateFieldKey(_) => PortError::conflict(
            "flex.definition_key_conflict",
            "Flex definition key already exists",
        ),
        FlexError::TooManyFields { .. } => PortError::conflict(
            "flex.definition_capacity",
            "Flex definition capacity is exhausted",
        ),
        FlexError::InvalidFieldKey(_)
        | FlexError::InvalidLocale(_)
        | FlexError::ValidationFailed(_) => PortError::validation(
            "flex.definition_command_invalid",
            "Flex definition command is invalid",
        ),
        FlexError::Database(_) => unavailable(),
    }
}
