use sea_orm::{ConnectionTrait, DbBackend, QueryResult, Statement, Value};

use crate::{
    AccountType, AccountingError, AccountingResult, JournalPostingResponse,
    JournalTransactionResponse, PostingDirection,
};

pub(super) fn statement(
    connection: &impl ConnectionTrait,
    sql: &str,
    values: impl IntoIterator<Item = Value>,
) -> Statement {
    let backend = connection.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => sql.replace('$', "?"),
        _ => sql.to_owned(),
    };
    Statement::from_sql_and_values(backend, sql, values)
}

pub(super) fn direction_name(direction: PostingDirection) -> &'static str {
    match direction {
        PostingDirection::Debit => "debit",
        PostingDirection::Credit => "credit",
    }
}

pub(super) fn account_type_name(account_type: AccountType) -> &'static str {
    match account_type {
        AccountType::Asset => "asset",
        AccountType::Liability => "liability",
        AccountType::Equity => "equity",
        AccountType::Revenue => "revenue",
        AccountType::Expense => "expense",
    }
}

pub(super) fn account_type_from_row(row: &QueryResult) -> AccountingResult<AccountType> {
    match row.try_get_by::<String, _>("account_type")?.as_str() {
        "asset" => Ok(AccountType::Asset),
        "liability" => Ok(AccountType::Liability),
        "equity" => Ok(AccountType::Equity),
        "revenue" => Ok(AccountType::Revenue),
        "expense" => Ok(AccountType::Expense),
        _ => Err(AccountingError::InvariantViolation(
            "Unknown account type".into(),
        )),
    }
}

pub(super) fn posting_from_row(row: QueryResult) -> AccountingResult<JournalPostingResponse> {
    let direction = match row.try_get_by::<String, _>("direction")?.as_str() {
        "debit" => PostingDirection::Debit,
        "credit" => PostingDirection::Credit,
        _ => {
            return Err(AccountingError::InvariantViolation(
                "Unknown posting direction".into(),
            ));
        }
    };
    Ok(JournalPostingResponse {
        id: row.try_get_by("id")?,
        line_number: row.try_get_by("line_number")?,
        account_code: row.try_get_by("account_code")?,
        direction,
        amount_minor: row.try_get_by("amount_minor")?,
        currency_code: row.try_get_by("currency_code")?,
        party_id: row.try_get_by("party_id")?,
        contract_id: row.try_get_by("contract_id")?,
        item_id: row.try_get_by("item_id")?,
        warehouse_id: row.try_get_by("warehouse_id")?,
        description: row.try_get_by("description")?,
    })
}

pub(super) fn journal_from_row(
    row: QueryResult,
    postings: Vec<JournalPostingResponse>,
) -> AccountingResult<JournalTransactionResponse> {
    Ok(JournalTransactionResponse {
        id: row.try_get_by("id")?,
        tenant_id: row.try_get_by("tenant_id")?,
        transaction_number: row.try_get_by("transaction_number")?,
        document_type: row.try_get_by("document_type")?,
        document_id: row.try_get_by("document_id")?,
        description: row.try_get_by("description")?,
        posted_at: row.try_get_by("posted_at")?,
        initiated_by_user_id: journal_initiator(&row)?,
        is_storno: row
            .try_get_by::<Option<uuid::Uuid>, _>("reverses_id")?
            .is_some(),
        reverses_transaction_id: row.try_get_by("reverses_id")?,
        refunds_transaction_id: row.try_get_by("capture_journal_id")?,
        chargeback_of_transaction_id: row.try_get_by("chargeback_capture_id")?,
        settles_transaction_id: row.try_get_by("settlement_capture_id")?,
        postings,
    })
}

pub(super) fn journal_initiator(row: &QueryResult) -> AccountingResult<Option<uuid::Uuid>> {
    let initiated_by: Option<uuid::Uuid> = row.try_get_by("initiated_by_user_id")?;
    if initiated_by.is_some() {
        return Ok(initiated_by);
    }
    if row
        .try_get_by::<Option<String>, _>("actor_kind")?
        .as_deref()
        == Some("user")
    {
        let actor_id: String = row.try_get_by("actor_id")?;
        return Ok(uuid::Uuid::parse_str(&actor_id)
            .ok()
            .filter(|id| !id.is_nil()));
    }
    Ok(None)
}
