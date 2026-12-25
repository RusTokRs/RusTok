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

use crate::journal_dto::{
    JournalPostingItem, JournalPostingResponse, JournalTransactionResponse,
    PostJournalTransactionInput,
};
use std::collections::HashSet;
use uuid::Uuid;

fn invalid_evidence() -> PortError {
    PortError::invariant_violation(
        "accounting.journal_evidence_unverified",
        "Selected Accounting journal evidence could not be verified",
    )
}

fn posting_matches(input: &JournalPostingItem, posted: &JournalPostingResponse) -> bool {
    input.account_code.trim() == posted.account_code
        && input.direction == posted.direction
        && input.amount_minor == posted.amount_minor
        && normalize_journal_currency(&input.currency_code)
            .ok()
            .as_deref()
            == Some(posted.currency_code.as_str())
        && input.party_id == posted.party_id
        && input.contract_id == posted.contract_id
        && input.item_id == posted.item_id
        && input.warehouse_id == posted.warehouse_id
        && input.description.as_deref().map(str::trim) == posted.description.as_deref()
}

fn validate_response_scope(
    tenant: Uuid,
    response: &JournalTransactionResponse,
) -> Result<(), PortError> {
    if tenant.is_nil()
        || response.tenant_id != tenant
        || response.id.is_nil()
        || response.transaction_number.trim().is_empty()
        || response.is_storno != response.reverses_transaction_id.is_some()
        || response
            .reverses_transaction_id
            .is_some_and(|id| id.is_nil() || id == response.id)
        || response.refunds_transaction_id.is_some()
        || response.chargeback_of_transaction_id.is_some()
        || response.settles_transaction_id.is_some()
    {
        return Err(invalid_evidence());
    }
    let mut ids = HashSet::new();
    let mut numbers = HashSet::new();
    let count = response.postings.len();
    for posting in &response.postings {
        if posting.id.is_nil()
            || !ids.insert(posting.id)
            || posting.line_number < 1
            || posting.line_number as usize > count
            || !numbers.insert(posting.line_number)
        {
            return Err(invalid_evidence());
        }
    }
    validate_transaction_balance(response.postings.iter().map(|line| {
        (
            line.currency_code.as_str(),
            line.direction,
            line.amount_minor,
        )
    }))
    .map_err(|_| invalid_evidence())
}

/// Ordinary raw journal response must reconcile exactly to the requested immutable
/// line numbers and dimensions, not just its aggregate double-entry balance.
pub fn verify_raw_journal_response(
    tenant: Uuid,
    input: &PostJournalTransactionInput,
    response: &JournalTransactionResponse,
) -> Result<(), PortError> {
    input.validate()?;
    validate_response_scope(tenant, response)?;
    if response.is_storno
        || response.document_type != input.document_type.trim()
        || response.document_id != input.document_id
        || response.description.as_deref() != input.description.as_deref().map(str::trim)
        || input
            .transaction_number
            .as_ref()
            .is_some_and(|n| n.trim() != response.transaction_number)
        || input
            .posted_at
            .is_some_and(|time| time.timestamp_micros() != response.posted_at.timestamp_micros())
        || response.postings.len() != input.lines.len()
    {
        return Err(invalid_evidence());
    }
    for line in &response.postings {
        if !posting_matches(&input.lines[(line.line_number - 1) as usize], line) {
            return Err(invalid_evidence());
        }
    }
    Ok(())
}

fn reversed_line(original: &JournalPostingResponse) -> JournalPostingItem {
    JournalPostingItem {
        account_code: original.account_code.clone(),
        direction: original.direction.reverse(),
        amount_minor: original.amount_minor,
        currency_code: original.currency_code.clone(),
        party_id: original.party_id,
        contract_id: original.contract_id,
        item_id: original.item_id,
        warehouse_id: original.warehouse_id,
        description: original.description.clone(),
    }
}

/// Refuse partial or substituted corrections before invoking an owner-wide storno.
/// The original is immutable, and the owner still decides admission/concurrency.
pub fn verify_full_storno_request(
    tenant: Uuid,
    original: &JournalTransactionResponse,
    expected: &[JournalPostingItem],
) -> Result<(), PortError> {
    validate_response_scope(tenant, original)?;
    if original.is_storno || expected.len() != original.postings.len() {
        return Err(invalid_evidence());
    }
    let mut matched = HashSet::new();
    for actual in &original.postings {
        let found = expected
            .iter()
            .enumerate()
            .find(|(index, wanted)| {
                if matched.contains(index) {
                    return false;
                }
                let reversed = reversed_line(actual);
                **wanted == reversed
            })
            .map(|(index, _)| index)
            .ok_or_else(invalid_evidence)?;
        matched.insert(found);
    }
    Ok(())
}

