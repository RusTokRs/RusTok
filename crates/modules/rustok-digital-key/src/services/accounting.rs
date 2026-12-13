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
        // Read quantities and costs in one snapshot. A missing unit must not
        // turn a partially restored document into a valid lower-value posting.
        let sql = match operation {
            StockOperation::Receive => {
                "SELECT b.currency,b.unit_cost,CAST(b.quantity AS BIGINT) AS quantity,
                    b.quantity = (SELECT COUNT(*) FROM digital_key_units u
                        WHERE u.tenant_id=b.tenant_id AND u.batch_id=b.id) AS complete
                 FROM digital_key_batches b WHERE b.tenant_id=$1 AND b.id=$2"
            }
            StockOperation::Issue => {
                "WITH allocation AS (
                    SELECT b.currency,b.unit_cost,l.quantity AS requested,
                        COUNT(u.id) OVER (PARTITION BY l.line_id) AS allocated
                    FROM digital_key_invoices i
                    JOIN digital_key_lines l ON l.tenant_id=i.tenant_id AND l.invoice_id=i.id
                    LEFT JOIN digital_key_units u ON u.tenant_id=l.tenant_id
                        AND u.invoice_id=l.invoice_id AND u.line_id=l.line_id AND u.pool=l.pool
                    LEFT JOIN digital_key_batches b ON b.tenant_id=u.tenant_id AND b.id=u.batch_id
                    WHERE i.tenant_id=$1 AND i.id=$2 AND i.approved_at IS NOT NULL
                )
                SELECT currency,unit_cost,COUNT(*) AS quantity,
                    MIN(CASE WHEN requested=allocated THEN 1 ELSE 0 END)=1 AS complete
                FROM allocation GROUP BY currency,unit_cost"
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
            if !row.try_get_by::<bool, _>("complete")? {
                return Err(DigitalKeyError::Storage);
            }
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
