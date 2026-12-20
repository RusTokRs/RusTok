use rustok_accounting_ports::PostingRuleAmount;

use super::*;

pub(super) async fn post(
    service: &AccountingJournalService,
    context: PortContext,
    mut request: LinkedRefundRequest,
    initiated_by: Option<Uuid>,
) -> Result<Uuid, PortError> {
    let tenant = admit(&context, true)?;
    request.document_type = request.document_type.trim().to_owned();
    if context.actor.kind != PortActorKind::Service
        || initiated_by.is_some_and(|id| id.is_nil())
        || request.document_type.is_empty()
        || request.document_type.len() > 64
        || request.capture_document_id.is_nil()
        || request.refund_document_id.is_nil()
        || request.capture_document_id == request.refund_document_id
        || request.capture_posting_key.trim().is_empty()
        || request.capture_posting_key.len() > 128
        || request.amount_minor <= 0
    {
        return Err(PortError::validation(
            "accounting.invalid_linked_refund",
            "Invalid refund identity, service actor or amount",
        ));
    }
    request.currency_code = currency(&request.currency_code)?;
    let digest = request_digest(&(LINKED_REFUND_OPERATION, &request))?;
    with_deadline(&context, async {
        let tx = service.db.begin().await?;
        let journal = match claim(&tx, &context, tenant, "document", digest, initiated_by).await? {
            JournalClaim::Replay(result) => {
                if result.refunds_transaction_id.is_none() {
                    return Err(AccountingError::InvariantViolation("Linked refund receipt has no capture".into()));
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
            .ok_or_else(|| AccountingError::Validation("Refund requires a single-amount capture in the same currency".into()))?;

        // The capture lock serializes this check with all sibling refunds and
        // full storno. Each linked refund contributes exactly one debit amount.
        let row = tx.query_one_raw(statement(&tx,
            "SELECT CAST(COALESCE(SUM(p.amount_minor), 0) AS BIGINT) AS refunded
             FROM accounting_refund_links f JOIN accounting_journal_postings p
             ON p.tenant_id = f.tenant_id AND p.journal_id = f.journal_id AND p.direction = 'debit'
             WHERE f.tenant_id = $1 AND f.capture_journal_id = $2",
            [tenant.into(), capture_id.into()],
        )).await?.ok_or_else(|| AccountingError::InvariantViolation("Refund total is missing".into()))?;
        let refunded: i64 = row.try_get_by("refunded")?;
        if request.amount_minor > debit.amount_minor - refunded {
            return Err(AccountingError::Conflict("The refund exceeds the remaining captured amount".into()));
        }

        let rule = load_rule(&tx, tenant, &request.document_type, LINKED_REFUND_OPERATION).await?;
        let input = rule_input(request.document_type, request.refund_document_id, [PostingRuleAmount {
            amount_minor: request.amount_minor,
            currency_code: request.currency_code,
            party_id: debit.party_id,
            contract_id: debit.contract_id,
            item_id: debit.item_id,
            warehouse_id: debit.warehouse_id,
        }], &rule);
        write_journal(&tx, tenant, journal, input, None, Some(LINKED_REFUND_OPERATION.into())).await?;
        tx.execute_raw(statement(&tx,
            "INSERT INTO accounting_refund_links (tenant_id, journal_id, capture_journal_id) VALUES ($1, $2, $3)",
            [tenant.into(), journal.into(), capture_id.into()],
        )).await?;
        tx.commit().await?;
        Ok(journal)
    }).await
}

pub(super) async fn has_refunds(
    tx: &DatabaseTransaction,
    tenant: Uuid,
    journal: Uuid,
) -> AccountingResult<bool> {
    Ok(tx.query_one_raw(statement(tx,
        "SELECT journal_id FROM accounting_refund_links WHERE tenant_id = $1 AND capture_journal_id = $2 LIMIT 1",
        [tenant.into(), journal.into()],
    )).await?.is_some())
}
