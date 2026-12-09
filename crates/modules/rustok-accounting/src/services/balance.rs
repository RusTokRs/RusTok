use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use sea_orm::{ConnectionTrait, Value};
use uuid::Uuid;

use crate::{
    AccountingBalanceReadPort, AccountingError, AccountingResult, TrialBalanceLine,
    TrialBalanceQuery, TrialBalanceResponse,
};

use super::{
    journal::{AccountingJournalService, admit, currency, load_accounts, with_deadline},
    storage::{account_type_from_row, statement},
};

const MAX_TRIAL_BALANCE_LINES: usize = 1_000;

#[async_trait]
impl AccountingBalanceReadPort for AccountingJournalService {
    async fn read_trial_balance(
        &self,
        context: PortContext,
        mut query: TrialBalanceQuery,
    ) -> Result<TrialBalanceResponse, PortError> {
        let tenant_id = admit(&context, false)?;
        query.currency_code = query.currency_code.as_deref().map(currency).transpose()?;
        query.validate()?;
        with_deadline(&context, async {
            let lines = turnover_lines(&self.db, tenant_id, &query, None).await?;
            let first_currency = lines.first().map(|line| line.currency_code.as_str());
            if lines
                .iter()
                .any(|line| Some(line.currency_code.as_str()) != first_currency)
            {
                return Err(AccountingError::Validation(
                    "Select a currency to read trial balance across a multi-currency ledger".into(),
                ));
            }
            let mut debit = 0_i64;
            let mut credit = 0_i64;
            for line in &lines {
                debit = debit
                    .checked_add(line.debit_turnover_minor)
                    .ok_or_else(overflow)?;
                credit = credit
                    .checked_add(line.credit_turnover_minor)
                    .ok_or_else(overflow)?;
            }
            Ok(TrialBalanceResponse {
                lines,
                total_debit_minor: debit,
                total_credit_minor: credit,
            })
        })
        .await
    }

    async fn read_account_balance(
        &self,
        context: PortContext,
        account_code: &str,
        currency_code: &str,
    ) -> Result<i64, PortError> {
        let tenant_id = admit(&context, false)?;
        let currency_code = currency(currency_code)?;
        let account_code = account_code.trim().to_owned();
        if account_code.is_empty() || account_code.len() > crate::domain::MAX_ACCOUNT_CODE_LEN {
            return Err(PortError::validation(
                "accounting.invalid_account_code",
                "Invalid account code",
            ));
        }
        with_deadline(&context, async {
            let accounts = load_accounts(&self.db, tenant_id, [&account_code]).await?;
            let account = accounts
                .get(&account_code)
                .ok_or_else(|| AccountingError::AccountNotFound(account_code.clone()))?;
            if account
                .currency_code
                .as_deref()
                .is_some_and(|code| code != currency_code)
            {
                return Err(AccountingError::Validation(
                    "Currency does not match the account".into(),
                ));
            }
            let query = TrialBalanceQuery {
                currency_code: Some(currency_code),
                party_id: None,
                warehouse_id: None,
            };
            let lines = turnover_lines(&self.db, tenant_id, &query, Some(&account_code)).await?;
            Ok(lines
                .into_iter()
                .next()
                .map_or(0, |line| line.closing_balance_minor))
        })
        .await
    }
}

async fn turnover_lines(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    query: &TrialBalanceQuery,
    account_code: Option<&str>,
) -> AccountingResult<Vec<TrialBalanceLine>> {
    let mut sql = "SELECT a.code, a.name, a.account_type, p.currency_code,
            CAST(SUM(CASE WHEN p.direction = 'debit' THEN p.amount_minor ELSE 0 END) AS BIGINT) AS debit_turnover,
            CAST(SUM(CASE WHEN p.direction = 'credit' THEN p.amount_minor ELSE 0 END) AS BIGINT) AS credit_turnover
         FROM accounting_journal_postings p
         JOIN accounting_accounts a ON a.tenant_id = p.tenant_id AND a.code = p.account_code
         WHERE p.tenant_id = $1".to_owned();
    let mut values: Vec<Value> = vec![tenant_id.into()];
    for (column, value) in [
        ("p.account_code", account_code.map(Value::from)),
        (
            "p.currency_code",
            query.currency_code.as_deref().map(Value::from),
        ),
        ("p.party_id", query.party_id.map(Value::from)),
        ("p.warehouse_id", query.warehouse_id.map(Value::from)),
    ] {
        if let Some(value) = value {
            values.push(value);
            sql.push_str(&format!(" AND {column} = ${}", values.len()));
        }
    }
    sql.push_str(&format!(
        " GROUP BY a.code, a.name, a.account_type, p.currency_code
          ORDER BY a.code, p.currency_code LIMIT {}",
        MAX_TRIAL_BALANCE_LINES + 1,
    ));

    let rows = db.query_all_raw(statement(db, &sql, values)).await?;
    if rows.len() > MAX_TRIAL_BALANCE_LINES {
        return Err(AccountingError::Validation(
            "Trial balance contains too many rows; narrow the filters".into(),
        ));
    }
    rows.into_iter()
        .map(|row| {
            let mut line = TrialBalanceLine {
                account_code: row.try_get_by("code")?,
                account_name: row.try_get_by("name")?,
                account_type: account_type_from_row(&row)?,
                currency_code: row.try_get_by("currency_code")?,
                opening_balance_minor: 0,
                debit_turnover_minor: row.try_get_by("debit_turnover")?,
                credit_turnover_minor: row.try_get_by("credit_turnover")?,
                closing_balance_minor: 0,
            };
            line.closing_balance_minor = line.calculate_closing_balance()?;
            Ok(line)
        })
        .collect()
}

fn overflow() -> AccountingError {
    AccountingError::InvariantViolation("Trial balance totals exceed the minor-unit range".into())
}
