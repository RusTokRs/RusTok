use rustok_accounting_ports::{
    SETTLEMENT_MARKETPLACE_FEE_RULE, SETTLEMENT_NET_RULE, SETTLEMENT_PROVIDER_FEE_RULE,
};

use super::*;

pub(super) const OPERATION: &str = "linked_settlement";

pub(super) fn reserved(operation: &str) -> bool {
    matches!(
        operation,
        OPERATION
            | SETTLEMENT_NET_RULE
            | SETTLEMENT_PROVIDER_FEE_RULE
            | SETTLEMENT_MARKETPLACE_FEE_RULE
    )
}

pub(super) async fn post(
    service: &AccountingJournalService,
    context: PortContext,
    mut request: LinkedSettlementRequest,
    initiated_by: Option<Uuid>,
) -> Result<Uuid, PortError> {
    let tenant = admit(&context, true)?;
    request.document_type = request.document_type.trim().to_owned();
    if context.actor.kind != PortActorKind::Service
        || initiated_by.is_some_and(|id| id.is_nil())
        || request.document_type.is_empty()
        || request.document_type.len() > 64
        || request.capture_document_id.is_nil()
        || request.capture_posting_key.trim().is_empty()
        || request.capture_posting_key.len() > 128
        || request.gross_minor <= 0
        || request.net_minor < 0
        || request.provider_fee_minor < 0
        || request.marketplace_fee_minor < 0
        || request
            .net_minor
            .checked_add(request.provider_fee_minor)
            .and_then(|partial| partial.checked_add(request.marketplace_fee_minor))
            != Some(request.gross_minor)
    {
        return Err(PortError::validation(
            "accounting.invalid_linked_settlement",
            "Invalid settlement identity, service actor or amount breakdown",
        ));
    }
    request.currency_code = currency(&request.currency_code)?;
    let digest = request_digest(&(OPERATION, &request))?;
    with_deadline(&context, async {
        let tx = service.db.begin().await?;
        let journal = match claim(&tx, &context, tenant, "document", digest, initiated_by).await? {
            JournalClaim::Replay(result) => {
                if result.settles_transaction_id.is_none() {
                    return Err(AccountingError::InvariantViolation("Settlement receipt has no capture".into()));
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
        if has_settlement(&tx, tenant, capture.id).await? {
            return Err(AccountingError::Conflict("The capture already has a settlement".into()));
        }
        let debit = capture.postings.iter().find(|line| line.direction == PostingDirection::Debit)
            .filter(|line| capture.postings.len() == 2 && line.currency_code == request.currency_code
                && line.amount_minor == request.gross_minor)
            .ok_or_else(|| AccountingError::Validation("Settlement must match the full single-amount capture in the same currency".into()))?;
        let mut lines = Vec::with_capacity(4);
        for (operation, amount) in [
            (SETTLEMENT_NET_RULE, request.net_minor),
            (SETTLEMENT_PROVIDER_FEE_RULE, request.provider_fee_minor),
            (SETTLEMENT_MARKETPLACE_FEE_RULE, request.marketplace_fee_minor),
        ] {
            if amount == 0 {
                continue;
            }
            let rule = load_rule(&tx, tenant, &request.document_type, operation).await?;
            if rule.credit_account_code != debit.account_code {
                return Err(AccountingError::Validation("Settlement rules must credit the original capture clearing account".into()));
            }
            lines.push(line(debit, rule.debit_account_code, PostingDirection::Debit, amount, rule.description_template));
        }
        lines.push(line(debit, debit.account_code.clone(), PostingDirection::Credit, request.gross_minor, None));
        let input = PostJournalTransactionInput {
            transaction_number: None,
            document_type: request.document_type,
            document_id: Some(request.capture_document_id),
            description: None,
            posted_at: Some(Utc::now().max(capture.posted_at)),
            lines,
        };
        write_journal(&tx, tenant, journal, input, None, Some(OPERATION.into())).await?;
        tx.execute_raw(statement(&tx,
            "INSERT INTO accounting_settlement_links (tenant_id, journal_id, capture_journal_id) VALUES ($1, $2, $3)",
            [tenant.into(), journal.into(), capture.id.into()],
        )).await?;
        tx.commit().await?;
        Ok(journal)
    }).await
}

fn line(
    source: &JournalPostingResponse,
    account_code: String,
    direction: PostingDirection,
    amount_minor: i64,
    description: Option<String>,
) -> JournalPostingItem {
    JournalPostingItem {
        account_code,
        direction,
        amount_minor,
        currency_code: source.currency_code.clone(),
        party_id: source.party_id,
        contract_id: source.contract_id,
        item_id: source.item_id,
        warehouse_id: source.warehouse_id,
        description,
    }
}

pub(super) async fn has_settlement(
    tx: &DatabaseTransaction,
    tenant: Uuid,
    journal: Uuid,
) -> AccountingResult<bool> {
    Ok(tx.query_one_raw(statement(tx,
        "SELECT journal_id FROM accounting_settlement_links WHERE tenant_id = $1 AND capture_journal_id = $2",
        [tenant.into(), journal.into()],
    )).await?.is_some())
}
