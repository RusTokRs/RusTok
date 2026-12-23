//! Transport-neutral Tax calculation contracts and response invariants.
#![deny(clippy::float_arithmetic)]
use async_trait::async_trait;
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TaxableAmount {
    pub line_item_id: Option<Uuid>,
    pub shipping_option_id: Option<Uuid>,
    pub item_tax_class: Option<String>,
    pub shipping_tax_class: Option<String>,
    pub description: Option<String>,
    pub amount: Decimal,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TaxCalculationInput {
    pub currency_code: String,
    pub channel_id: Option<Uuid>,
    pub customer_tax_exempt: bool,
    pub policy: TaxPolicySnapshot,
    pub taxable_amounts: Vec<TaxableAmount>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CalculatedTaxLine {
    pub line_item_id: Option<Uuid>,
    pub shipping_option_id: Option<Uuid>,
    pub description: Option<String>,
    pub provider_id: String,
    pub rate: Decimal,
    pub amount: Decimal,
    pub currency_code: String,
    pub metadata: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TaxCalculationResult {
    pub tax_total: Decimal,
    pub tax_included: bool,
    pub lines: Vec<CalculatedTaxLine>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TaxPolicySnapshot {
    pub provider_id: Option<String>,
    pub channel_provider_id: Option<String>,
    pub country_code: Option<String>,
    pub tax_rate: Decimal,
    pub tax_included: bool,
    pub country_rules: Vec<TaxPolicyCountryRule>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TaxPolicyCountryRule {
    pub country_code: String,
    pub tax_rate: Decimal,
    pub tax_included: bool,
}

/// Transport-neutral owner boundary for tax calculation.
#[async_trait]
pub trait TaxCalculationPort: Send + Sync {
    async fn calculate_tax(
        &self,
        context: PortContext,
        request: TaxCalculationInput,
    ) -> Result<TaxCalculationResult, PortError>;
}

/// Static request violation shared by the owner and independently selected consumers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaxRequestViolation {
    pub code: &'static str,
    pub detail: &'static str,
}
impl TaxRequestViolation {
    const fn new(code: &'static str, detail: &'static str) -> Self {
        Self { code, detail }
    }
    pub fn into_port_error(self) -> PortError {
        PortError::validation(self.code, "tax request is invalid")
    }
}

/// Admits the portable request without invoking a calculation provider.
pub fn validate_calculation_request(
    request: &TaxCalculationInput,
) -> Result<String, TaxRequestViolation> {
    let currency_code = normalize_currency_code(&request.currency_code).ok_or_else(|| {
        TaxRequestViolation::new(
            "tax.currency_code_invalid",
            "request currency_code is not a three-letter alphabetic code",
        )
    })?;
    if request.policy.tax_rate < Decimal::ZERO {
        return Err(TaxRequestViolation::new(
            "tax.negative_policy_rate",
            "tax policy rate is negative",
        ));
    }

    let mut country_codes = HashSet::new();
    for rule in &request.policy.country_rules {
        let country_code = rule.country_code.trim().to_ascii_uppercase();
        if country_code.len() != 2 || !country_code.chars().all(|ch| ch.is_ascii_alphabetic()) {
            return Err(TaxRequestViolation::new(
                "tax.country_code_invalid",
                "tax country rule contains an invalid country code",
            ));
        }
        if rule.tax_rate < Decimal::ZERO {
            return Err(TaxRequestViolation::new(
                "tax.negative_country_rate",
                "tax country rule rate is negative",
            ));
        }
        if !country_codes.insert(country_code.clone()) {
            return Err(TaxRequestViolation::new(
                "tax.duplicate_country_rule",
                "duplicate tax country rule",
            ));
        }
    }

    if request
        .taxable_amounts
        .iter()
        .any(|amount| amount.amount < Decimal::ZERO)
    {
        return Err(TaxRequestViolation::new(
            "tax.negative_taxable_amount",
            "taxable amount is negative",
        ));
    }

    Ok(currency_code)
}

/// Static contract violation shared by Tax's owner adapter and consuming modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaxResultViolation {
    pub code: &'static str,
    pub detail: &'static str,
}
impl TaxResultViolation {
    const fn new(code: &'static str, detail: &'static str) -> Self {
        Self { code, detail }
    }
    pub fn into_port_error(self) -> PortError {
        PortError::invariant_violation(self.code, "tax calculation result is invalid")
    }
}

/// Checks the transport-neutral result against the admitted currency, exemption
/// and taxable targets without running a tax calculation or contacting an owner.
pub fn validate_calculation_result(
    expected_currency: &str,
    customer_tax_exempt: bool,
    taxable_targets: &HashSet<(Option<Uuid>, Option<Uuid>)>,
    result: &TaxCalculationResult,
) -> Result<(), TaxResultViolation> {
    let expected_currency = normalize_currency_code(expected_currency).ok_or_else(|| {
        TaxResultViolation::new(
            "tax.currency_code_invalid",
            "tax request has an invalid expected currency",
        )
    })?;
    if result.tax_total < Decimal::ZERO {
        return Err(TaxResultViolation::new(
            "tax.negative_total",
            "tax provider returned a negative tax total",
        ));
    }
    if customer_tax_exempt && (result.tax_total != Decimal::ZERO || !result.lines.is_empty()) {
        return Err(TaxResultViolation::new(
            "tax.exempt_customer_charged",
            "tax provider returned charges for a tax-exempt customer",
        ));
    }

    let mut calculated_total = Decimal::ZERO;
    for line in &result.lines {
        validate_tax_line(&expected_currency, taxable_targets, line)?;
        calculated_total = calculated_total.checked_add(line.amount).ok_or_else(|| {
            TaxResultViolation::new(
                "tax.total_overflow",
                "tax provider line total overflowed Decimal",
            )
        })?;
    }

    if calculated_total != result.tax_total {
        return Err(TaxResultViolation::new(
            "tax.total_mismatch",
            "tax provider total does not match the calculated line total",
        ));
    }

    Ok(())
}

fn validate_tax_line(
    expected_currency: &str,
    taxable_targets: &HashSet<(Option<Uuid>, Option<Uuid>)>,
    line: &CalculatedTaxLine,
) -> Result<(), TaxResultViolation> {
    if line.provider_id.trim().is_empty() || line.provider_id.len() > 64 {
        return Err(TaxResultViolation::new(
            "tax.provider_id_invalid",
            "tax provider returned an invalid provider id",
        ));
    }
    if line.rate < Decimal::ZERO || line.amount < Decimal::ZERO {
        return Err(TaxResultViolation::new(
            "tax.negative_line",
            "tax provider returned a negative line rate or amount",
        ));
    }
    let line_currency = normalize_currency_code(&line.currency_code).ok_or_else(|| {
        TaxResultViolation::new(
            "tax.currency_code_invalid",
            "tax provider returned an invalid currency code",
        )
    })?;
    if line_currency != expected_currency {
        return Err(TaxResultViolation::new(
            "tax.currency_mismatch",
            "tax provider returned a currency that does not match the request currency",
        ));
    }
    if !taxable_targets.contains(&(line.line_item_id, line.shipping_option_id)) {
        return Err(TaxResultViolation::new(
            "tax.unknown_taxable_target",
            "tax provider returned an unknown taxable target",
        ));
    }
    Ok(())
}

pub fn normalize_currency_code(value: &str) -> Option<String> {
    let normalized = value.trim().to_ascii_uppercase();
    (normalized.len() == 3 && normalized.chars().all(|ch| ch.is_ascii_alphabetic()))
        .then_some(normalized)
}
