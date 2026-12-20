use rustok_accounting_ports::PostingRuleAmount;

use super::*;

enum Kind {
    Refund,
    Chargeback,
}

impl Kind {
    fn operation(&self) -> &'static str {
        match self {
            Self::Refund => LINKED_REFUND_OPERATION,
            Self::Chargeback => LINKED_CHARGEBACK_OPERATION,
        }
    }

    fn capture_link(&self, journal: &JournalTransactionResponse) -> Option<Uuid> {
        match self {
            Self::Refund => journal.refunds_transaction_id,
            Self::Chargeback => journal.chargeback_of_transaction_id,
        }
    }
}

pub(super) struct Debit {
    kind: Kind,
    document_type: String,
    capture_document_id: Uuid,
    capture_posting_key: String,
    debit_document_id: Uuid,
    currency_code: String,
    amount_minor: i64,
}

impl From<LinkedRefundRequest> for Debit {
    fn from(request: LinkedRefundRequest) -> Self {
        Self {
            kind: Kind::Refund,
            document_type: request.document_type,
            capture_document_id: request.capture_document_id,
            capture_posting_key: request.capture_posting_key,
            debit_document_id: request.refund_document_id,
            currency_code: request.currency_code,
            amount_minor: request.amount_minor,
        }
    }
}

impl From<LinkedChargebackRequest> for Debit {
    fn from(request: LinkedChargebackRequest) -> Self {
        Self {
            kind: Kind::Chargeback,
            document_type: request.document_type,
            capture_document_id: request.capture_document_id,
            capture_posting_key: request.capture_posting_key,
            debit_document_id: request.chargeback_document_id,
            currency_code: request.currency_code,
            amount_minor: request.principal_minor,
        }
    }
}

impl Debit {
    fn receipt_digest(&self) -> AccountingResult<String> {
        // Preserve the published wire type in the receipt. In particular,
        // retries of refunds committed before chargebacks must still match.
        match self.kind {
            Kind::Refund => request_digest(&(
                self.kind.operation(),
                LinkedRefundRequest {
                    document_type: self.document_type.clone(),
                    capture_document_id: self.capture_document_id,
                    capture_posting_key: self.capture_posting_key.clone(),
                    refund_document_id: self.debit_document_id,
                    currency_code: self.currency_code.clone(),
                    amount_minor: self.amount_minor,
                },
            )),
            Kind::Chargeback => request_digest(&(
                self.kind.operation(),
                LinkedChargebackRequest {
                    document_type: self.document_type.clone(),
                    capture_document_id: self.capture_document_id,
                    capture_posting_key: self.capture_posting_key.clone(),
                    chargeback_document_id: self.debit_document_id,
                    currency_code: self.currency_code.clone(),
                    principal_minor: self.amount_minor,
                },
            )),
        }
    }
}

