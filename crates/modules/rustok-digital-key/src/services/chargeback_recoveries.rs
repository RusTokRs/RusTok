use chrono::Utc;
use rustok_core::money::normalize_currency_code;
use sea_orm::{ConnectionTrait, QueryResult, TransactionTrait};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{dto::label, error::DigitalKeyError};

use super::{Vault, statement};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConfirmedRecovery {
    pub source_event: String,
    pub source_line: String,
    pub credited_at: i64,
    pub currency: String,
    pub principal_minor: i64,
}

impl ConfirmedRecovery {
    fn normalize(&mut self, now: i64) -> Result<(), DigitalKeyError> {
        self.currency = normalize_currency_code(&self.currency)
            .map_err(|_| DigitalKeyError::Invalid("invalid chargeback recovery currency"))?;
        if !label(&self.source_event)
            || !label(&self.source_line)
            || self.credited_at <= 0
            || self.credited_at > now.saturating_add(300_000)
            || self.principal_minor <= 0
        {
            return Err(DigitalKeyError::Invalid(
                "invalid confirmed chargeback recovery",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct RecordedRecovery {
    pub id: Uuid,
    pub invoice_id: Uuid,
    pub capture_id: Uuid,
    pub chargeback_id: Uuid,
    pub recorded_at: i64,
    #[serde(flatten)]
    pub evidence: ConfirmedRecovery,
}

impl RecordedRecovery {
    fn from_row(row: QueryResult) -> Result<Self, DigitalKeyError> {
        Ok(Self {
            id: row.try_get_by("id")?,
            invoice_id: row.try_get_by("invoice_id")?,
            capture_id: row.try_get_by("capture_id")?,
            chargeback_id: row.try_get_by("chargeback_id")?,
            recorded_at: row.try_get_by("recorded_at")?,
            evidence: ConfirmedRecovery {
                source_event: row.try_get_by("source_event")?,
                source_line: row.try_get_by("source_line")?,
                credited_at: row.try_get_by("credited_at")?,
                currency: row.try_get_by("currency")?,
                principal_minor: row.try_get_by("principal_minor")?,
            },
        })
    }
}

impl Vault {
    /// Record money already credited by the provider, not a dispute outcome.
    /// Intake does not reopen capture principal or write an Accounting journal.
    pub(crate) async fn record_chargeback_recovery(
        &self,
        tenant: Uuid,
        client: Uuid,
        store: &str,
        invoice_id: Uuid,
        (capture_id, chargeback_id): (Uuid, Uuid),
        mut evidence: ConfirmedRecovery,
    ) -> Result<RecordedRecovery, DigitalKeyError> {
        let recorded_at = Utc::now().timestamp_millis();
        evidence.normalize(recorded_at)?;
        let tx = self.db.begin().await?;
        let id = Uuid::new_v4();
        let inserted = tx.execute_raw(statement(&tx,
            "INSERT INTO digital_key_chargeback_recoveries
               (tenant_id,id,client_id,chargeback_id,source_event,source_line,credited_at,recorded_at,currency,principal_minor)
             SELECT c.tenant_id,$1,c.client_id,c.id,$2,$3,$4,$5,$6,$7
             FROM digital_key_chargebacks c JOIN digital_key_financial_facts f
               ON f.tenant_id=c.tenant_id AND f.id=c.capture_id AND f.client_id=c.client_id
             JOIN digital_key_invoices i
               ON i.tenant_id=f.tenant_id AND i.id=f.invoice_id AND i.client_id=f.client_id
             WHERE c.tenant_id=$8 AND c.client_id=$9 AND f.invoice_id=$10
               AND c.capture_id=$11 AND c.id=$12 AND i.store_id=$13
               AND f.kind='capture' AND c.currency=$6 AND c.debited_at<=$4
             ON CONFLICT DO NOTHING",
            [id.into(),evidence.source_event.as_str().into(),evidence.source_line.as_str().into(),
             evidence.credited_at.into(),recorded_at.into(),evidence.currency.as_str().into(),
             evidence.principal_minor.into(),tenant.into(),client.into(),invoice_id.into(),
             capture_id.into(),chargeback_id.into(),store.into()],
        )).await?;
        if inserted.rows_affected() == 1 {
            // Reserve against the original debit in the same transaction:
            // concurrently accepted credits must not exceed its principal.
            let updated = tx
                .execute_raw(statement(
                    &tx,
                    "UPDATE digital_key_chargebacks SET recovered_minor=recovered_minor+$1
                 WHERE tenant_id=$2 AND id=$3 AND $1 <= principal_minor - recovered_minor",
                    [
                        evidence.principal_minor.into(),
                        tenant.into(),
                        chargeback_id.into(),
                    ],
                ))
                .await?;
            if updated.rows_affected() != 1 {
                return Err(DigitalKeyError::Conflict);
            }
            tx.commit().await?;
            return Ok(RecordedRecovery {
                id,
                invoice_id,
                capture_id,
                chargeback_id,
                recorded_at,
                evidence,
            });
        }

        let row = tx.query_one_raw(statement(&tx,
            "SELECT r.id,f.invoice_id,c.capture_id,r.chargeback_id,r.source_event,r.source_line,
                    r.credited_at,r.recorded_at,r.currency,r.principal_minor
             FROM digital_key_chargebacks c JOIN digital_key_financial_facts f
               ON f.tenant_id=c.tenant_id AND f.id=c.capture_id AND f.client_id=c.client_id
             JOIN digital_key_invoices i
               ON i.tenant_id=f.tenant_id AND i.id=f.invoice_id AND i.client_id=f.client_id
             LEFT JOIN digital_key_chargeback_recoveries r
               ON r.tenant_id=c.tenant_id AND r.client_id=c.client_id AND r.chargeback_id=c.id
               AND r.source_event=$7 AND r.source_line=$8
             WHERE c.tenant_id=$1 AND c.client_id=$2 AND f.invoice_id=$3
               AND c.capture_id=$4 AND c.id=$5 AND i.store_id=$6 AND f.kind='capture'",
            [tenant.into(),client.into(),invoice_id.into(),capture_id.into(),chargeback_id.into(),store.into(),
             evidence.source_event.as_str().into(),evidence.source_line.as_str().into()],
        )).await?.ok_or(DigitalKeyError::NotFound)?;
        if row.try_get_by::<Option<Uuid>, _>("id")?.is_none() {
            return Err(DigitalKeyError::Conflict);
        }
        let previous = RecordedRecovery::from_row(row)?;
        if previous.evidence != evidence {
            return Err(DigitalKeyError::Conflict);
        }
        tx.commit().await?;
        Ok(previous)
    }

    pub(crate) async fn read_chargeback_recovery(
        &self,
        tenant: Uuid,
        invoice: Uuid,
        capture: Uuid,
        chargeback: Uuid,
        id: Uuid,
    ) -> Result<RecordedRecovery, DigitalKeyError> {
        let row = self.db.query_one_raw(statement(&self.db,
            "SELECT r.id,f.invoice_id,c.capture_id,r.chargeback_id,r.source_event,r.source_line,
                    r.credited_at,r.recorded_at,r.currency,r.principal_minor
             FROM digital_key_chargeback_recoveries r JOIN digital_key_chargebacks c
               ON c.tenant_id=r.tenant_id AND c.id=r.chargeback_id AND c.client_id=r.client_id
             JOIN digital_key_financial_facts f
               ON f.tenant_id=c.tenant_id AND f.id=c.capture_id AND f.client_id=c.client_id
             WHERE r.tenant_id=$1 AND f.invoice_id=$2 AND c.capture_id=$3 AND c.id=$4 AND r.id=$5
               AND f.kind='capture'",
            [tenant.into(),invoice.into(),capture.into(),chargeback.into(),id.into()],
        )).await?.ok_or(DigitalKeyError::NotFound)?;
        RecordedRecovery::from_row(row)
    }
}
