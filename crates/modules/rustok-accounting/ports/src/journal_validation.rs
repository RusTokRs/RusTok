use rustok_api::PortError;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PostingDirection {
    Debit,
    Credit,
}

impl PostingDirection {
    #[inline]
    pub fn is_debit(&self) -> bool {
        matches!(self, Self::Debit)
    }

    #[inline]
    pub fn is_credit(&self) -> bool {
        matches!(self, Self::Credit)
    }

    /// Reverses the posting direction (Debit -> Credit, Credit -> Debit).
    /// Used for storno and balance reversals.
    #[inline]
    pub fn reverse(&self) -> Self {
        match self {
            Self::Debit => Self::Credit,
            Self::Credit => Self::Debit,
        }
    }
}

pub const MAX_TRANSACTION_LINES: usize = 1000;

/// Validates that within a single journal transaction:
/// 1. The transaction contains at least two postings (at least one debit and one credit).
/// 2. For every currency involved, total debits equal total credits.
/// 3. All posting amounts are strictly positive integers in currency minor units.
/// 4. Currency codes use canonical platform normalization.
/// 5. The total line count does not exceed MAX_TRANSACTION_LINES.
pub fn validate_transaction_balance<'a, I>(lines: I) -> JournalValidationResult<()>
where
    I: IntoIterator<Item = (&'a str, PostingDirection, i64)>,
{
    use std::collections::BTreeMap;

    let mut line_count: usize = 0;
    // currency -> (debit_sum, credit_sum)
    let mut sums: BTreeMap<String, (i64, i64)> = BTreeMap::new();

    for (currency, direction, amount) in lines {
        let currency = normalize_journal_currency(currency)?;
        if amount <= 0 {
            return Err(JournalValidationError::Validation(
                "Posting amount must be strictly positive".into(),
            ));
        }
        line_count += 1;
        if line_count > MAX_TRANSACTION_LINES {
            return Err(JournalValidationError::Validation(format!(
                "Journal transaction lines exceed maximum allowed of {MAX_TRANSACTION_LINES}"
            )));
        }
        let entry = sums.entry(currency).or_insert((0, 0));
        match direction {
            PostingDirection::Debit => {
                entry.0 = entry.0.checked_add(amount).ok_or_else(|| {
                    JournalValidationError::InvariantViolation("Debit sum overflow".into())
                })?;
            }
            PostingDirection::Credit => {
                entry.1 = entry.1.checked_add(amount).ok_or_else(|| {
                    JournalValidationError::InvariantViolation("Credit sum overflow".into())
                })?;
            }
        }
    }

    if line_count < 2 {
        return Err(JournalValidationError::Validation(
            "Journal transaction must contain at least two postings (at least one debit and one credit)".to_string(),
        ));
    }
    for (currency, (debits, credits)) in sums {
        if debits != credits {
            return Err(JournalValidationError::UnbalancedTransaction {
                debit_total_minor: debits,
                credit_total_minor: credits,
                currency_code: currency,
            });
        }
    }

    Ok(())
}

/// Storage-independent journal validation failures (no database error variant).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum JournalValidationError {
    #[error("Accounting invariant violation: {0}")]
    InvariantViolation(String),
    #[error(
        "Unbalanced journal transaction: total debits ({debit_total_minor}) != total credits ({credit_total_minor}) in currency {currency_code}"
    )]
    UnbalancedTransaction {
        debit_total_minor: i64,
        credit_total_minor: i64,
        currency_code: String,
    },
    #[error("Invalid currency code: {0}")]
    InvalidCurrency(String),
    #[error("Validation error: {0}")]
    Validation(String),
}
pub type JournalValidationResult<T> = Result<T, JournalValidationError>;

impl From<JournalValidationError> for PortError {
    fn from(error: JournalValidationError) -> Self {
        match error {
            JournalValidationError::InvariantViolation(_) => Self::invariant_violation(
                "accounting.invariant",
                "Accounting operation failed an integrity check",
            ),
            _ => Self::validation("accounting.invalid_input", error.to_string()),
        }
    }
}
pub const MAX_ACCOUNT_CODE_LEN: usize = 64;
pub const MIN_CURRENCY_CODE_LEN: usize = 3;
pub const MAX_CURRENCY_CODE_LEN: usize = 10;

/// The same trim + uppercase + three ASCII letters grammar used by the platform money owner.
pub fn normalize_journal_currency(value: &str) -> JournalValidationResult<String> {
    let normalized = value.trim().to_ascii_uppercase();
    if normalized.len() != 3 || !normalized.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(JournalValidationError::InvalidCurrency(
            "Expected a three-letter currency code".into(),
        ));
    }
    Ok(normalized)
}
