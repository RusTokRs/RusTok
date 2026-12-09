use std::collections::BTreeMap;

use sea_orm::ConnectionTrait;
use uuid::Uuid;

use crate::{error::DigitalKeyError, ports::StockOperation};

use super::{Vault, statement};

impl Vault {
    pub async fn posting_amounts(
        &self,
        tenant: Uuid,
        operation: StockOperation,
        id: Uuid,
    ) -> Result<BTreeMap<String, i64>, DigitalKeyError> {
        let sql = match operation {
            StockOperation::Receive => {
                "SELECT currency, unit_cost, CAST(quantity AS BIGINT) AS quantity
                FROM digital_key_batches WHERE tenant_id=$1 AND id=$2"
            }
            StockOperation::Issue => {
                "SELECT b.currency,b.unit_cost,COUNT(*) AS quantity
                FROM digital_key_units u
                JOIN digital_key_batches b ON b.tenant_id=u.tenant_id AND b.id=u.batch_id
                WHERE u.tenant_id=$1 AND u.invoice_id=$2 GROUP BY b.currency,b.unit_cost"
            }
        };
        let rows = self
            .db
            .query_all_raw(statement(&self.db, sql, [tenant.into(), id.into()]))
            .await?;
        if rows.is_empty() {
            return Err(DigitalKeyError::NotFound);
        }
        let mut totals: BTreeMap<String, i64> = BTreeMap::new();
        for row in rows {
            let unit_cost: i64 = row.try_get_by("unit_cost")?;
            let quantity: i64 = row.try_get_by("quantity")?;
            let currency: String = row.try_get_by("currency")?;
            let total = totals.entry(currency).or_default();
            *total = unit_cost
                .checked_mul(quantity)
                .and_then(|amount| total.checked_add(amount))
                .ok_or(DigitalKeyError::Invalid(
                    "posting amount is outside supported bounds",
                ))?;
        }
        totals.retain(|_, total| *total != 0);
        if totals.is_empty() {
            return Err(DigitalKeyError::Invalid(
                "this stock movement has no accounting amount",
            ));
        }
        Ok(totals)
    }
}
