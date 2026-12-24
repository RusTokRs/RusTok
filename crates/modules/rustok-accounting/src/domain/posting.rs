use crate::error::{AccountingError, AccountingResult};
pub use rustok_accounting_ports::{MAX_TRANSACTION_LINES, PostingDirection};

/// Native compatibility wrapper; validation itself is shared with portable consumers.
pub fn validate_transaction_balance<'a, I>(lines: I) -> AccountingResult<()>
where
    I: IntoIterator<Item = (&'a str, PostingDirection, i64)>,
{
    rustok_accounting_ports::validate_transaction_balance(lines).map_err(AccountingError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_journal_currency_grammar_matches_platform_money() {
        for code in [
            "USD", " eur ", "JPY", "RUB", "", "US", "USDD", "US1", "€UR", " U S ",
        ] {
            assert_eq!(
                rustok_accounting_ports::normalize_journal_currency(code).ok(),
                rustok_core::money::normalize_currency_code(code).ok(),
                "currency {code:?}",
            );
        }
    }

    #[test]
    fn test_posting_direction_helpers() {
        assert!(PostingDirection::Debit.is_debit());
        assert!(!PostingDirection::Debit.is_credit());
        assert_eq!(PostingDirection::Debit.reverse(), PostingDirection::Credit);

        assert!(PostingDirection::Credit.is_credit());
        assert!(!PostingDirection::Credit.is_debit());
        assert_eq!(PostingDirection::Credit.reverse(), PostingDirection::Debit);
    }

    #[test]
    fn test_balanced_transaction() {
        let lines = vec![
            ("RUB", PostingDirection::Debit, 10_000),
            ("RUB", PostingDirection::Credit, 10_000),
        ];
        assert!(validate_transaction_balance(lines).is_ok());
    }

    #[test]
    fn test_compound_balanced_transaction() {
        // 1 debit of 100, 2 credits of 60 and 40
        let lines = vec![
            ("RUB", PostingDirection::Debit, 100),
            ("RUB", PostingDirection::Credit, 60),
            ("RUB", PostingDirection::Credit, 40),
        ];
        assert!(validate_transaction_balance(lines).is_ok());
    }

    #[test]
    fn test_unbalanced_transaction_rejected() {
        let lines = vec![
            ("RUB", PostingDirection::Debit, 10_000),
            ("RUB", PostingDirection::Credit, 9_000),
        ];
        assert!(validate_transaction_balance(lines).is_err());
    }

    #[test]
    fn test_empty_transaction_rejected() {
        let lines: Vec<(&str, PostingDirection, i64)> = vec![];
        let err = validate_transaction_balance(lines).unwrap_err();
        assert!(matches!(err, AccountingError::Validation(_)));
    }

    #[test]
    fn test_single_posting_transaction_rejected() {
        let lines = vec![("RUB", PostingDirection::Debit, 10_000)];
        let err = validate_transaction_balance(lines).unwrap_err();
        assert!(matches!(err, AccountingError::Validation(_)));
    }

    #[test]
    fn test_non_positive_amounts_rejected() {
        let zero_lines = vec![
            ("RUB", PostingDirection::Debit, 0),
            ("RUB", PostingDirection::Credit, 0),
        ];
        assert!(validate_transaction_balance(zero_lines).is_err());

        let neg_lines = vec![
            ("RUB", PostingDirection::Debit, -100),
            ("RUB", PostingDirection::Credit, -100),
        ];
        assert!(validate_transaction_balance(neg_lines).is_err());
    }

    #[test]
    fn test_blank_currency_code_rejected() {
        let lines = vec![
            ("   ", PostingDirection::Debit, 100),
            ("   ", PostingDirection::Credit, 100),
        ];
        let err = validate_transaction_balance(lines).unwrap_err();
        assert!(matches!(err, AccountingError::InvalidCurrency(_)));
    }

    #[test]
    fn test_multi_currency_balanced() {
        let lines = vec![
            ("RUB", PostingDirection::Debit, 10_000),
            ("RUB", PostingDirection::Credit, 10_000),
            ("USD", PostingDirection::Debit, 5_000),
            ("USD", PostingDirection::Credit, 5_000),
        ];
        assert!(validate_transaction_balance(lines).is_ok());
    }

    #[test]
    fn test_multi_currency_with_one_unbalanced_rejected() {
        let lines = vec![
            ("RUB", PostingDirection::Debit, 10_000),
            ("RUB", PostingDirection::Credit, 10_000),
            ("USD", PostingDirection::Debit, 5_000),
            ("USD", PostingDirection::Credit, 4_999),
        ];
        let err = validate_transaction_balance(lines).unwrap_err();
        match err {
            AccountingError::UnbalancedTransaction {
                debit_total_minor,
                credit_total_minor,
                currency_code,
            } => {
                assert_eq!(currency_code, "USD");
                assert_eq!(debit_total_minor, 5000);
                assert_eq!(credit_total_minor, 4999);
            }
            other => panic!("Expected UnbalancedTransaction, got {other:?}"),
        }
    }

    #[test]
    fn test_overflow_protection() {
        let lines = vec![
            ("RUB", PostingDirection::Debit, i64::MAX),
            ("RUB", PostingDirection::Debit, 1),
            ("RUB", PostingDirection::Credit, 10),
        ];
        let err = validate_transaction_balance(lines).unwrap_err();
        assert!(matches!(err, AccountingError::InvariantViolation(_)));
    }
}
