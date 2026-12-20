use chrono::Utc;
use rustok_core::money::normalize_currency_code;
use sea_orm::{ConnectionTrait, QueryResult, TransactionTrait};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{dto::label, error::DigitalKeyError};

use super::{Vault, statement};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FinancialKind {
    Capture,
    Refund,
}

impl FinancialKind {
    fn name(self) -> &'static str {
        match self {
            Self::Capture => "capture",
            Self::Refund => "refund",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FinancialEvidence {
    pub kind: FinancialKind,
    pub line_id: String,
    pub source_event: String,
    pub source_line: String,
    pub occurred_at: i64,
    pub currency: String,
    pub amount_minor: i64,
    pub quantity: Option<i32>,
    pub capture_id: Option<Uuid>,
}

impl FinancialEvidence {
    fn normalize(&mut self, now: i64) -> Result<(), DigitalKeyError> {
        self.currency = normalize_currency_code(&self.currency)
            .map_err(|_| DigitalKeyError::Invalid("invalid financial currency"))?;
        let valid_kind = match self.kind {
            FinancialKind::Capture => {
                self.capture_id.is_none() && self.quantity.is_some_and(|n| (1..=500).contains(&n))
            }
            FinancialKind::Refund => {
                self.quantity.is_none() && self.capture_id.is_some_and(|id| !id.is_nil())
            }
        };
        if !valid_kind
            || ![&self.line_id, &self.source_event, &self.source_line]
                .into_iter()
                .all(|value| label(value))
            || self.amount_minor <= 0
            || self.occurred_at <= 0
            || self.occurred_at > now.saturating_add(300_000)
        {
            return Err(DigitalKeyError::Invalid(
                "invalid digital financial evidence",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct RecordedFinancialEvidence {
    pub id: Uuid,
    pub invoice_id: Uuid,
    pub line_id: String,
    pub kind: String,
    pub source_event: String,
    pub source_line: String,
    pub occurred_at: i64,
    pub currency: String,
    pub amount_minor: i64,
    pub quantity: Option<i32>,
    pub capture_id: Option<Uuid>,
    pub refunded_minor: i64,
    pub charged_back_minor: i64,
    pub recorded_at: i64,
}

#[derive(Deserialize, Default)]
pub(crate) struct FinancialEvidenceQuery {
    pub before_id: Option<Uuid>,
    pub limit: Option<u32>,
}

#[derive(Serialize)]
pub(crate) struct FinancialEvidencePage {
    pub facts: Vec<RecordedFinancialEvidence>,
    pub next_before_id: Option<Uuid>,
}

impl RecordedFinancialEvidence {
    fn same_source_value(&self, invoice_id: Uuid, evidence: &FinancialEvidence) -> bool {
        self.invoice_id == invoice_id
            && self.kind == evidence.kind.name()
            && self.line_id == evidence.line_id
            && self.occurred_at == evidence.occurred_at
            && self.currency == evidence.currency
            && self.amount_minor == evidence.amount_minor
            && self.quantity == evidence.quantity
            && self.capture_id == evidence.capture_id
    }

    fn from_row(row: QueryResult) -> Result<Self, DigitalKeyError> {
        Ok(Self {
            id: row.try_get_by("id")?,
            invoice_id: row.try_get_by("invoice_id")?,
            line_id: row.try_get_by("line_id")?,
            kind: row.try_get_by("kind")?,
            source_event: row.try_get_by("source_event")?,
            source_line: row.try_get_by("source_line")?,
            occurred_at: row.try_get_by("occurred_at")?,
            currency: row.try_get_by("currency")?,
            amount_minor: row.try_get_by("amount_minor")?,
            quantity: row.try_get_by("quantity")?,
            capture_id: row.try_get_by("capture_id")?,
            refunded_minor: row.try_get_by("refunded_minor")?,
            charged_back_minor: row.try_get_by("charged_back_minor")?,
            recorded_at: row.try_get_by("recorded_at")?,
        })
    }
}

impl Vault {
    /// Persist authenticated source evidence only; it cannot change stock or post to Accounting.
    pub(crate) async fn record_financial_evidence(
        &self,
        tenant: Uuid,
        client: Uuid,
        store_id: &str,
        invoice_id: Uuid,
        mut evidence: FinancialEvidence,
    ) -> Result<Uuid, DigitalKeyError> {
        let recorded_at = Utc::now().timestamp_millis();
        evidence.normalize(recorded_at)?;
        let tx = self.db.begin().await?;
        let id = Uuid::new_v4();
        // Begin with a write, including on SQLite. An already committed source
        // identity is replayed unchanged; no refund counter is touched again.
        let inserted = tx.execute_raw(statement(&tx,
            "INSERT INTO digital_key_financial_facts
               (tenant_id,id,client_id,invoice_id,line_id,kind,source_event,source_line,
                occurred_at,currency,amount_minor,quantity,capture_id,recorded_at)
             SELECT i.tenant_id,$1,i.client_id,i.id,l.line_id,$2,$3,$4,$5,$6,$7,$8,$9,$15
             FROM digital_key_invoices i
             JOIN digital_key_lines l ON l.tenant_id=i.tenant_id AND l.invoice_id=i.id
             WHERE i.tenant_id=$10 AND i.client_id=$11 AND i.id=$12 AND i.store_id=$13 AND l.line_id=$14
                AND (($2='capture' AND i.paid_at IS NOT NULL AND l.quantity=$8)
                  OR ($2='refund' AND EXISTS (
                      SELECT 1 FROM digital_key_financial_facts original
                      WHERE original.tenant_id=i.tenant_id AND original.client_id=i.client_id
                        AND original.invoice_id=i.id AND original.line_id=l.line_id
                        AND original.id=$9 AND original.kind='capture'
                        AND original.currency=$6 AND original.occurred_at<=$5)))
             ON CONFLICT DO NOTHING",
            [id.into(),evidence.kind.name().into(),evidence.source_event.clone().into(),
             evidence.source_line.clone().into(),evidence.occurred_at.into(),evidence.currency.clone().into(),
             evidence.amount_minor.into(),evidence.quantity.into(),evidence.capture_id.into(),
             tenant.into(),client.into(),invoice_id.into(),store_id.into(),evidence.line_id.clone().into(),recorded_at.into()],
        )).await?;
        if inserted.rows_affected() != 1 {
            let owned_line = tx.query_one_raw(statement(&tx,
                "SELECT 1 FROM digital_key_invoices i JOIN digital_key_lines l
                   ON l.tenant_id=i.tenant_id AND l.invoice_id=i.id
                 WHERE i.tenant_id=$1 AND i.client_id=$2 AND i.id=$3 AND i.store_id=$4 AND l.line_id=$5",
                [tenant.into(),client.into(),invoice_id.into(),store_id.into(),evidence.line_id.clone().into()],
            )).await?;
            if owned_line.is_none() {
                return Err(DigitalKeyError::NotFound);
            }
            let previous = tx.query_one_raw(statement(&tx,
                "SELECT id,invoice_id,line_id,kind,source_event,source_line,occurred_at,currency,amount_minor,quantity,capture_id,refunded_minor,charged_back_minor,recorded_at
                 FROM digital_key_financial_facts WHERE tenant_id=$1 AND client_id=$2 AND kind=$3 AND source_event=$4 AND source_line=$5",
                [tenant.into(),client.into(),evidence.kind.name().into(),
                 evidence.source_event.clone().into(),evidence.source_line.clone().into()],
            )).await?.map(RecordedFinancialEvidence::from_row).transpose()?;
            if let Some(previous) =
                previous.filter(|previous| previous.same_source_value(invoice_id, &evidence))
            {
                tx.commit().await?;
                return Ok(previous.id);
            }
            return Err(DigitalKeyError::Conflict);
        }
        if let Some(capture_id) = evidence.capture_id {
            reserve_capture_debit(
                &tx,
                tenant,
                capture_id,
                evidence.amount_minor,
                CaptureDebit::Refund,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(id)
    }

    pub(crate) async fn list_financial_evidence(
        &self,
        tenant: Uuid,
        invoice: Uuid,
        query: FinancialEvidenceQuery,
    ) -> Result<FinancialEvidencePage, DigitalKeyError> {
        let limit = query.limit.unwrap_or(50);
        if !(1..=100).contains(&limit) || query.before_id.is_some_and(|id| id.is_nil()) {
            return Err(DigitalKeyError::Invalid("invalid financial evidence page"));
        }
        let mut sql = "SELECT id,invoice_id,line_id,kind,source_event,source_line,occurred_at,currency,amount_minor,quantity,capture_id,refunded_minor,charged_back_minor,recorded_at
                      FROM digital_key_financial_facts WHERE tenant_id=$1 AND invoice_id=$2".to_string();
        let mut values = vec![tenant.into(), invoice.into(), (i64::from(limit) + 1).into()];
        if let Some(cursor) = query.before_id {
            sql.push_str(
                " AND (occurred_at,id) < (SELECT occurred_at,id FROM digital_key_financial_facts
                     WHERE tenant_id=$1 AND invoice_id=$2 AND id=$4)",
            );
            values.push(cursor.into());
        }
        sql.push_str(" ORDER BY occurred_at DESC,id DESC LIMIT $3");
        let mut rows = self
            .db
            .query_all_raw(statement(&self.db, &sql, values))
            .await?;
        let has_next = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let facts: Vec<_> = rows
            .into_iter()
            .map(RecordedFinancialEvidence::from_row)
            .collect::<Result<_, _>>()?;
        Ok(FinancialEvidencePage {
            next_before_id: facts.last().filter(|_| has_next).map(|row| row.id),
            facts,
        })
    }

    pub(crate) async fn read_financial_evidence(
        &self,
        tenant: Uuid,
        invoice: Uuid,
        id: Uuid,
    ) -> Result<RecordedFinancialEvidence, DigitalKeyError> {
        let row = self.db.query_one_raw(statement(&self.db,
            "SELECT id,invoice_id,line_id,kind,source_event,source_line,occurred_at,currency,amount_minor,quantity,capture_id,refunded_minor,charged_back_minor,recorded_at
             FROM digital_key_financial_facts WHERE tenant_id=$1 AND invoice_id=$2 AND id=$3",
            [tenant.into(),invoice.into(),id.into()],
        )).await?.ok_or(DigitalKeyError::NotFound)?;
        RecordedFinancialEvidence::from_row(row)
    }
}

pub(super) enum CaptureDebit {
    Refund,
    Chargeback,
}

/// Both kinds of debit compete on the same captured row. The insert of the
/// source fact and this conditional update must commit or roll back together.
pub(super) async fn reserve_capture_debit(
    tx: &sea_orm::DatabaseTransaction,
    tenant: Uuid,
    capture_id: Uuid,
    amount_minor: i64,
    debit: CaptureDebit,
) -> Result<(), DigitalKeyError> {
    let column = match debit {
        CaptureDebit::Refund => "refunded_minor",
        CaptureDebit::Chargeback => "charged_back_minor",
    };
    let sql = format!(
        "UPDATE digital_key_financial_facts SET {column}={column}+$1
         WHERE tenant_id=$2 AND id=$3 AND kind='capture'
           AND $1 <= amount_minor - refunded_minor - charged_back_minor"
    );
    let updated = tx
        .execute_raw(statement(
            tx,
            &sql,
            [amount_minor.into(), tenant.into(), capture_id.into()],
        ))
        .await?;
    if updated.rows_affected() != 1 {
        return Err(DigitalKeyError::Conflict);
    }
    Ok(())
}
