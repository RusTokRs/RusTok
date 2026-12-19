use std::collections::BTreeSet;

use chrono::Utc;
use rustok_core::money::from_minor_units;
use rustok_secrets::ExposeSecret;
use sea_orm::{ConnectionTrait, TransactionTrait};
use uuid::Uuid;

use crate::{
    dto::{
        DisclosedUnit, ImportQuery, PoolReportQuery, PoolReportRow, Receipt, StockQuery, StockRow,
        UnitRow, UnitSale, UnitsPage, UnitsQuery, label,
    },
    error::DigitalKeyError,
};

use super::{
    Vault,
    crypto::{Sealed, fingerprint, seal},
    import::Batch,
    statement,
};

impl Vault {
    pub async fn reveal_unit(
        &self,
        tenant: Uuid,
        actor: Uuid,
        id: Uuid,
    ) -> Result<DisclosedUnit, DigitalKeyError> {
        let tx = self.db.begin().await?;
        let row = tx.query_one_raw(statement(&tx,
            "SELECT batch_id,key_id,nonce,ciphertext FROM digital_key_units WHERE tenant_id=$1 AND id=$2",
            [tenant.into(), id.into()],
        )).await?.ok_or(DigitalKeyError::NotFound)?;
        let crypto = self.crypto.as_ref().ok_or(DigitalKeyError::Crypto)?;
        let product_key = crypto
            .open(
                tenant,
                id,
                row.try_get_by("batch_id")?,
                Sealed {
                    key_id: row.try_get_by("key_id")?,
                    nonce: row.try_get_by("nonce")?,
                    ciphertext: row.try_get_by("ciphertext")?,
                },
            )
            .await?;
        let audit = tx.execute_raw(statement(&tx,
            "INSERT INTO digital_key_unit_disclosures (tenant_id,id,unit_id,disclosed_by,disclosed_at)
             VALUES ($1,$2,$3,$4,$5)",
            [tenant.into(), Uuid::new_v4().into(), id.into(), actor.into(), Utc::now().timestamp_millis().into()],
        )).await?;
        if audit.rows_affected() != 1 {
            return Err(DigitalKeyError::Storage);
        }
        tx.commit().await?;
        Ok(DisclosedUnit { id, product_key })
    }