/// Full storno must point to the actual original journal and invert all original
/// postings without changing economic facts or subconto dimensions.
pub fn verify_full_storno_response(
    tenant: Uuid,
    original: &JournalTransactionResponse,
    response: &JournalTransactionResponse,
) -> Result<(), PortError> {
    validate_response_scope(tenant, original)?;
    validate_response_scope(tenant, response)?;
    if original.is_storno
        || original.id == response.id
        || !response.is_storno
        || response.reverses_transaction_id != Some(original.id)
        || response.document_type != original.document_type
        || response.document_id != original.document_id
        || response.postings.len() != original.postings.len()
    {
        return Err(invalid_evidence());
    }
    if response.posted_at < original.posted_at {
        return Err(invalid_evidence());
    }
    let original_ids = original
        .postings
        .iter()
        .map(|line| line.id)
        .collect::<HashSet<_>>();
    for before in &original.postings {
        let after = response
            .postings
            .iter()
            .find(|line| line.line_number == before.line_number)
            .ok_or_else(invalid_evidence)?;
        if original_ids.contains(&after.id) || !posting_matches(&reversed_line(before), after) {
            return Err(invalid_evidence());
        }
    }
    Ok(())
}

#[cfg(test)]
mod evidence_tests {
    use super::*;
    use chrono::Utc;

    fn input() -> PostJournalTransactionInput {
        let line = |direction, party_id| JournalPostingItem {
            account_code: "76.05".into(),
            direction,
            amount_minor: 100,
            currency_code: "USD".into(),
            party_id,
            contract_id: None,
            item_id: Some(Uuid::new_v4()),
            warehouse_id: None,
            description: Some("marketplace".into()),
        };
        PostJournalTransactionInput {
            transaction_number: Some("MP-test".into()),
            document_type: "commission_assessment_batch".into(),
            document_id: Some(Uuid::new_v4()),
            description: Some("test".into()),
            posted_at: Some(Utc::now()),
            lines: vec![
                line(PostingDirection::Debit, None),
                line(PostingDirection::Credit, Some(Uuid::new_v4())),
            ],
        }
    }

    fn response(tenant: Uuid, input: &PostJournalTransactionInput) -> JournalTransactionResponse {
        JournalTransactionResponse {
            id: Uuid::new_v4(),
            tenant_id: tenant,
            transaction_number: input.transaction_number.clone().unwrap(),
            document_type: input.document_type.clone(),
            document_id: input.document_id,
            description: input.description.clone(),
            posted_at: input.posted_at.unwrap(),
            initiated_by_user_id: None,
            is_storno: false,
            reverses_transaction_id: None,
            refunds_transaction_id: None,
            chargeback_of_transaction_id: None,
            settles_transaction_id: None,
            postings: input
                .lines
                .iter()
                .enumerate()
                .map(|(index, line)| JournalPostingResponse {
                    id: Uuid::new_v4(),
                    line_number: (index + 1) as i32,
                    account_code: line.account_code.clone(),
                    direction: line.direction,
                    amount_minor: line.amount_minor,
                    currency_code: line.currency_code.clone(),
                    party_id: line.party_id,
                    contract_id: line.contract_id,
                    item_id: line.item_id,
                    warehouse_id: line.warehouse_id,
                    description: line.description.clone(),
                })
                .collect(),
        }
    }

    #[test]
    fn exact_raw_response_rejects_balanced_substitution_and_partial_storno() {
        let tenant = Uuid::new_v4();
        let request = input();
        let good = response(tenant, &request);
        verify_raw_journal_response(tenant, &request, &good).unwrap();
        let mut different_party = good.clone();
        different_party.postings[1].party_id = Some(Uuid::new_v4());
        let mut different_amount = good.clone();
        for line in &mut different_amount.postings {
            line.amount_minor = 90;
        }
        let mut duplicate = good.clone();
        duplicate.postings[1].id = duplicate.postings[0].id;
        for bad in [different_party, different_amount, duplicate] {
            assert!(verify_raw_journal_response(tenant, &request, &bad).is_err());
        }
        let expected = good.postings.iter().map(reversed_line).collect::<Vec<_>>();
        verify_full_storno_request(tenant, &good, &expected).unwrap();
        let mut partial = expected.clone();
        for line in &mut partial {
            line.amount_minor = 50;
        }
        assert!(verify_full_storno_request(tenant, &good, &partial).is_err());
        let mut reversed = response(
            tenant,
            &PostJournalTransactionInput {
                lines: expected,
                ..request
            },
        );
        reversed.is_storno = true;
        reversed.reverses_transaction_id = Some(good.id);
        verify_full_storno_response(tenant, &good, &reversed).unwrap();
        let mut reused = reversed.clone();
        reused.postings[0].id = good.postings[1].id;
        assert!(verify_full_storno_response(tenant, &good, &reused).is_err());
        reversed.reverses_transaction_id = Some(Uuid::new_v4());
        assert!(verify_full_storno_response(tenant, &good, &reversed).is_err());
    }
}
