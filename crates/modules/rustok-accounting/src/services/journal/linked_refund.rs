use rustok_accounting_ports::PostingRuleAmount;
use sea_orm::DbBackend;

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
        let row = tx.query_one_raw(statement(&tx,
            "SELECT j.id FROM accounting_journal_receipts r JOIN accounting_journal_transactions j
             ON j.tenant_id = r.tenant_id AND j.id = r.journal_id
             WHERE r.tenant_id = $1 AND r.actor_kind = 'service' AND r.actor_id = $2
               AND r.operation = 'document' AND r.operation_key = $3 AND j.document_type = $4
               AND j.document_id = $5 AND j.document_operation_type = 'capture' AND j.reverses_id IS NULL",
            [tenant.into(), context.actor.id.as_str().into(), request.capture_posting_key.into(),
             request.document_type.as_str().into(), request.capture_document_id.into()],
        )).await?.ok_or_else(|| AccountingError::Conflict("The matching capture has not been posted".into()))?;
        let capture_id: Uuid = row.try_get_by("id")?;
        lock_original(&tx, tenant, capture_id).await?;
        if tx.query_one_raw(statement(&tx,
            "SELECT id FROM accounting_journal_transactions WHERE tenant_id = $1 AND reverses_id = $2",
            [tenant.into(), capture_id.into()],
        )).await?.is_some() {
            return Err(AccountingError::Conflict("The capture has already been reversed".into()));
        }
        let capture = load_journal(&tx, tenant, capture_id).await?;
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

/// After claiming a receipt, SQLite already holds the writer lock. In
/// PostgreSQL lock the immutable original without changing journal history.
pub(super) async fn lock_original(
    tx: &DatabaseTransaction,
    tenant: Uuid,
    journal: Uuid,
) -> AccountingResult<()> {
    let sql = match tx.get_database_backend() {
        DbBackend::Postgres => {
            "SELECT id FROM accounting_journal_transactions WHERE tenant_id = $1 AND id = $2 FOR NO KEY UPDATE"
        }
        _ => "SELECT id FROM accounting_journal_transactions WHERE tenant_id = $1 AND id = $2",
    };
    tx.query_one_raw(statement(tx, sql, [tenant.into(), journal.into()]))
        .await?
        .ok_or(AccountingError::TransactionNotFound(journal))?;
    Ok(())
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
