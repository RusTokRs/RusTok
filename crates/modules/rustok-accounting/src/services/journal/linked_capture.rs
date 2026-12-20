use sea_orm::DbBackend;

use super::*;

pub(super) async fn load(
    tx: &DatabaseTransaction,
    tenant: Uuid,
    actor: &str,
    document_type: &str,
    document_id: Uuid,
    posting_key: &str,
) -> AccountingResult<JournalTransactionResponse> {
    let row = tx.query_one_raw(statement(tx,
            "SELECT j.id FROM accounting_journal_receipts r JOIN accounting_journal_transactions j
             ON j.tenant_id = r.tenant_id AND j.id = r.journal_id
             WHERE r.tenant_id = $1 AND r.actor_kind = 'service' AND r.actor_id = $2
               AND r.operation = 'document' AND r.operation_key = $3 AND j.document_type = $4
               AND j.document_id = $5 AND j.document_operation_type = 'capture' AND j.reverses_id IS NULL",
            [tenant.into(), actor.into(), posting_key.into(),
             document_type.into(), document_id.into()],
        )).await?.ok_or_else(|| AccountingError::Conflict("The matching capture has not been posted".into()))?;
    let capture_id: Uuid = row.try_get_by("id")?;
    lock_original(tx, tenant, capture_id).await?;
    if tx.query_one_raw(statement(tx,
            "SELECT id FROM accounting_journal_transactions WHERE tenant_id = $1 AND reverses_id = $2",
            [tenant.into(), capture_id.into()],
        )).await?.is_some() {
            return Err(AccountingError::Conflict("The capture has already been reversed".into()));
        }
    load_journal(tx, tenant, capture_id).await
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
