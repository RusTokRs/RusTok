//! Selected native Flex implementation for generic attached values.
use async_trait::async_trait;
use flex_ports::{
    FlexGenericAttachedValuesTransactionPort, FlexGenericReadProof, FlexGenericSchemaFence,
    FlexGenericScope, FlexGenericWriteKind, FlexGenericWriteProof,
    SharedFlexGenericAttachedValuesTransactionPort, validate_exact_attached_locale,
};
use rustok_api::PortError;
use rustok_core::field_schema::{
    FlexError, attached_values::prepare_attached_values_update_from_values,
};
use sea_orm::{ColumnTrait, DatabaseTransaction, EntityTrait, PaginatorTrait, QueryFilter};
use serde_json::{Map, Value};
use std::sync::Arc;

struct NativeGenericAttachedValues;
pub fn in_process_generic_attached_values_transaction_port()
-> SharedFlexGenericAttachedValuesTransactionPort<DatabaseTransaction> {
    Arc::new(NativeGenericAttachedValues)
}
fn entity(scope: &FlexGenericScope) -> crate::AttachedEntityRef<'_> {
    crate::AttachedEntityRef {
        tenant_id: scope.tenant_id,
        entity_type: scope.donor.entity_type(),
        entity_id: scope.entity_id,
    }
}
fn error(err: FlexError) -> PortError {
    match err {
        FlexError::ValidationFailed(_) => {
            PortError::validation("flex.generic_validation", "Custom field validation failed")
        }
        FlexError::InvalidLocale(_) => {
            PortError::validation("flex.generic_locale_invalid", "Invalid custom field locale")
        }
        _ => {
            tracing::warn!(%err, "Generic attached storage failed");
            PortError::unavailable(
                "flex.generic_storage_failed",
                "Generic attached storage is unavailable",
            )
        }
    }
}
fn normalized(value: Option<&Value>) -> Value {
    Value::Object(
        value
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    )
}
async fn ensure_empty(tx: &DatabaseTransaction, scope: &FlexGenericScope) -> Result<(), PortError> {
    use crate::{attached as localized, attached_storage as shared};
    let shared_count = shared::Entity::find()
        .filter(shared::Column::TenantId.eq(scope.tenant_id))
        .filter(shared::Column::EntityType.eq(scope.donor.entity_type()))
        .filter(shared::Column::EntityId.eq(scope.entity_id))
        .count(tx)
        .await
        .map_err(|err| error(FlexError::Database(err.to_string())))?;
    let localized_count = localized::Entity::find()
        .filter(localized::Column::TenantId.eq(scope.tenant_id))
        .filter(localized::Column::EntityType.eq(scope.donor.entity_type()))
        .filter(localized::Column::EntityId.eq(scope.entity_id))
        .count(tx)
        .await
        .map_err(|err| error(FlexError::Database(err.to_string())))?;
    if shared_count != 0 || localized_count != 0 {
        return Err(PortError::invariant_violation(
            "flex.generic_cleanup_incomplete",
            "Generic attached cleanup left data",
        ));
    }
    Ok(())
}
async fn clear_values(
    tx: &DatabaseTransaction,
    scope: &FlexGenericScope,
) -> Result<bool, PortError> {
    let shared = crate::load_generic_attached_shared_values(tx, entity(scope))
        .await
        .map_err(error)?;
    let localized = crate::load_localized_values_by_locale(
        tx,
        scope.tenant_id,
        scope.donor.entity_type(),
        scope.entity_id,
    )
    .await
    .map_err(error)?;
    let changed = normalized(Some(&shared)) != Value::Object(Map::new()) || !localized.is_empty();
    crate::delete_generic_attached_values(tx, entity(scope))
        .await
        .map_err(error)?;
    ensure_empty(tx, scope).await?;
    Ok(changed)
}

