use super::ValidateSchemaInput;
use super::policy::{BindingOwner, lock_schema_for_policy_write, resolve_binding_axis_policy_in};
mod translation;

use super::{
    BindSchemaAttributeInput, CreateProductAttributeSchemaGroupInput,
    CreateProductAttributeSchemaInput, ProductAttributeGroupRecord,
    ProductAttributeSchemaListRecord, ProductAttributeSchemaListRow, ProductAttributeSchemaRecord,
    ProductCatalogSchemaService, ensure_attribute, ensure_schema, insert_schema_group_translation,
    load_schema_group_id,
};
use sea_orm::{ConnectionTrait, FromQueryResult, Statement};
use tracing::instrument;
use uuid::Uuid;

use crate::error::{CommerceError, CommerceResult};
use crate::services::write_transaction::{
    ProductWriteTransaction, current_product_operation_id, record_product_operation_result,
};
use rustok_core::generate_id;
use rustok_events::DomainEvent;

impl ProductCatalogSchemaService {
    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, %actor_id, code = %input.code))]
    pub async fn create_schema(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CreateProductAttributeSchemaInput,
    ) -> CommerceResult<ProductAttributeSchemaRecord> {
        input.validate()?;
        let schema_id = current_product_operation_id().unwrap_or_else(generate_id);
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;

        txn.execute_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            r#"
            INSERT INTO product_attribute_schemas (id, tenant_id, code, metadata)
            VALUES ($1, $2, $3, $4)
            "#,
            vec![
                schema_id.into(),
                tenant_id.into(),
                input.code.clone().into(),
                input.metadata.clone().into(),
            ],
        ))
        .await?;

        for translation in &input.translations {
            txn.execute_raw(Statement::from_sql_and_values(
                txn.get_database_backend(),
                r#"
                INSERT INTO product_attribute_schema_translations (
                    id, schema_id, locale, name, description
                ) VALUES ($1, $2, $3, $4, $5)
                "#,
                vec![
                    generate_id().into(),
                    schema_id.into(),
                    translation.locale.clone().into(),
                    translation.name.clone().into(),
                    translation.description.clone().into(),
                ],
            ))
            .await?;
        }

        txn.publish_in_tx(
            tenant_id,
            Some(actor_id),
            DomainEvent::ProductAttributeSchemaCreated { schema_id },
        )
        .await?;
        let result = ProductAttributeSchemaRecord {
            id: schema_id,
            code: input.code,
        };
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }

    pub async fn list_schemas(
        &self,
        tenant_id: Uuid,
        locale: &str,
    ) -> CommerceResult<Vec<ProductAttributeSchemaListRecord>> {
        super::validate_locale(locale)?;
        ProductAttributeSchemaListRow::find_by_statement(Statement::from_sql_and_values(
            self.db.get_database_backend(),
            r#"
            SELECT
                s.id,
                s.code,
                COALESCE(t.name, s.code) AS name
            FROM product_attribute_schemas s
            LEFT JOIN product_attribute_schema_translations t
                ON t.schema_id = s.id AND t.locale = $2
            WHERE s.tenant_id = $1 AND s.archived_at IS NULL
            ORDER BY s.code ASC
            LIMIT $3
            "#,
            vec![
                tenant_id.into(),
                locale.to_string().into(),
                ((super::MAX_SCHEMA_LIST_ROWS + 1) as i64).into(),
            ],
        ))
        .all(&self.db)
        .await
        .map_err(Into::into)
        .and_then(
            |rows| -> CommerceResult<Vec<ProductAttributeSchemaListRecord>> {
                super::ensure_schema_list_within_limit(rows.len(), "schema")?;
                Ok(rows.into_iter().map(Into::into).collect())
            },
        )
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, %actor_id, schema_id = %input.schema_id, code = %input.code))]
    pub async fn create_schema_group(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CreateProductAttributeSchemaGroupInput,
    ) -> CommerceResult<ProductAttributeGroupRecord> {
        input.validate()?;
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        ensure_schema(&txn, tenant_id, input.schema_id).await?;
        let group_id = current_product_operation_id().unwrap_or_else(generate_id);
        txn.execute_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            r#"
            INSERT INTO product_attribute_schema_groups (
                id, tenant_id, schema_id, code, position, metadata
            ) VALUES ($1, $2, $3, $4, $5, $6)
            "#,
            vec![
                group_id.into(),
                tenant_id.into(),
                input.schema_id.into(),
                input.code.clone().into(),
                input.position.into(),
                input.metadata.clone().into(),
            ],
        ))
        .await?;
        for translation in &input.translations {
            insert_schema_group_translation(&txn, group_id, translation).await?;
        }
        txn.publish_in_tx(
            tenant_id,
            Some(actor_id),
            DomainEvent::ProductAttributeSchemaBindingsChanged {
                schema_id: input.schema_id,
            },
        )
        .await?;
        let result = ProductAttributeGroupRecord {
            id: group_id,
            owner_id: input.schema_id,
            code: input.code,
        };
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }

    pub async fn bind_schema_attribute(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: BindSchemaAttributeInput,
    ) -> CommerceResult<()> {
        input.validate()?;
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        lock_schema_for_policy_write(&txn, tenant_id).await?;
        ensure_attribute(&txn, tenant_id, input.attribute_id).await?;
        super::attribute_validation::validate_required_locales_compatibility_in(
            &txn,
            tenant_id,
            input.attribute_id,
            &input.validation_overrides,
        )
        .await?;
        super::attribute_validation::validate_rule_option_references_in(
            &txn,
            tenant_id,
            input.attribute_id,
            &input.validation_overrides,
        )
        .await?;
        ensure_schema(&txn, tenant_id, input.schema_id).await?;
        let taxonomy_port = self.taxonomy();
        let previous_policies =
            Self::schema_policy_snapshot_in(&txn, taxonomy_port.as_ref(), tenant_id).await?;
        let (axis_policy, default_axis) = resolve_binding_axis_policy_in(
            &txn,
            tenant_id,
            BindingOwner::Schema(input.schema_id),
            input.attribute_id,
            input.variant_axis_policy,
            input.default_variant_axis,
        )
        .await?;

        let group_id = match input.group_code.as_deref() {
            Some(code) => Some(
                load_schema_group_id(&txn, tenant_id, input.schema_id, code)
                    .await?
                    .ok_or_else(|| CommerceError::Validation("schema group not found".into()))?,
            ),
            None => None,
        };

        txn.execute_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            r#"
            INSERT INTO product_attribute_schema_attributes (
                id, tenant_id, schema_id, attribute_id, group_id, is_required,
                is_disabled, position, visibility_overrides, validation_overrides, metadata,
                variant_axis_policy, default_variant_axis
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
            ON CONFLICT (schema_id, attribute_id) DO UPDATE SET
                group_id = EXCLUDED.group_id,
                is_required = EXCLUDED.is_required,
                is_disabled = EXCLUDED.is_disabled,
                position = EXCLUDED.position,
                visibility_overrides = EXCLUDED.visibility_overrides,
                validation_overrides = EXCLUDED.validation_overrides,
                metadata = EXCLUDED.metadata,
                variant_axis_policy = EXCLUDED.variant_axis_policy,
                default_variant_axis = EXCLUDED.default_variant_axis
            "#,
            vec![
                generate_id().into(),
                tenant_id.into(),
                input.schema_id.into(),
                input.attribute_id.into(),
                group_id.into(),
                input.is_required.into(),
                input.is_disabled.into(),
                input.position.into(),
                input.visibility_overrides.clone().into(),
                input.validation_overrides.clone().into(),
                input.metadata.clone().into(),
                axis_policy.as_str().into(),
                default_axis.into(),
            ],
        ))
        .await?;

        Self::validate_schema_policy_change_in(
            &txn,
            taxonomy_port.as_ref(),
            tenant_id,
            previous_policies,
        )
        .await?;

        txn.publish_in_tx(
            tenant_id,
            Some(actor_id),
            DomainEvent::ProductAttributeSchemaBindingsChanged {
                schema_id: input.schema_id,
            },
        )
        .await?;
        record_product_operation_result(&());
        txn.commit().await?;
        Ok(())
    }
}
