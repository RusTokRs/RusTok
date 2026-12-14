use async_trait::async_trait;
use rustok_core::{Error, Result};
use rustok_search_ports::embedded::{
    SearchConsistencyEntry, SearchConsistencyKey, SearchConsistencyReadPort,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, FromQueryResult, Statement};
use uuid::Uuid;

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
