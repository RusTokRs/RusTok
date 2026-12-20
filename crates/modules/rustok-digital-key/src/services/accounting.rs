use std::collections::BTreeMap;

use rustok_accounting_ports::{
    AccountingDocumentPostingPort, LinkedChargebackRequest, LinkedRefundRequest,
    LinkedSettlementRequest, PostingRuleAmount, PostingRuleRequest,
};
use rustok_api::{PortActor, PortContext, PortError};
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

pub(crate) enum AccountingPostingError {
    Source(DigitalKeyError),
    Owner(PortError),
}

impl Vault {
    /// One explicitly approved clearing posting per stored financial fact.
    pub(crate) async fn post_financial_fact_to_accounting(
        &self,
        provider: &dyn AccountingDocumentPostingPort,
        tenant: Uuid,
        invoice_id: Uuid,
        fact_id: Uuid,
        initiated_by: Uuid,
        locale: &str,
    ) -> Result<Uuid, AccountingPostingError> {
        let fact = self
            .read_financial_evidence(tenant, invoice_id, fact_id)
            .await
            .map_err(AccountingPostingError::Source)?;
        let key = format!("digital_key_financial:{}:{}", fact.kind, fact.id);
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::service("digital_key"),
            locale,
            &key,
        )
        .with_idempotency_key(key)
        .with_deadline(std::time::Duration::from_secs(5));
        if fact.kind == "refund" {
            let capture_id = fact
                .capture_id
                .ok_or(AccountingPostingError::Source(DigitalKeyError::Storage))?;
            return provider
                .post_linked_refund(
                    context,
                    LinkedRefundRequest {
                        document_type: "digital_key_financial".into(),
                        capture_document_id: capture_id,
                        capture_posting_key: format!("digital_key_financial:capture:{capture_id}"),
                        refund_document_id: fact.id,
                        currency_code: fact.currency,
                        amount_minor: fact.amount_minor,
                    },
                    Some(initiated_by),
                )
                .await
                .map_err(AccountingPostingError::Owner);
        }
        if fact.kind != "capture" {
            return Err(AccountingPostingError::Source(DigitalKeyError::Storage));
        }
        provider
            .post_document(
                context,
                PostingRuleRequest {
                    document_type: "digital_key_financial".into(),
                    operation_type: "capture".into(),
                    document_id: fact.id,
                    amounts: vec![PostingRuleAmount {
                        amount_minor: fact.amount_minor,
                        currency_code: fact.currency,
                        party_id: None,
                        contract_id: None,
                        item_id: None,
                        warehouse_id: None,
                    }],
                },
                Some(initiated_by),
            )
            .await
            .map_err(AccountingPostingError::Owner)
    }

    pub(crate) async fn post_chargeback_to_accounting(
        &self,
        provider: &dyn AccountingDocumentPostingPort,
        tenant: Uuid,
        invoice_id: Uuid,
        (capture_id, chargeback_id): (Uuid, Uuid),
        initiated_by: Uuid,
        locale: &str,
    ) -> Result<Uuid, AccountingPostingError> {
        let chargeback = self
            .read_chargeback(tenant, invoice_id, capture_id, chargeback_id)
            .await
            .map_err(AccountingPostingError::Source)?;
        let capture_id = chargeback.capture_id;
        let key = format!("digital_key_financial:chargeback:{}", chargeback.id);
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::service("digital_key"),
            locale,
            &key,
        )
        .with_idempotency_key(key)
        .with_deadline(std::time::Duration::from_secs(5));
        provider
            .post_linked_chargeback(
                context,
                LinkedChargebackRequest {
                    document_type: "digital_key_financial".into(),
                    capture_document_id: capture_id,
                    capture_posting_key: format!("digital_key_financial:capture:{capture_id}"),
                    chargeback_document_id: chargeback.id,
                    currency_code: chargeback.evidence.currency,
                    principal_minor: chargeback.evidence.principal_minor,
                },
                Some(initiated_by),
            )
            .await
            .map_err(AccountingPostingError::Owner)
    }

    /// One explicitly approved posting using only the stored allocation.
    pub(crate) async fn post_settlement_to_accounting(
        &self,
        provider: &dyn AccountingDocumentPostingPort,
        tenant: Uuid,
        invoice_id: Uuid,
        capture_id: Uuid,
        initiated_by: Uuid,
        locale: &str,
    ) -> Result<Uuid, AccountingPostingError> {
        let settlement = self
            .read_settlement(tenant, invoice_id, capture_id)
            .await
            .map_err(AccountingPostingError::Source)?;
        let evidence = settlement.evidence;
        let key = format!("digital_key_financial:settlement:{capture_id}");
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::service("digital_key"),
            locale,
            &key,
        )
        .with_idempotency_key(key)
        .with_deadline(std::time::Duration::from_secs(5));
        provider
            .post_linked_settlement(
                context,
                LinkedSettlementRequest {
                    document_type: "digital_key_financial".into(),
                    capture_document_id: capture_id,
                    capture_posting_key: format!("digital_key_financial:capture:{capture_id}"),
                    currency_code: evidence.currency,
                    gross_minor: evidence.gross_minor,
                    net_minor: evidence.net_minor,
                    provider_fee_minor: evidence.provider_fee_minor,
                    marketplace_fee_minor: evidence.marketplace_fee_minor,
                },
                Some(initiated_by),
            )
            .await
            .map_err(AccountingPostingError::Owner)
    }

    /// Manual and automatic posting use the same owner request and replay identity.
    pub(crate) async fn post_stock_document(
        &self,
        provider: &dyn AccountingDocumentPostingPort,
        tenant: Uuid,
        operation: StockOperation,
        id: Uuid,
        initiated_by: Option<Uuid>,
        locale: &str,
    ) -> Result<Uuid, AccountingPostingError> {
        let amounts = self
            .posting_amounts(tenant, operation, id)
            .await
            .map_err(AccountingPostingError::Source)?;
        let operation = operation.operation_type();
        let key = format!("digital_key:{operation}:{id}");
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::service("digital_key"),
            locale,
            &key,
        )
        .with_idempotency_key(key)
        .with_deadline(std::time::Duration::from_secs(5));
        let request = PostingRuleRequest {
            document_type: "digital_key".into(),
            operation_type: operation.into(),
            document_id: id,
            amounts: amounts
                .into_iter()
                .map(|(currency_code, amount_minor)| PostingRuleAmount {
                    currency_code,
                    amount_minor,
                    party_id: None,
                    contract_id: None,
                    item_id: None,
                    warehouse_id: None,
                })
                .collect(),
        };
        provider
            .post_document(context, request, initiated_by)
            .await
            .map_err(AccountingPostingError::Owner)
    }
}
