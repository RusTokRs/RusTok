use chrono::Utc;
use rustok_core::money::normalize_currency_code;
use sea_orm::{ConnectionTrait, QueryResult, TransactionTrait};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{dto::label, error::DigitalKeyError};

use super::{
    Vault,
    financial_evidence::{CaptureDebit, reserve_capture_debit},
    statement,
};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConfirmedChargeback {
    pub dispute_id: String,
    pub source_line: String,
    pub debited_at: i64,
    pub currency: String,
    pub principal_minor: i64,
}

impl ConfirmedChargeback {
    fn normalize(&mut self, now: i64) -> Result<(), DigitalKeyError> {
        self.currency = normalize_currency_code(&self.currency)
            .map_err(|_| DigitalKeyError::Invalid("invalid chargeback currency"))?;
        if !label(&self.dispute_id)
            || !label(&self.source_line)
            || self.debited_at <= 0
            || self.debited_at > now.saturating_add(300_000)
            || self.principal_minor <= 0
        {
            return Err(DigitalKeyError::Invalid("invalid confirmed chargeback"));
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct RecordedChargeback {
    pub id: Uuid,
    pub invoice_id: Uuid,
    pub capture_id: Uuid,
    pub recorded_at: i64,
    #[serde(flatten)]
    pub evidence: ConfirmedChargeback,
}

impl RecordedChargeback {
    fn from_row(row: QueryResult) -> Result<Self, DigitalKeyError> {
        Ok(Self {
            id: row.try_get_by("id")?,
            invoice_id: row.try_get_by("invoice_id")?,
            capture_id: row.try_get_by("capture_id")?,
            recorded_at: row.try_get_by("recorded_at")?,
            evidence: ConfirmedChargeback {
                dispute_id: row.try_get_by("dispute_id")?,
                source_line: row.try_get_by("source_line")?,
                debited_at: row.try_get_by("debited_at")?,
                currency: row.try_get_by("currency")?,
                principal_minor: row.try_get_by("principal_minor")?,
            },
        })
    }
}

impl Vault {
    /// Record a confirmed principal debit, not an opened dispute or a payment instruction.
    pub(crate) async fn record_chargeback(
        &self,
        tenant: Uuid,
        client: Uuid,
        store: &str,
        invoice_id: Uuid,
        capture_id: Uuid,
        mut evidence: ConfirmedChargeback,
    ) -> Result<RecordedChargeback, DigitalKeyError> {
        let recorded_at = Utc::now().timestamp_millis();
        evidence.normalize(recorded_at)?;
        let tx = self.db.begin().await?;
        let id = Uuid::new_v4();
        let inserted = tx.execute_raw(statement(&tx,
            "INSERT INTO digital_key_chargebacks
              (tenant_id,id,client_id,capture_id,dispute_id,source_line,debited_at,recorded_at,currency,principal_minor)
             SELECT f.tenant_id,$1,f.client_id,f.id,$2,$3,$4,$5,$6,$7
             FROM digital_key_financial_facts f JOIN digital_key_invoices i
               ON i.tenant_id=f.tenant_id AND i.id=f.invoice_id AND i.client_id=f.client_id
             WHERE f.tenant_id=$8 AND f.client_id=$9 AND f.invoice_id=$10 AND f.id=$11
               AND i.store_id=$12 AND f.kind='capture' AND f.currency=$6 AND f.occurred_at<=$4
             ON CONFLICT DO NOTHING",
            [id.into(),evidence.dispute_id.as_str().into(),evidence.source_line.as_str().into(),
             evidence.debited_at.into(),recorded_at.into(),evidence.currency.as_str().into(),
             evidence.principal_minor.into(),tenant.into(),client.into(),invoice_id.into(),capture_id.into(),store.into()],
        )).await?;
        if inserted.rows_affected() == 1 {
            reserve_capture_debit(
                &tx,
                tenant,
                capture_id,
                evidence.principal_minor,
                CaptureDebit::Chargeback,
            )
            .await?;
            tx.commit().await?;
            return Ok(RecordedChargeback {
                id,
                invoice_id,
                capture_id,
                recorded_at,
                evidence,
            });
        }

        // Resolve replay only after confirming the exact capture in the bridge's store.
        let row = tx
            .query_one_raw(statement(
                &tx,
                "SELECT c.id,f.invoice_id,c.capture_id,c.dispute_id,c.source_line,c.debited_at,
                    c.recorded_at,c.currency,c.principal_minor
             FROM digital_key_financial_facts f JOIN digital_key_invoices i
               ON i.tenant_id=f.tenant_id AND i.id=f.invoice_id AND i.client_id=f.client_id
             LEFT JOIN digital_key_chargebacks c
               ON c.tenant_id=f.tenant_id AND c.client_id=f.client_id AND c.capture_id=f.id
               AND c.dispute_id=$6 AND c.source_line=$7
             WHERE f.tenant_id=$1 AND f.client_id=$2 AND f.invoice_id=$3 AND f.id=$4
               AND i.store_id=$5 AND f.kind='capture'",
                [
                    tenant.into(),
                    client.into(),
                    invoice_id.into(),
                    capture_id.into(),
                    store.into(),
                    evidence.dispute_id.as_str().into(),
                    evidence.source_line.as_str().into(),
                ],
            ))
            .await?
            .ok_or(DigitalKeyError::NotFound)?;
        if row.try_get_by::<Option<Uuid>, _>("id")?.is_none() {
            return Err(DigitalKeyError::Conflict);
        }
        let previous = RecordedChargeback::from_row(row)?;
        if previous.evidence != evidence {
            return Err(DigitalKeyError::Conflict);
        }
        tx.commit().await?;
        Ok(previous)
    }

    pub(crate) async fn read_chargeback(
        &self,
        tenant: Uuid,
        invoice: Uuid,
        capture: Uuid,
        id: Uuid,
    ) -> Result<RecordedChargeback, DigitalKeyError> {
        let row = self.db.query_one_raw(statement(&self.db,
            "SELECT c.id,f.invoice_id,c.capture_id,c.dispute_id,c.source_line,c.debited_at,
                    c.recorded_at,c.currency,c.principal_minor
             FROM digital_key_chargebacks c JOIN digital_key_financial_facts f
               ON f.tenant_id=c.tenant_id AND f.id=c.capture_id AND f.client_id=c.client_id
             WHERE c.tenant_id=$1 AND f.invoice_id=$2 AND c.capture_id=$3 AND c.id=$4 AND f.kind='capture'",
            [tenant.into(),invoice.into(),capture.into(),id.into()],
        )).await?.ok_or(DigitalKeyError::NotFound)?;
        RecordedChargeback::from_row(row)
    }
}
