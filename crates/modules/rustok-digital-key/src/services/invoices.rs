use chrono::Utc;
use sea_orm::{ConnectionTrait, DbBackend, QueryResult, TransactionTrait};
use uuid::Uuid;

use crate::{
    dto::{
        Allocation, DisclosedKey, Invoice, InvoiceLine, InvoiceQuery, InvoiceView, Receipt,
        ReceiptStatus, label,
    },
    error::DigitalKeyError,
};

use super::{Vault, crypto::Sealed, statement};

impl Vault {
    pub async fn receipt_for_external_invoice(
        &self,
        tenant: Uuid,
        client: Uuid,
        external_id: &str,
    ) -> Result<ReceiptStatus, DigitalKeyError> {
        let row = self
            .db
            .query_one_raw(statement(
                &self.db,
                "SELECT id, approved_at FROM digital_key_invoices
                 WHERE tenant_id=$1 AND client_id=$2 AND invoice_id=$3",
                [tenant.into(), client.into(), external_id.into()],
            ))
            .await?
            .ok_or(DigitalKeyError::NotFound)?;
        Ok(ReceiptStatus {
            id: row.try_get_by("id")?,
            issued: row.try_get_by::<Option<i64>, _>("approved_at")?.is_some(),
        })
    }

    pub async fn submit(
        &self,
        tenant: Uuid,
        client: Uuid,
        mut invoice: Invoice,
        sales_channel: Option<&str>,
    ) -> Result<Receipt, DigitalKeyError> {
        invoice.normalize()?;
        let received_at = Utc::now().timestamp_millis();
        if invoice
            .paid_at
            .is_some_and(|paid_at| paid_at <= 0 || paid_at > received_at.saturating_add(300_000))
        {
            return Err(DigitalKeyError::Invalid("invalid payment timestamp"));
        }
        let tx = self.db.begin().await?;
        let id = Uuid::new_v4();
        let created = tx
            .execute_raw(statement(
                &tx,
                "INSERT INTO digital_key_invoices
                (tenant_id,id,client_id,invoice_id,invoice_number,order_id,store_id,received_at,sales_channel,paid_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
             ON CONFLICT (tenant_id,client_id,invoice_id) DO NOTHING",
                [
                    tenant.into(),
                    id.into(),
                    client.into(),
                    invoice.invoice_id.clone().into(),
                    invoice.invoice_number.clone().into(),
                    invoice.order_id.clone().into(),
                    invoice.store_id.clone().into(),
                    received_at.into(),
                    sales_channel.into(),
                    invoice.paid_at.into(),
                ],
            ))
            .await?;
        let id = if created.rows_affected() == 1 {
            for line in invoice.lines {
                let inserted = tx.execute_raw(statement(&tx,
                    "INSERT INTO digital_key_lines (tenant_id,invoice_id,line_id,pool,quantity) VALUES ($1,$2,$3,$4,$5)",
                    [tenant.into(), id.into(), line.line_id.into(), line.pool.into(), line.quantity.into()],
                )).await?;
                if inserted.rows_affected() != 1 {
                    return Err(DigitalKeyError::Storage);
                }
            }
            id
        } else {
            let row = tx.query_one_raw(statement(&tx,
                "SELECT * FROM digital_key_invoices WHERE tenant_id=$1 AND client_id=$2 AND invoice_id=$3",
                [tenant.into(), client.into(), invoice.invoice_id.into()],
            )).await?.ok_or(DigitalKeyError::Storage)?;
            let id = row.try_get_by("id")?;
            if row.try_get_by::<String, _>("invoice_number")? != invoice.invoice_number
                || row.try_get_by::<String, _>("order_id")? != invoice.order_id
                || row.try_get_by::<String, _>("store_id")? != invoice.store_id
                || lines(&tx, tenant, id).await? != invoice.lines
            {
                return Err(DigitalKeyError::Conflict);
            }
            if let Some(paid_at) = invoice.paid_at {
                tx.execute_raw(statement(
                    &tx,
                    "UPDATE digital_key_invoices SET paid_at=$1 WHERE tenant_id=$2 AND id=$3 AND paid_at IS NULL",
                    [paid_at.into(), tenant.into(), id.into()],
                ))
                .await?;
            }
            id
        };
        tx.commit().await?;
        Ok(Receipt { id })
    }

    pub async fn approve(
        &self,
        tenant: Uuid,
        actor: Uuid,
        id: Uuid,
    ) -> Result<Receipt, DigitalKeyError> {
        self.approve_with_initiator(tenant, actor, id, Some(actor))
            .await
    }

    async fn approve_with_initiator(
        &self,
        tenant: Uuid,
        actor: Uuid,
        id: Uuid,
        initiated_by: Option<Uuid>,
    ) -> Result<Receipt, DigitalKeyError> {
        let tx = self.db.begin().await?;
        let auto_post = self.auto_post_before_stock_write(&tx, tenant).await?;
        let admitted = tx
            .query_one_raw(statement(
                &tx,
                "UPDATE digital_key_invoices
             SET approved_at=CASE WHEN received_at>$1 THEN received_at ELSE $1 END, approved_by=$2
             WHERE tenant_id=$3 AND id=$4 AND approved_at IS NULL AND rejected_at IS NULL RETURNING approved_at",
                [
                    Utc::now().timestamp_millis().into(),
                    actor.into(),
                    tenant.into(),
                    id.into(),
                ],
            ))
            .await?;
        if let Some(record) = admitted {
            let when: i64 = record.try_get_by("approved_at")?;
            let mut requested = lines(&tx, tenant, id).await?;
            if requested.is_empty() {
                return Err(DigitalKeyError::Storage);
            }
            requested.sort_by(|a, b| a.pool.cmp(&b.pool).then(a.line_id.cmp(&b.line_id)));
            let lock = if tx.get_database_backend() == DbBackend::Postgres {
                " FOR UPDATE OF u"
            } else {
                ""
            };
            for line in requested {
                let assigned = tx.execute_raw(statement(&tx,
                    &format!("WITH chosen AS MATERIALIZED (
                        SELECT u.id FROM digital_key_units u
                        JOIN digital_key_batches b ON b.tenant_id=u.tenant_id AND b.id=u.batch_id
                        WHERE u.tenant_id=$4 AND u.pool=$5 AND b.received_at<=$3 AND u.invoice_id IS NULL
                        ORDER BY b.received_at,b.id,u.id LIMIT $6{lock}
                     )
                     UPDATE digital_key_units SET invoice_id=$1,line_id=$2,issued_at=$3
                     WHERE tenant_id=$4 AND invoice_id IS NULL AND id IN (SELECT id FROM chosen)"),
                    [id.into(), line.line_id.into(), when.into(), tenant.into(), line.pool.into(),
                        i64::from(line.quantity).into()],
                )).await?;
                if assigned.rows_affected() != line.quantity as u64 {
                    return Err(DigitalKeyError::InsufficientStock);
                }
            }
            if self.auto_post_for_movement(&tx, tenant, auto_post).await? {
                super::posting_queue::enqueue(
                    &tx,
                    tenant,
                    crate::ports::StockOperation::Issue,
                    id,
                    initiated_by,
                )
                .await?;
            }
        } else {
            let invoice = invoice_row(&tx, tenant, id).await?;
            if invoice
                .try_get_by::<Option<i64>, _>("approved_at")?
                .is_none()
            {
                return Err(DigitalKeyError::Conflict);
            }
        }
        tx.commit().await?;
        Ok(Receipt { id })
    }

    pub async fn reject(
        &self,
        tenant: Uuid,
        actor: Uuid,
        id: Uuid,
    ) -> Result<Receipt, DigitalKeyError> {
        let tx = self.db.begin().await?;
        let updated = tx
            .execute_raw(statement(
                &tx,
                "UPDATE digital_key_invoices
             SET rejected_at=CASE WHEN received_at>$1 THEN received_at ELSE $1 END,rejected_by=$2
             WHERE tenant_id=$3 AND id=$4 AND approved_at IS NULL AND rejected_at IS NULL",
                [
                    Utc::now().timestamp_millis().into(),
                    actor.into(),
                    tenant.into(),
                    id.into(),
                ],
            ))
            .await?;
        if updated.rows_affected() == 0
            && invoice_row(&tx, tenant, id)
                .await?
                .try_get_by::<Option<i64>, _>("rejected_at")?
                .is_none()
        {
            return Err(DigitalKeyError::Conflict);
        }
        tx.commit().await?;
        Ok(Receipt { id })
    }

    pub async fn invoices(
        &self,
        tenant: Uuid,
        query: InvoiceQuery,
    ) -> Result<Vec<InvoiceView>, DigitalKeyError> {
        if query.offset > 100_000
            || query
                .sales_channel
                .as_deref()
                .is_some_and(|channel| !label(channel))
        {
            return Err(DigitalKeyError::Invalid("invalid invoice filters"));
        }
        let rows = self
            .db
            .query_all_raw(statement(
                &self.db,
                "SELECT * FROM digital_key_invoices WHERE tenant_id=$1
                 AND ($2 IS NULL OR sales_channel=$2)
                 AND (NOT $3 OR (approved_at IS NULL AND rejected_at IS NULL))
                 ORDER BY received_at DESC,id DESC LIMIT 100 OFFSET $4",
                [
                    tenant.into(),
                    query.sales_channel.into(),
                    query.pending_only.into(),
                    i64::from(query.offset).into(),
                ],
            ))
            .await?;
        rows.iter()
            .map(|row| view(row, Vec::new(), Vec::new()))
            .collect()
    }

    pub async fn invoice(&self, tenant: Uuid, id: Uuid) -> Result<InvoiceView, DigitalKeyError> {
        let row = invoice_row(&self.db, tenant, id).await?;
        let lines = lines(&self.db, tenant, id).await?;
        let allocations = if row.try_get_by::<Option<i64>, _>("approved_at")?.is_some() {
            self.db.query_all_raw(statement(&self.db,
                "SELECT u.line_id,b.id AS batch_id,u.issued_at,COUNT(*) AS quantity,b.currency,b.unit_cost
                 FROM digital_key_units u
                 JOIN digital_key_batches b ON b.tenant_id=u.tenant_id AND b.id=u.batch_id
                 WHERE u.tenant_id=$1 AND u.invoice_id=$2
                 GROUP BY u.line_id,b.id,u.issued_at,b.currency,b.unit_cost
                 ORDER BY u.line_id,b.id",
                [tenant.into(), id.into()],
            )).await?.into_iter().map(|row| Ok(Allocation {
                line_id: row.try_get_by("line_id")?,
                batch_id: row.try_get_by("batch_id")?,
                issued_at: row.try_get_by("issued_at")?,
                quantity: row.try_get_by("quantity")?,
                currency: row.try_get_by("currency")?,
                unit_cost_minor: row.try_get_by("unit_cost")?,
            })).collect::<Result<Vec<_>, DigitalKeyError>>()?
        } else {
            Vec::new()
        };
        view(&row, lines, allocations)
    }

    pub async fn validate_delivery_scope(
        &self,
        tenant: Uuid,
        client: Uuid,
        id: Uuid,
        store_id: &str,
        pools: &std::collections::BTreeSet<String>,
    ) -> Result<(), DigitalKeyError> {
        let invoice = owned_invoice(&self.db, tenant, client, id).await?;
        if invoice.try_get_by::<String, _>("store_id")? != store_id
            || lines(&self.db, tenant, id)
                .await?
                .iter()
                .any(|line| !pools.contains(&line.pool))
        {
            return Err(DigitalKeyError::NotFound);
        }
        Ok(())
    }

    pub async fn prepare_delivery(
        &self,
        tenant: Uuid,
        client: Uuid,
        id: Uuid,
        issue_on_delivery: bool,
    ) -> Result<Vec<DisclosedKey>, DigitalKeyError> {
        self.crypto.as_ref().ok_or(DigitalKeyError::Crypto)?;
        owned_invoice(&self.db, tenant, client, id).await?;
        if issue_on_delivery {
            self.approve_with_initiator(tenant, client, id, None)
                .await?;
        }
        self.disclose_to(tenant, client, id, true).await
    }

    pub async fn acknowledge_delivery(
        &self,
        tenant: Uuid,
        client: Uuid,
        id: Uuid,
    ) -> Result<Receipt, DigitalKeyError> {
        let updated = self.db.execute_raw(statement(&self.db,
            "UPDATE digital_key_invoices SET delivered_at=CASE WHEN delivery_started_at>$1 THEN delivery_started_at ELSE $1 END
             WHERE tenant_id=$2 AND client_id=$3 AND id=$4 AND delivery_started_at IS NOT NULL AND delivered_at IS NULL",
            [Utc::now().timestamp_millis().into(), tenant.into(), client.into(), id.into()],
        )).await?;
        if updated.rows_affected() == 0
            && owned_invoice(&self.db, tenant, client, id)
                .await?
                .try_get_by::<Option<i64>, _>("delivered_at")?
                .is_none()
        {
            return Err(DigitalKeyError::Pending);
        }
        Ok(Receipt { id })
    }

    pub async fn disclose(
        &self,
        tenant: Uuid,
        actor: Uuid,
        id: Uuid,
    ) -> Result<Vec<DisclosedKey>, DigitalKeyError> {
        self.disclose_to(tenant, actor, id, false).await
    }

    async fn disclose_to(
        &self,
        tenant: Uuid,
        actor: Uuid,
        id: Uuid,
        service: bool,
    ) -> Result<Vec<DisclosedKey>, DigitalKeyError> {
        let crypto = self.crypto.as_ref().ok_or(DigitalKeyError::Crypto)?;
        let tx = self.db.begin().await?;
        let invoice = if service {
            // Acknowledgement and service disclosure share this invoice-row write lock.
            let lock = tx
                .execute_raw(statement(
                    &tx,
                    "UPDATE digital_key_invoices
                 SET delivery_started_at=COALESCE(delivery_started_at,
                     CASE WHEN approved_at>$4 THEN approved_at ELSE $4 END)
                 WHERE tenant_id=$1 AND client_id=$2 AND id=$3 AND delivered_at IS NULL AND approved_at IS NOT NULL",
                    [tenant.into(), actor.into(), id.into(), Utc::now().timestamp_millis().into()],
                ))
                .await?;
            let invoice = owned_invoice(&tx, tenant, actor, id).await?;
            if invoice
                .try_get_by::<Option<i64>, _>("rejected_at")?
                .is_some()
                || invoice
                    .try_get_by::<Option<i64>, _>("delivered_at")?
                    .is_some()
            {
                return Err(DigitalKeyError::Conflict);
            }
            if lock.rows_affected() != 1 {
                return Err(DigitalKeyError::Pending);
            }
            invoice
        } else {
            invoice_row(&tx, tenant, id).await?
        };
        if invoice
            .try_get_by::<Option<i64>, _>("rejected_at")?
            .is_some()
        {
            return Err(DigitalKeyError::Conflict);
        }
        if invoice
            .try_get_by::<Option<i64>, _>("approved_at")?
            .is_none()
        {
            return Err(DigitalKeyError::Pending);
        }
        let rows = tx
            .query_all_raw(statement(
                &tx,
                "SELECT id,batch_id,pool,line_id,key_id,nonce,ciphertext FROM digital_key_units
             WHERE tenant_id=$1 AND invoice_id=$2 ORDER BY line_id,id",
                [tenant.into(), id.into()],
            ))
            .await?;
        // Never return a partial order, even after an inconsistent restore.
        let mut expected = lines(&tx, tenant, id)
            .await?
            .into_iter()
            .map(|line| ((line.line_id, line.pool), line.quantity))
            .collect::<std::collections::BTreeMap<_, _>>();
        if expected.is_empty() {
            return Err(DigitalKeyError::Storage);
        }
        let mut keys = Vec::with_capacity(rows.len());
        for row in rows {
            let identity = (row.try_get_by("line_id")?, row.try_get_by("pool")?);
            let remaining = expected
                .get_mut(&identity)
                .ok_or(DigitalKeyError::Storage)?;
            *remaining -= 1;
            let (line_id, pool) = identity;
            keys.push(DisclosedKey {
                line_id,
                pool,
                product_key: crypto
                    .open(
                        tenant,
                        row.try_get_by("id")?,
                        row.try_get_by("batch_id")?,
                        Sealed {
                            key_id: row.try_get_by("key_id")?,
                            nonce: row.try_get_by("nonce")?,
                            ciphertext: row.try_get_by("ciphertext")?,
                        },
                    )
                    .await?,
            });
        }
        if expected.values().any(|remaining| *remaining != 0) {
            return Err(DigitalKeyError::Storage);
        }
        let audit = tx.execute_raw(statement(&tx,
            "INSERT INTO digital_key_disclosures (tenant_id,id,invoice_id,disclosed_by,disclosed_at)
             VALUES ($1,$2,$3,$4,$5)",
            [tenant.into(), Uuid::new_v4().into(), id.into(), actor.into(), Utc::now().timestamp_millis().into()],
        )).await?;
        if audit.rows_affected() != 1 {
            return Err(DigitalKeyError::Storage);
        }
        tx.commit().await?;
        Ok(keys)
    }
}

async fn owned_invoice(
    db: &impl ConnectionTrait,
    tenant: Uuid,
    client: Uuid,
    id: Uuid,
) -> Result<QueryResult, DigitalKeyError> {
    db.query_one_raw(statement(db,
        "SELECT store_id,approved_at,rejected_at,delivered_at FROM digital_key_invoices WHERE tenant_id=$1 AND client_id=$2 AND id=$3",
        [tenant.into(), client.into(), id.into()],
    )).await?.ok_or(DigitalKeyError::NotFound)
}

async fn invoice_row(
    db: &impl ConnectionTrait,
    tenant: Uuid,
    id: Uuid,
) -> Result<QueryResult, DigitalKeyError> {
    db.query_one_raw(statement(
        db,
        "SELECT * FROM digital_key_invoices WHERE tenant_id=$1 AND id=$2",
        [tenant.into(), id.into()],
    ))
    .await?
    .ok_or(DigitalKeyError::NotFound)
}

async fn lines(
    db: &impl ConnectionTrait,
    tenant: Uuid,
    id: Uuid,
) -> Result<Vec<InvoiceLine>, DigitalKeyError> {
    let mut lines = db.query_all_raw(statement(db,
        "SELECT line_id,pool,quantity FROM digital_key_lines WHERE tenant_id=$1 AND invoice_id=$2 ORDER BY line_id",
        [tenant.into(), id.into()],
    )).await?.into_iter().map(|row| Ok(InvoiceLine {
        line_id: row.try_get_by("line_id")?,
        pool: row.try_get_by("pool")?,
        quantity: row.try_get_by("quantity")?,
    })).collect::<Result<Vec<_>, DigitalKeyError>>()?;
    lines.sort_unstable_by(|a, b| a.line_id.cmp(&b.line_id));
    Ok(lines)
}

fn view(
    row: &QueryResult,
    lines: Vec<InvoiceLine>,
    allocations: Vec<Allocation>,
) -> Result<InvoiceView, DigitalKeyError> {
    Ok(InvoiceView {
        id: row.try_get_by("id")?,
        invoice_id: row.try_get_by("invoice_id")?,
        invoice_number: row.try_get_by("invoice_number")?,
        order_id: row.try_get_by("order_id")?,
        store_id: row.try_get_by("store_id")?,
        sales_channel: row.try_get_by("sales_channel")?,
        received_at: row.try_get_by("received_at")?,
        paid_at: row.try_get_by("paid_at")?,
        approved_at: row.try_get_by("approved_at")?,
        rejected_at: row.try_get_by("rejected_at")?,
        delivery_started_at: row.try_get_by("delivery_started_at")?,
        delivered_at: row.try_get_by("delivered_at")?,
        lines,
        allocations,
    })
}
