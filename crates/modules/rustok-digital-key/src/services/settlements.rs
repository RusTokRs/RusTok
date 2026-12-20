use chrono::Utc;
use rustok_core::money::normalize_currency_code;
use sea_orm::{ConnectionTrait, QueryResult, TransactionTrait};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{dto::label, error::DigitalKeyError};

use super::{Vault, statement};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SettlementEvidence {
    pub payout_id: String,
    pub payout_line: String,
    pub settled_at: i64,
    pub currency: String,
    pub gross_minor: i64,
    pub provider_fee_minor: i64,
    pub marketplace_fee_minor: i64,
    pub net_minor: i64,
}

impl SettlementEvidence {
    fn normalize(&mut self, now: i64) -> Result<(), DigitalKeyError> {
        self.currency = normalize_currency_code(&self.currency)
            .map_err(|_| DigitalKeyError::Invalid("invalid settlement currency"))?;
        if !label(&self.payout_id)
            || !label(&self.payout_line)
            || self.settled_at <= 0
            || self.settled_at > now.saturating_add(300_000)
            || self.gross_minor <= 0
            || self.provider_fee_minor < 0
            || self.marketplace_fee_minor < 0
            || self.net_minor < 0
            || self
                .provider_fee_minor
                .checked_add(self.marketplace_fee_minor)
                .and_then(|fees| fees.checked_add(self.net_minor))
                != Some(self.gross_minor)
        {
            return Err(DigitalKeyError::Invalid("invalid settlement evidence"));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub(crate) struct RecordedSettlement {
    pub invoice_id: Uuid,
    pub capture_id: Uuid,
    pub recorded_at: i64,
    #[serde(flatten)]
    pub evidence: SettlementEvidence,
}

impl RecordedSettlement {
    fn from_row(row: QueryResult) -> Result<Self, DigitalKeyError> {
        Ok(Self {
            invoice_id: row.try_get_by("invoice_id")?,
            capture_id: row.try_get_by("capture_id")?,
            recorded_at: row.try_get_by("recorded_at")?,
            evidence: SettlementEvidence {
                payout_id: row.try_get_by("payout_id")?,
                payout_line: row.try_get_by("payout_line")?,
                settled_at: row.try_get_by("settled_at")?,
                currency: row.try_get_by("currency")?,
                gross_minor: row.try_get_by("gross_minor")?,
                provider_fee_minor: row.try_get_by("provider_fee_minor")?,
                marketplace_fee_minor: row.try_get_by("marketplace_fee_minor")?,
                net_minor: row.try_get_by("net_minor")?,
            },
        })
    }
}

impl Vault {
    /// Record one confirmed full capture allocation, never an inferred payout.
    pub(crate) async fn record_settlement(
        &self,
        tenant: Uuid,
        client: Uuid,
        store: &str,
        invoice_id: Uuid,
        capture_id: Uuid,
        mut evidence: SettlementEvidence,
    ) -> Result<RecordedSettlement, DigitalKeyError> {
        let recorded_at = Utc::now().timestamp_millis();
        evidence.normalize(recorded_at)?;
        let tx = self.db.begin().await?;
        let inserted = tx.execute_raw(statement(&tx,
            "INSERT INTO digital_key_settlements
               (tenant_id,capture_id,client_id,payout_id,payout_line,settled_at,recorded_at,currency,
                gross_minor,provider_fee_minor,marketplace_fee_minor,net_minor)
             SELECT f.tenant_id,f.id,f.client_id,$1,$2,$3,$4,$5,$6,$7,$8,$9
             FROM digital_key_financial_facts f JOIN digital_key_invoices i
               ON i.tenant_id=f.tenant_id AND i.id=f.invoice_id AND i.client_id=f.client_id
             WHERE f.tenant_id=$10 AND f.client_id=$11 AND f.invoice_id=$12 AND f.id=$13
                AND i.store_id=$14 AND f.kind='capture' AND f.currency=$5
                AND f.amount_minor=$6 AND f.occurred_at<=$3
             ON CONFLICT DO NOTHING",
            [evidence.payout_id.as_str().into(),evidence.payout_line.as_str().into(),
             evidence.settled_at.into(),recorded_at.into(),evidence.currency.as_str().into(),
             evidence.gross_minor.into(),evidence.provider_fee_minor.into(),evidence.marketplace_fee_minor.into(),
             evidence.net_minor.into(),tenant.into(),client.into(),invoice_id.into(),capture_id.into(),store.into()],
        )).await?;
        if inserted.rows_affected() == 1 {
            tx.commit().await?;
            return Ok(RecordedSettlement {
                invoice_id,
                capture_id,
                recorded_at,
                evidence,
            });
        }

        // Match the exact admitted capture before inspecting a replay.
        let row = tx.query_one_raw(statement(&tx,
            "SELECT f.invoice_id,s.capture_id,s.recorded_at,s.payout_id,s.payout_line,s.settled_at,
                    s.currency,s.gross_minor,s.provider_fee_minor,s.marketplace_fee_minor,s.net_minor
             FROM digital_key_financial_facts f JOIN digital_key_invoices i
               ON i.tenant_id=f.tenant_id AND i.id=f.invoice_id AND i.client_id=f.client_id
             LEFT JOIN digital_key_settlements s ON s.tenant_id=f.tenant_id AND s.capture_id=f.id
             WHERE f.tenant_id=$1 AND f.client_id=$2 AND f.invoice_id=$3 AND f.id=$4
                AND i.store_id=$5 AND f.kind='capture'",
            [tenant.into(),client.into(),invoice_id.into(),capture_id.into(),store.into()],
        )).await?.ok_or(DigitalKeyError::NotFound)?;
        if row.try_get_by::<Option<Uuid>, _>("capture_id")?.is_none() {
            return Err(DigitalKeyError::Conflict);
        }
        let previous = RecordedSettlement::from_row(row)?;
        if previous.evidence != evidence {
            return Err(DigitalKeyError::Conflict);
        }
        tx.commit().await?;
        Ok(previous)
    }

    pub(crate) async fn read_settlement(
        &self,
        tenant: Uuid,
        invoice: Uuid,
        capture: Uuid,
    ) -> Result<RecordedSettlement, DigitalKeyError> {
        let row = self.db.query_one_raw(statement(&self.db,
            "SELECT f.invoice_id,s.capture_id,s.recorded_at,s.payout_id,s.payout_line,s.settled_at,
                    s.currency,s.gross_minor,s.provider_fee_minor,s.marketplace_fee_minor,s.net_minor
             FROM digital_key_settlements s JOIN digital_key_financial_facts f
               ON f.tenant_id=s.tenant_id AND f.id=s.capture_id AND f.client_id=s.client_id
             WHERE s.tenant_id=$1 AND f.invoice_id=$2 AND s.capture_id=$3 AND f.kind='capture'",
            [tenant.into(),invoice.into(),capture.into()],
        )).await?.ok_or(DigitalKeyError::NotFound)?;
        RecordedSettlement::from_row(row)
    }
}
