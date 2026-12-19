use super::super::catalog_attribute_terms::parse_product_attribute_filter_value;
use super::super::catalog_schema::{VirtualCategoryAttributeCondition, VirtualCategoryRuleV1};
use super::{AttributeValueType, CommerceError, CommerceResult, map_schema_resolution_error};
use sea_orm::{ConnectionTrait, DatabaseTransaction, FromQueryResult, Statement};
use uuid::Uuid;

pub(crate) async fn validate_virtual_category_rule_references(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    rule: &VirtualCategoryRuleV1,
) -> CommerceResult<()> {
    #[derive(FromQueryResult)]
    struct AttributeRuleDefinitionRow {
        id: Uuid,
        value_type: String,
        scope: String,
        is_localized: bool,
    }

    if let Some(category_id) = rule.primary_category_subtree_id {
        let category_exists = txn
            .query_one_raw(Statement::from_sql_and_values(
                txn.get_database_backend(),
                r#"
                SELECT 1
                FROM catalog_categories
                WHERE tenant_id = $1 AND id = $2 AND kind = 'structural'
                  AND is_active = TRUE AND deleted_at IS NULL
                "#,
                vec![tenant_id.into(), category_id.into()],
            ))
            .await?
            .is_some();
        if !category_exists {
            return Err(CommerceError::Validation(format!(
                "virtual category subtree {} is not an active structural category",
                category_id
            )));
        }
    }

    for attribute in &rule.attributes {
        let definition =
            AttributeRuleDefinitionRow::find_by_statement(Statement::from_sql_and_values(
                txn.get_database_backend(),
                r#"
                SELECT id, value_type, scope, is_localized
                FROM product_attributes
                WHERE tenant_id = $1 AND code = $2 AND archived_at IS NULL
                "#,
                vec![tenant_id.into(), attribute.code.as_str().into()],
            ))
            .one(txn)
            .await?
            .ok_or_else(|| {
                CommerceError::Validation(format!(
                    "virtual category attribute {} does not exist",
                    attribute.code
                ))
            })?;
        if definition.scope == "variant" {
            return Err(CommerceError::Validation(format!(
                "virtual category attribute {} must support product scope",
                attribute.code
            )));
        }
        if definition.is_localized {
            return Err(CommerceError::Validation(format!(
                "localized attribute {} cannot be used by locale-neutral virtual category rules",
                attribute.code
            )));
        }
        let value_type = AttributeValueType::from_storage(&definition.value_type)
            .map_err(map_schema_resolution_error)?;
        if let VirtualCategoryAttributeCondition::Eq { value } = &attribute.condition
            && matches!(
                value_type,
                AttributeValueType::Select | AttributeValueType::Multiselect
            )
        {
            let exists = txn.query_one_raw(Statement::from_sql_and_values(txn.get_database_backend(),
                "SELECT id FROM product_attribute_options WHERE tenant_id = $1 AND attribute_id = $2 AND code = $3 AND archived_at IS NULL",
                vec![tenant_id.into(), definition.id.into(), value.as_str().into()],
            )).await?.is_some();
            if !exists {
                return Err(CommerceError::Validation("Virtual category option must be active and belong to the selected attribute and tenant".into()));
            }
        }
        validate_attribute_condition(&attribute.code, value_type, &attribute.condition)?;
    }
    Ok(())
}

fn validate_attribute_condition(
    code: &str,
    value_type: AttributeValueType,
    condition: &VirtualCategoryAttributeCondition,
) -> CommerceResult<()> {
    match condition {
        VirtualCategoryAttributeCondition::Range { .. }
            if !matches!(
                value_type,
                AttributeValueType::Integer | AttributeValueType::Decimal
            ) =>
        {
            return Err(CommerceError::Validation(format!(
                "virtual category range attribute {code} must be integer or decimal"
            )));
        }
        VirtualCategoryAttributeCondition::Eq { .. } if value_type == AttributeValueType::Json => {
            return Err(CommerceError::Validation(format!(
                "JSON attribute {code} cannot be used by virtual category V1 rules"
            )));
        }
        VirtualCategoryAttributeCondition::Eq { value } => {
            // Use the same scalar syntax as catalog attribute filtering.
            parse_product_attribute_filter_value(code, value_type, value)?;
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_category_equality_validates_the_attribute_type() {
        for (value_type, valid, invalid) in [
            (AttributeValueType::Integer, "12", "12.5"),
            (AttributeValueType::Decimal, "12.5", "not-a-number"),
            (AttributeValueType::Boolean, "true", "maybe"),
            (AttributeValueType::Date, "2026-12-13", "2026-02-30"),
            (
                AttributeValueType::Datetime,
                "2026-12-13T00:00:00Z",
                "2026-12-13",
            ),
        ] {
            for (value, accepted) in [(valid, true), (invalid, false)] {
                let condition = VirtualCategoryAttributeCondition::Eq {
                    value: value.to_owned(),
                };
                assert_eq!(
                    validate_attribute_condition("example", value_type, &condition).is_ok(),
                    accepted
                );
            }
        }
    }
}
