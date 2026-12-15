use async_trait::async_trait;
use rustok_core::{Error, Result};
use rustok_search_ports::embedded::{
    SearchConsistencyEntry, SearchConsistencyKey, SearchConsistencyReadPort,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, FromQueryResult, Statement};
use uuid::Uuid;

use crate::{CommerceError, CommerceResult, VariantAxisValueResponse};

/// Localized, audience-scoped facts for the Search-owned projection driver.
/// These are not yet a document-storage or transport contract. No SKU, price,
/// inventory or internal combination string is exported.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchAxisFacts {
    pub tenant_id: Uuid,
    pub product_id: Uuid,
    pub primary_category_id: Option<Uuid>,
    pub locale: String,
    pub channel_slug: Option<String>,
    pub variants: Vec<ProductSearchVariantAxisFacts>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchVariantAxisFacts {
    pub variant_id: Uuid,
    pub source_version: u64,
    pub axis_values: Vec<VariantAxisValueResponse>,
}

/// Check complete canonical membership before reducing to the filterable
/// subset. Missing/ambiguous/detached assignments must not be hidden by an
/// effective visibility override.
pub(crate) fn filter_complete_search_axis_tuple(
    configured: &[Uuid],
    values: Vec<VariantAxisValueResponse>,
    filterable: &std::collections::HashSet<Uuid>,
) -> CommerceResult<Vec<VariantAxisValueResponse>> {
    if values.len() != configured.len()
        || values.iter().zip(configured).any(|(value, attribute)| {
            value.attribute_id != *attribute || attribute.is_nil() || value.option_id.is_nil()
        })
        || configured.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(CommerceError::Validation("Incomplete or ambiguous Search SKU axis tuple".into()));
    }
    Ok(values.into_iter().filter(|value| filterable.contains(&value.attribute_id)).collect())
}

#[cfg(test)]
mod axis_facts_tests {
    use super::*;
    use std::collections::HashSet;

    fn pair(attribute: u128, option: u128) -> VariantAxisValueResponse {
        VariantAxisValueResponse {
            attribute_id: Uuid::from_u128(attribute),
            option_id: Uuid::from_u128(option),
            code: Some(format!("axis-{attribute}")),
            label: Some(format!("option-{option}")),
        }
    }

    #[test]
    fn search_projection_validates_complete_tuple_before_visibility_reduction() {
        let configured = [Uuid::from_u128(1), Uuid::from_u128(2)];
        let visible = HashSet::from([configured[1]]);
        let red = pair(1, 11);
        let medium = pair(2, 21);
        assert_eq!(filter_complete_search_axis_tuple(
            &configured, vec![red.clone(), medium.clone()], &visible,
        ).unwrap(), vec![medium.clone()]);
        assert!(filter_complete_search_axis_tuple(
            &configured, vec![medium.clone()], &visible,
        ).is_err());
        assert!(filter_complete_search_axis_tuple(
            &configured, vec![red.clone(), pair(1, 12)], &visible,
        ).is_err());
        assert!(filter_complete_search_axis_tuple(
            &configured, vec![red, pair(2, 0)], &visible,
        ).is_err());
        assert!(filter_complete_search_axis_tuple(&[], vec![], &visible).unwrap().is_empty());
    }
}

pub(crate) struct SearchConsistencyReader;

#[async_trait]
impl SearchConsistencyReadPort for SearchConsistencyReader {
    async fn page(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        after: Option<&SearchConsistencyKey>,
        limit: usize,
    ) -> Result<Vec<SearchConsistencyEntry>> {
        let cap = limit.clamp(1, 100) as i64;
        let mut values = vec![tenant_id.into(), cap.into()];
        let seek = if let Some(after) = after {
            values.push(after.document_id.into());
            values.push(after.locale.clone().into());
            r#" AND (p.id, t.locale COLLATE "C") > ($3, $4)"#
        } else {
            ""
        };
        let sql = format!(
            r#"SELECT p.id AS document_id, t.locale, 'commerce'::text AS source_module,
                      p.status::text AS status, COALESCE(t.title, '') AS title, p.updated_at
               FROM products p JOIN product_translations t ON t.product_id = p.id
               WHERE p.tenant_id = $1{seek}
               ORDER BY p.id, t.locale COLLATE "C" LIMIT $2"#
        );
        SearchConsistencyEntry::find_by_statement(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            values,
        ))
        .all(transaction)
        .await
        .map_err(Error::Database)
    }

    async fn source_tenant_page(
        &self,
        transaction: &DatabaseTransaction,
        after: Option<Uuid>,
        limit: usize,
    ) -> Result<Vec<Uuid>> {
        let cap = limit.clamp(1, 100) as i64;
        let (sql, values) = if let Some(after) = after {
            (
                "SELECT DISTINCT tenant_id FROM products WHERE TRUE AND tenant_id > $1 ORDER BY tenant_id LIMIT $2",
                vec![after.into(), cap.into()],
            )
        } else {
            (
                "SELECT DISTINCT tenant_id FROM products WHERE TRUE ORDER BY tenant_id LIMIT $1",
                vec![cap.into()],
            )
        };
        transaction
            .query_all_raw(Statement::from_sql_and_values(
                transaction.get_database_backend(),
                sql,
                values,
            ))
            .await
            .map_err(Error::Database)?
            .into_iter()
            .map(|row| row.try_get("", "tenant_id").map_err(Error::Database))
            .collect()
    }
}