    pub async fn units(
        &self,
        tenant: Uuid,
        query: UnitsQuery,
    ) -> Result<UnitsPage, DigitalKeyError> {
        const PAGE_SIZE: usize = 100;
        if query.pool.as_deref().is_some_and(|pool| !label(pool))
            || query
                .sales_channel
                .as_deref()
                .is_some_and(|channel| !label(channel))
            || query.issued_from_ms.is_some_and(|value| value < 0)
            || query.issued_until_ms.is_some_and(|value| value <= 0)
            || query
                .issued_from_ms
                .zip(query.issued_until_ms)
                .is_some_and(|(from, until)| from >= until)
        {
            return Err(DigitalKeyError::Invalid("invalid inventory filters"));
        }
        let rows = self
            .db
            .query_all_raw(statement(
                &self.db,
                "SELECT u.id,u.batch_id,u.pool,u.issued_at,b.source,b.location,b.received_at,b.recorded_by,b.currency,b.unit_cost,
                        u.invoice_id AS receipt_id,u.line_id,i.invoice_id,i.sales_channel,i.store_id,i.order_id,i.invoice_number,
                        i.paid_at,i.approved_by,i.delivery_started_at,i.delivered_at
                 FROM digital_key_units u
                 JOIN digital_key_batches b ON b.tenant_id=u.tenant_id AND b.id=u.batch_id
                 LEFT JOIN digital_key_invoices i ON i.tenant_id=u.tenant_id AND i.id=u.invoice_id
                 WHERE u.tenant_id=$1 AND ($2 IS NULL OR u.pool=$2)
                   AND ($3 IS NULL OR u.batch_id=$3) AND ($4 IS NULL OR u.id<$4)
                   AND ($5 IS NULL OR i.sales_channel=$5)
                   AND ($6 IS NULL OR u.issued_at >= $6) AND ($7 IS NULL OR u.issued_at < $7)
                 ORDER BY u.id DESC LIMIT $8",
                [
                    tenant.into(),
                    query.pool.into(),
                    query.batch_id.into(),
                    query.before_id.into(),
                    query.sales_channel.into(),
                    query.issued_from_ms.into(),
                    query.issued_until_ms.into(),
                    (PAGE_SIZE as i64 + 1).into(),
                ],
            ))
            .await?;
        let has_next = rows.len() > PAGE_SIZE;
        let units = rows
            .into_iter()
            .take(PAGE_SIZE)
            .map(|row| {
                let currency: String = row.try_get_by("currency")?;
                let unit_cost = from_minor_units(row.try_get_by("unit_cost")?, &currency)
                    .map_err(|_| DigitalKeyError::Storage)?
                    .to_string();
                let issued_at: Option<i64> = row.try_get_by("issued_at")?;
                let sale = issued_at
                    .map(|_| {
                        Ok::<_, DigitalKeyError>(UnitSale {
                            channel: row.try_get_by("sales_channel")?,
                            store_id: row.try_get_by("store_id")?,
                            order_id: row.try_get_by("order_id")?,
                            receipt_id: row.try_get_by("receipt_id")?,
                            invoice_id: row.try_get_by("invoice_id")?,
                            invoice_number: row.try_get_by("invoice_number")?,
                            line_id: row.try_get_by("line_id")?,
                            paid_at: row.try_get_by("paid_at")?,
                            approved_by: row.try_get_by("approved_by")?,
                            delivery_started_at: row.try_get_by("delivery_started_at")?,
                            delivered_at: row.try_get_by("delivered_at")?,
                        })
                    })
                    .transpose()?;
                Ok(UnitRow {
                    id: row.try_get_by("id")?,
                    batch_id: row.try_get_by("batch_id")?,
                    pool: row.try_get_by("pool")?,
                    source: row.try_get_by("source")?,
                    location: row.try_get_by("location")?,
                    received_at: row.try_get_by("received_at")?,
                    recorded_by: row.try_get_by("recorded_by")?,
                    issued_at,
                    sale,
                    currency,
                    unit_cost,
                })
            })
            .collect::<Result<Vec<_>, DigitalKeyError>>()?;
        let next_before_id = units.last().filter(|_| has_next).map(|unit| unit.id);
        Ok(UnitsPage {
            units,
            next_before_id,
        })
    }

    pub async fn import(
        &self,
        tenant: Uuid,
        actor: Uuid,
        query: ImportQuery,
        bytes: impl AsRef<[u8]> + Send + 'static,
    ) -> Result<Receipt, DigitalKeyError> {
        let batch = tokio::task::spawn_blocking(move || Batch::parse(query, bytes.as_ref()))
            .await
            .map_err(|_| DigitalKeyError::Storage)??;
        self.save_batch(tenant, actor, batch).await
    }