#[async_trait]
impl FlexGenericAttachedValuesTransactionPort<DatabaseTransaction> for NativeGenericAttachedValues {
    async fn lock_schema_in_tx(
        &self,
        tx: &DatabaseTransaction,
        scope: &FlexGenericScope,
    ) -> Result<FlexGenericSchemaFence, PortError> {
        scope.validate()?;
        let generation = crate::lock_field_definition_generation_in_tx(tx)
            .await
            .map_err(error)?;
        Ok(FlexGenericSchemaFence {
            tenant_id: scope.tenant_id,
            donor: scope.donor,
            generation,
        })
    }
    async fn read_on(
        &self,
        tx: &DatabaseTransaction,
        scope: &FlexGenericScope,
        preferred_locale: &str,
        fallback_locale: &str,
    ) -> Result<FlexGenericReadProof, PortError> {
        scope.validate()?;
        validate_exact_attached_locale(preferred_locale)?;
        validate_exact_attached_locale(fallback_locale)?;
        let schema =
            crate::load_generic_attached_schema(tx, scope.tenant_id, scope.donor.entity_type())
                .await
                .map_err(error)?;
        let values = crate::resolve_generic_attached_values(
            tx,
            entity(scope),
            schema,
            preferred_locale,
            fallback_locale,
        )
        .await
        .map_err(error)?;
        Ok(FlexGenericReadProof {
            scope: scope.clone(),
            preferred_locale: preferred_locale.into(),
            fallback_locale: fallback_locale.into(),
            values,
        })
    }
    async fn update_in_tx(
        &self,
        tx: &DatabaseTransaction,
        scope: &FlexGenericScope,
        fence: &FlexGenericSchemaFence,
        locale: &str,
        payload: Option<Value>,
    ) -> Result<FlexGenericWriteProof, PortError> {
        fence.verify(scope)?;
        validate_exact_attached_locale(locale)?;
        // The caller already acquired this fence before its donor row lock.
        // Re-observe under the same transaction to refuse a stale schema proof.
        let current = crate::lock_field_definition_generation_in_tx(tx)
            .await
            .map_err(error)?;
        if current != fence.generation {
            return Err(PortError::conflict(
                "flex.generic_schema_changed",
                "Generic attached schema changed",
            ));
        }
        let schema =
            crate::load_generic_attached_schema(tx, scope.tenant_id, scope.donor.entity_type())
                .await
                .map_err(error)?;
        let shared = crate::load_generic_attached_shared_values(tx, entity(scope))
            .await
            .map_err(error)?;
        let exact = crate::load_exact_locale_values(
            tx,
            scope.tenant_id,
            scope.donor.entity_type(),
            scope.entity_id,
            locale,
        )
        .await
        .map_err(error)?;
        let prepared = prepare_attached_values_update_from_values(
            schema,
            locale,
            &shared,
            normalized(exact.as_ref()),
            payload,
        )
        .map_err(error)?;
        let changed = normalized(Some(&shared)) != normalized(prepared.metadata.as_ref())
            || prepared
                .localized_values
                .as_ref()
                .is_some_and(|desired| normalized(exact.as_ref()) != normalized(Some(desired)));
        if changed {
            crate::persist_prepared_generic_attached_values(tx, entity(scope), &prepared)
                .await
                .map_err(error)?;
        }
        Ok(FlexGenericWriteProof {
            scope: scope.clone(),
            kind: FlexGenericWriteKind::Update,
            locale: Some(locale.into()),
            changed,
            tombstone_revision: None,
        })
    }
    async fn clear_in_tx(
        &self,
        tx: &DatabaseTransaction,
        scope: &FlexGenericScope,
    ) -> Result<FlexGenericWriteProof, PortError> {
        scope.validate()?;
        let changed = clear_values(tx, scope).await?;
        Ok(FlexGenericWriteProof {
            scope: scope.clone(),
            kind: FlexGenericWriteKind::Clear,
            locale: None,
            changed,
            tombstone_revision: None,
        })
    }
    async fn delete_donor_in_tx(
        &self,
        tx: &DatabaseTransaction,
        scope: &FlexGenericScope,
    ) -> Result<FlexGenericWriteProof, PortError> {
        scope.validate()?;
        // Unlike clear, donor deletion must append the final Translation
        // tombstone before the canonical owner deletes its row.
        let changed = clear_values(tx, scope).await?;
        let tombstone_revision = crate::record_flex_attached_translation_deleted_in_tx(
            tx,
            scope.tenant_id,
            scope.donor.entity_type(),
            scope.entity_id,
        )
        .await
        .map_err(error)?;
        Ok(FlexGenericWriteProof {
            scope: scope.clone(),
            kind: FlexGenericWriteKind::DeleteDonor,
            locale: None,
            changed,
            tombstone_revision,
        })
    }
}
