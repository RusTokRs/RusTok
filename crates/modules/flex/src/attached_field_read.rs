use std::collections::BTreeMap;

use async_trait::async_trait;
use flex_ports::{
    FieldDefinitionView, FlexAttachedFieldPolicyReadPort, FlexAttachedSchema,
    FlexAttachedSchemaReadPort, FlexVersionedAttachedSchema, FlexVersionedAttachedSchemaReadPort,
};
use rustok_api::{PortContext, PortError};
use rustok_core::field_schema::{FlexError, is_valid_field_key};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    FieldDefRegistry, FlexAttachedFieldPolicyError, FlexAttachedFieldPolicyResolution,
    MAX_GENERIC_ATTACHED_FIELDS_PER_TENANT, field_definition_from_source,
    resolve_attached_field_policy_resolutions,
};

/// Embedded Flex provider over the registered definition stores and the policy store.
pub struct FlexAttachedFieldReadService {
    db: DatabaseConnection,
    registry: FieldDefRegistry,
}

impl FlexAttachedFieldReadService {
    pub fn new(db: DatabaseConnection, registry: FieldDefRegistry) -> Self {
        Self { db, registry }
    }
}

#[async_trait]
impl FlexVersionedAttachedSchemaReadPort for FlexAttachedFieldReadService {
    async fn read_versioned_attached_schema(
        &self,
        context: PortContext,
        entity_type: &str,
    ) -> Result<FlexVersionedAttachedSchema, PortError> {
        attached_read_tenant(&context)?;
        self.registry.get(entity_type).map_err(schema_error)?;
        let tables = self.registry.versioned_tables(entity_type).ok_or_else(|| {
            PortError::unavailable(
                "flex.versioned_attached_schema_unsupported",
                "Versioned Flex schema is not selected for this entity",
            )
        })?;
        crate::versioned_schema_read::read_versioned_schema(&self.db, &context, entity_type, tables)
            .await
    }
}

#[async_trait]
impl FlexAttachedSchemaReadPort for FlexAttachedFieldReadService {
    async fn read_attached_schema(
        &self,
        context: PortContext,
        entity_type: &str,
    ) -> Result<FlexAttachedSchema, PortError> {
        let tenant_id = attached_read_tenant(&context)?;
        let service = self.registry.get(entity_type).map_err(schema_error)?;
        let definitions = service
            .list_active(&self.db, tenant_id)
            .await
            .map_err(schema_error)?;
        verified_schema(tenant_id, entity_type, definitions)
    }
}

pub(crate) fn verified_schema(
    tenant_id: Uuid,
    entity_type: &str,
    mut definitions: Vec<FieldDefinitionView>,
) -> Result<FlexAttachedSchema, PortError> {
    definitions.sort_by(|left, right| {
        (left.position, left.field_key.as_str(), left.id).cmp(&(
            right.position,
            right.field_key.as_str(),
            right.id,
        ))
    });
    let schema = FlexAttachedSchema {
        tenant_id,
        entity_type: entity_type.to_owned(),
        definitions,
    };
    schema.verify_scope(tenant_id, entity_type)?;
    if schema.definitions.iter().any(|definition| {
        !is_valid_field_key(&definition.field_key)
            || field_definition_from_source(definition).is_err()
    }) {
        return Err(PortError::invariant_violation(
            "flex.attached_schema_invalid",
            "Flex attached schema could not be read safely",
        ));
    }
    Ok(schema)
}

#[async_trait]
impl FlexAttachedFieldPolicyReadPort for FlexAttachedFieldReadService {
    async fn read_attached_field_policies(
        &self,
        context: PortContext,
        entity_type: &str,
        field_keys: &[String],
    ) -> Result<BTreeMap<String, FlexAttachedFieldPolicyResolution>, PortError> {
        let tenant_id = attached_read_tenant(&context)?;
        self.registry.get(entity_type).map_err(schema_error)?;
        if field_keys.len() > MAX_GENERIC_ATTACHED_FIELDS_PER_TENANT
            || field_keys.iter().any(|key| !is_valid_field_key(key))
        {
            return Err(PortError::validation(
                "flex.attached_policy_scope_invalid",
                "Flex attached policy field selection is invalid",
            ));
        }
        resolve_attached_field_policy_resolutions(&self.db, tenant_id, entity_type, field_keys)
            .await
            .map_err(|error| match error {
                FlexAttachedFieldPolicyError::Storage(_) => PortError::unavailable(
                    "flex.attached_policy_unavailable",
                    "Flex attached policy is temporarily unavailable",
                ),
                FlexAttachedFieldPolicyError::Invalid(_) => PortError::invariant_violation(
                    "flex.attached_policy_invalid",
                    "Flex attached policy could not be read safely",
                ),
            })
    }
}

pub(crate) fn attached_read_tenant(context: &PortContext) -> Result<Uuid, PortError> {
    context.require_read_semantics()?;
    Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|tenant| !tenant.is_nil())
        .ok_or_else(|| PortError::validation("flex.tenant_id_invalid", "Flex tenant is invalid"))
}

fn schema_error(error: FlexError) -> PortError {
    match error {
        FlexError::UnknownEntityType(_) => PortError::validation(
            "flex.attached_donor_unknown",
            "Flex donor type is not registered",
        ),
        FlexError::Database(_) => PortError::unavailable(
            "flex.attached_schema_unavailable",
            "Flex attached schema is temporarily unavailable",
        ),
        _ => PortError::invariant_violation(
            "flex.attached_schema_invalid",
            "Flex attached schema could not be read safely",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unregistered_product_schema_is_rejected_before_storage_access() {
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("sqlite memory db");
        let service = FlexAttachedFieldReadService::new(db, FieldDefRegistry::new());
        let context = PortContext::new(
            Uuid::new_v4().to_string(),
            rustok_api::PortActor::system(),
            "en",
            "test-versioned-schema",
        )
        .with_deadline(std::time::Duration::from_secs(5));

        let error = service
            .read_versioned_attached_schema(context, "example.record")
            .await
            .expect_err("unregistered donor must fail before reading historical tables");
        assert_eq!(error.code, "flex.attached_donor_unknown");
    }
}