    async fn save_batch(
        &self,
        tenant: Uuid,
        actor: Uuid,
        batch: Batch,
    ) -> Result<Receipt, DigitalKeyError> {
        let crypto = self.crypto.as_ref().ok_or(DigitalKeyError::Crypto)?;
        let key = crypto.fingerprint_key(tenant).await?;
        let (key_id, cipher) = crypto.active_cipher(tenant).await?;
        let digests = batch
            .keys
            .iter()
            .map(|value| {
                fingerprint(
                    &key,
                    tenant,
                    b"digital_key.unit:",
                    value.expose_secret().as_bytes(),
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let query = batch.query;
        let batch_id = query.id;
        let fingerprint_payload = serde_json::to_vec(&(
            &query.source,
            &query.location,
            &query.pool,
            &query.currency,
            batch.unit_cost,
            &digests,
        ))
        .map_err(|_| DigitalKeyError::Storage)?;
        let digest = fingerprint(&key, tenant, b"digital_key.batch:", &fingerprint_payload)?;
        let tx = self.db.begin().await?;
        let auto_post = self.auto_post_before_stock_write(&tx, tenant).await?;
        let inserted = tx.execute_raw(statement(&tx,
            "INSERT INTO digital_key_batches
                (tenant_id, id, received_at, recorded_by, source, location, pool, currency, unit_cost, fingerprint, quantity)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
             ON CONFLICT (tenant_id,id) DO NOTHING",
            [tenant.into(), batch_id.into(), Utc::now().timestamp_millis().into(), actor.into(),
                query.source.into(), query.location.into(), query.pool.clone().into(), query.currency.into(),
                batch.unit_cost.into(), digest.clone().into(), (batch.keys.len() as i32).into()],
        )).await?;
        if inserted.rows_affected() == 0 {
            let existing = tx
                .query_one_raw(statement(
                    &tx,
                    "SELECT fingerprint FROM digital_key_batches WHERE tenant_id=$1 AND id=$2",
                    [tenant.into(), batch_id.into()],
                ))
                .await?
                .ok_or(DigitalKeyError::Storage)?;
            if existing.try_get_by::<String, _>("fingerprint")? != digest {
                return Err(DigitalKeyError::Conflict);
            }
        } else {
            for (secret, fingerprint) in batch.keys.iter().zip(digests) {
                let id = Uuid::new_v4();
                let sealed = seal(
                    &cipher,
                    key_id,
                    tenant,
                    id,
                    batch_id,
                    secret.expose_secret(),
                )?;
                let result = tx
                    .execute_raw(statement(
                        &tx,
                        "INSERT INTO digital_key_units
                        (tenant_id,id,batch_id,pool,fingerprint,key_id,nonce,ciphertext)
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
                     ON CONFLICT (tenant_id,fingerprint) DO NOTHING",
                        [
                            tenant.into(),
                            id.into(),
                            batch_id.into(),
                            query.pool.clone().into(),
                            fingerprint.into(),
                            sealed.key_id.into(),
                            sealed.nonce.into(),
                            sealed.ciphertext.into(),
                        ],
                    ))
                    .await?;
                if result.rows_affected() != 1 {
                    return Err(DigitalKeyError::Conflict);
                }
            }
            if batch.unit_cost > 0 && self.auto_post_for_movement(&tx, tenant, auto_post).await? {
                super::posting_queue::enqueue(
                    &tx,
                    tenant,
                    crate::ports::StockOperation::Receive,
                    batch_id,
                    Some(actor),
                )
                .await?;
            }
        }
        tx.commit().await?;
        Ok(Receipt { id: batch_id })
    }

    pub async fn availability(
        &self,
        tenant: Uuid,
        pools: std::collections::BTreeSet<String>,
    ) -> Result<std::collections::BTreeMap<String, i64>, DigitalKeyError> {
        let placeholders = (2..=pools.len() + 1)
            .map(|index| format!("${index}"))
            .collect::<Vec<_>>()
            .join(",");
        let mut balances = pools
            .iter()
            .map(|pool| (pool.clone(), 0))
            .collect::<std::collections::BTreeMap<_, _>>();
        let rows = self.db.query_all_raw(statement(&self.db,
            &format!("SELECT pool,COUNT(*) AS available FROM digital_key_units
                     WHERE tenant_id=$1 AND pool IN ({placeholders}) AND invoice_id IS NULL GROUP BY pool"),
            std::iter::once(tenant.into()).chain(pools.into_iter().map(Into::into)),
        )).await?;
        for row in rows {
            balances.insert(row.try_get_by("pool")?, row.try_get_by("available")?);
        }
        Ok(balances)
    }

    pub async fn pool_report(
        &self,
        tenant: Uuid,
        client: Uuid,
        store: &str,
        pools: &BTreeSet<String>,
        period: PoolReportQuery,
    ) -> Result<Vec<PoolReportRow>, DigitalKeyError> {
        let from = period.from_ms.unwrap_or(i64::MIN);
        let until = period.until_ms.unwrap_or(i64::MAX);
        if from >= until {
            return Err(DigitalKeyError::Invalid("invalid report period"));
        }
        let inputs = (6..6 + pools.len())
            .map(|index| format!("(CAST(${index} AS TEXT))"))
            .collect::<Vec<_>>()
            .join(",");
        self.db
            .query_all_raw(statement(
                &self.db,
                &format!(
                    "WITH pools(pool) AS (VALUES {inputs}),
                     receipts AS (
                         SELECT b.pool, SUM(b.quantity) AS received, MAX(b.received_at) AS latest_receipt
                         FROM digital_key_batches b JOIN pools p ON p.pool=b.pool
                         WHERE b.tenant_id=$1 AND b.received_at >= $2 AND b.received_at < $3
                         GROUP BY b.pool
                     ),
                     free AS (
                         SELECT u.pool, COUNT(*) AS available
                         FROM digital_key_units u JOIN pools p ON p.pool=u.pool
                         WHERE u.tenant_id=$1 AND u.invoice_id IS NULL
                         GROUP BY u.pool
                     ),
                     sales AS (
                         SELECT u.pool, COUNT(*) AS sold, MAX(u.issued_at) AS latest_sale
                         FROM digital_key_invoices i
                         JOIN digital_key_units u ON u.tenant_id=i.tenant_id AND u.invoice_id=i.id
                         JOIN pools p ON p.pool=u.pool
                         WHERE i.tenant_id=$1 AND i.client_id=$4 AND i.store_id=$5
                           AND u.issued_at >= $2 AND u.issued_at < $3
                         GROUP BY u.pool
                     )
                     SELECT p.pool, COALESCE(r.received,0) AS received, COALESCE(f.available,0) AS available,
                            COALESCE(s.sold,0) AS sold, r.latest_receipt, s.latest_sale
                     FROM pools p LEFT JOIN receipts r ON r.pool=p.pool
                     LEFT JOIN free f ON f.pool=p.pool LEFT JOIN sales s ON s.pool=p.pool
                     ORDER BY p.pool"
                ),
                [tenant.into(), from.into(), until.into(), client.into(), store.into()]
                    .into_iter()
                    .chain(pools.iter().cloned().map(Into::into)),
            ))
            .await?
            .into_iter()
            .map(|row| {
                let receipt: Option<i64> = row.try_get_by("latest_receipt")?;
                let sale: Option<i64> = row.try_get_by("latest_sale")?;
                Ok(PoolReportRow {
                    pool: row.try_get_by("pool")?,
                    received: row.try_get_by("received")?,
                    sold: row.try_get_by("sold")?,
                    available: row.try_get_by("available")?,
                    updated_at_ms: receipt.max(sale),
                })
            })
            .collect()
    }

    pub async fn stock(
        &self,
        tenant: Uuid,
        request: StockQuery,
    ) -> Result<Vec<StockRow>, DigitalKeyError> {
        let from = request.from_ms.unwrap_or(i64::MIN);
        let until = request.until_ms.unwrap_or(i64::MAX);
        if !label(&request.pool)
            || from >= until
            || request.offset.is_some_and(|offset| offset > 100_000)
        {
            return Err(DigitalKeyError::Invalid("invalid stock report filters"));
        }
        self.db.query_all_raw(statement(&self.db,
            "WITH page AS (
                SELECT * FROM digital_key_batches WHERE tenant_id=$1 AND pool=$2
                ORDER BY received_at DESC, id DESC LIMIT 100 OFFSET $3
             )
             SELECT b.id AS batch_id,b.source,b.pool,b.location,b.received_at,b.currency,b.unit_cost,
                CAST(b.quantity AS BIGINT) AS received, COUNT(u.invoice_id) AS issued,
                CAST(b.quantity AS BIGINT)-COUNT(u.invoice_id) AS available,
                SUM(CASE WHEN u.issued_at >= $4 AND u.issued_at < $5 THEN 1 ELSE 0 END) AS in_period,
                CASE WHEN b.received_at >= $4 AND b.received_at < $5 THEN CAST(b.quantity AS BIGINT) ELSE 0 END AS received_in_period
             FROM page b JOIN digital_key_units u ON u.tenant_id=b.tenant_id AND u.batch_id=b.id
             GROUP BY b.id,b.source,b.pool,b.location,b.received_at,b.currency,b.unit_cost,b.quantity
             ORDER BY b.received_at DESC,b.id DESC",
            [tenant.into(), request.pool.into(), i64::from(request.offset.unwrap_or_default()).into(), from.into(), until.into()],
        )).await?.into_iter().map(|row| {
            let unit_cost_minor: i64 = row.try_get_by("unit_cost")?;
            let issued_in_period: i64 = row.try_get_by("in_period")?;
            Ok(StockRow {
                batch_id: row.try_get_by("batch_id")?,
                source: row.try_get_by("source")?,
                pool: row.try_get_by("pool")?,
                location: row.try_get_by("location")?,
                received_at: row.try_get_by("received_at")?,
                currency: row.try_get_by("currency")?,
                unit_cost_minor, issued_in_period,
                received_in_period: row.try_get_by("received_in_period")?,
                received: row.try_get_by("received")?,
                issued: row.try_get_by("issued")?,
                available: row.try_get_by("available")?,
                issued_cost_in_period_minor: unit_cost_minor.checked_mul(issued_in_period).ok_or(DigitalKeyError::Storage)?,
            })
        }).collect()
    }
}