pub(super) async fn post(
    service: &AccountingJournalService,
    context: PortContext,
    mut request: Debit,
    initiated_by: Option<Uuid>,
) -> Result<Uuid, PortError> {
    let tenant = admit(&context, true)?;
    request.document_type = request.document_type.trim().to_owned();
    if context.actor.kind != PortActorKind::Service
        || initiated_by.is_some_and(|id| id.is_nil())
        || request.document_type.is_empty()
        || request.document_type.len() > 64
        || request.capture_document_id.is_nil()
        || request.debit_document_id.is_nil()
        || request.capture_document_id == request.debit_document_id
        || request.capture_posting_key.trim().is_empty()
        || request.capture_posting_key.len() > 128
        || request.amount_minor <= 0
    {
        let (code, message) = match request.kind {
            Kind::Refund => (
                "accounting.invalid_linked_refund",
                "Invalid refund identity, service actor or amount",
            ),
            Kind::Chargeback => (
                "accounting.invalid_linked_chargeback",
                "Invalid chargeback identity, service actor or amount",
            ),
        };
        return Err(PortError::validation(code, message));
    }
    request.currency_code = currency(&request.currency_code)?;
    let digest = request.receipt_digest()?;
    with_deadline(&context, async {
        let tx = service.db.begin().await?;
        let journal = match claim(&tx, &context, tenant, "document", digest, initiated_by).await? {
            JournalClaim::Replay(result) => {
                if request.kind.capture_link(&result).is_none() {
                    return Err(AccountingError::InvariantViolation("Linked debit receipt has no capture".into()));
                }
                tx.commit().await?;
                return Ok(result.id);
            }
            JournalClaim::New(id) => id,
        };
        let capture = linked_capture::load(
            &tx, tenant, &context.actor.id, &request.document_type,
            request.capture_document_id, &request.capture_posting_key,
        ).await?;
        let capture_id = capture.id;
        let debit = capture.postings.iter().find(|line| line.direction == PostingDirection::Debit)
            .filter(|line| capture.postings.len() == 2 && line.currency_code == request.currency_code)
            .ok_or_else(|| AccountingError::Validation("Linked debit requires a single-amount capture in the same currency".into()))?;

        // The same capture lock orders refunds, chargebacks and storno.
        // Each committed linked journal contributes exactly one debit line.
        let row = tx.query_one_raw(statement(&tx,
            "SELECT CAST(COALESCE(SUM(p.amount_minor), 0) AS BIGINT) AS used
             FROM (
                 SELECT tenant_id,journal_id FROM accounting_refund_links WHERE tenant_id=$1 AND capture_journal_id=$2
                 UNION ALL
                 SELECT tenant_id,journal_id FROM accounting_chargeback_links WHERE tenant_id=$1 AND capture_journal_id=$2
             ) links JOIN accounting_journal_postings p
             ON p.tenant_id=links.tenant_id AND p.journal_id=links.journal_id AND p.direction='debit'",
            [tenant.into(), capture_id.into()],
        )).await?.ok_or_else(|| AccountingError::InvariantViolation("Linked debit total is missing".into()))?;
        let used: i64 = row.try_get_by("used")?;
        if request.amount_minor > debit.amount_minor - used {
            return Err(AccountingError::Conflict("The linked debit exceeds the remaining captured amount".into()));
        }

        let operation = request.kind.operation();
        let rule = load_rule(&tx, tenant, &request.document_type, operation).await?;
        let input = rule_input(request.document_type, request.debit_document_id, [PostingRuleAmount {
            amount_minor: request.amount_minor,
            currency_code: request.currency_code,
            party_id: debit.party_id,
            contract_id: debit.contract_id,
            item_id: debit.item_id,
            warehouse_id: debit.warehouse_id,
        }], &rule);
        write_journal(&tx, tenant, journal, input, None, Some(operation.into())).await?;
        let sql = match request.kind {
            Kind::Refund => "INSERT INTO accounting_refund_links (tenant_id, journal_id, capture_journal_id) VALUES ($1, $2, $3)",
            Kind::Chargeback => "INSERT INTO accounting_chargeback_links (tenant_id, journal_id, capture_journal_id) VALUES ($1, $2, $3)",
        };
        tx.execute_raw(statement(&tx, sql, [tenant.into(), journal.into(), capture_id.into()])).await?;
        tx.commit().await?;
        Ok(journal)
    }).await
}

pub(super) async fn has_debits(
    tx: &DatabaseTransaction,
    tenant: Uuid,
    journal: Uuid,
) -> AccountingResult<bool> {
    Ok(tx.query_one_raw(statement(tx,
        "SELECT journal_id FROM accounting_refund_links WHERE tenant_id = $1 AND capture_journal_id = $2
         UNION ALL
         SELECT journal_id FROM accounting_chargeback_links WHERE tenant_id = $1 AND capture_journal_id = $2
         LIMIT 1",
        [tenant.into(), journal.into()],
    )).await?.is_some())
}
