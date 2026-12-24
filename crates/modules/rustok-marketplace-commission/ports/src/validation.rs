//! Validate selected financial observations without recomputing the owner's rule.
use crate::{
    AssessMarketplaceOrderCommissionsResponse, MarketplaceCommissionAssessmentResponse,
    MarketplaceCommissionAssessmentStatus,
};
use rustok_api::PortError;
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommissionAssessmentBatchTotals {
    pub currency_code: String,
    pub allocation_total_amount: i64,
    pub commission_total_amount: i64,
    pub seller_proceeds_total_amount: i64,
}

fn invalid() -> PortError {
    PortError::invariant_violation(
        "marketplace_commission.assessment_batch_unverified",
        "Selected commission assessment identity or economics could not be verified",
    )
}

/// Exact tenant/order, one assessment per allocation and order line, active
/// status, valid rule revision and checked minor-unit totals.
pub fn validate_commission_assessment_batch(
    tenant_id: Uuid,
    order_id: Uuid,
    assessments: &[MarketplaceCommissionAssessmentResponse],
) -> Result<CommissionAssessmentBatchTotals, PortError> {
    if tenant_id.is_nil() || order_id.is_nil() || assessments.is_empty() {
        return Err(invalid());
    }
    let currency_code = assessments[0].currency_code.trim().to_ascii_uppercase();
    if currency_code.len() != 3 || !currency_code.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Err(invalid());
    }
    let mut assessment_ids = HashSet::with_capacity(assessments.len());
    let mut allocation_ids = HashSet::with_capacity(assessments.len());
    let mut line_ids = HashSet::with_capacity(assessments.len());
    let mut totals = CommissionAssessmentBatchTotals {
        currency_code,
        allocation_total_amount: 0,
        commission_total_amount: 0,
        seller_proceeds_total_amount: 0,
    };
    for row in assessments {
        if row.tenant_id != tenant_id
            || row.order_id != order_id
            || [
                row.id,
                row.allocation_id,
                row.order_line_item_id,
                row.seller_id,
                row.listing_id,
                row.rule_id,
                row.rule_key,
            ]
            .iter()
            .any(Uuid::is_nil)
            || !assessment_ids.insert(row.id)
            || !allocation_ids.insert(row.allocation_id)
            || !line_ids.insert(row.order_line_item_id)
            || row.status != MarketplaceCommissionAssessmentStatus::Assessed
            || row.rule_version <= 0
            || !(0..=10_000).contains(&row.rate_bps)
            || row.fixed_amount < 0
            || row.currency_code.trim().to_ascii_uppercase() != totals.currency_code
            || row.allocation_total_amount < 0
            || row.commission_amount < 0
            || row.seller_proceeds_amount < 0
            || row
                .commission_amount
                .checked_add(row.seller_proceeds_amount)
                != Some(row.allocation_total_amount)
        {
            return Err(invalid());
        }
        totals.allocation_total_amount = totals
            .allocation_total_amount
            .checked_add(row.allocation_total_amount)
            .ok_or_else(invalid)?;
        totals.commission_total_amount = totals
            .commission_total_amount
            .checked_add(row.commission_amount)
            .ok_or_else(invalid)?;
        totals.seller_proceeds_total_amount = totals
            .seller_proceeds_total_amount
            .checked_add(row.seller_proceeds_amount)
            .ok_or_else(invalid)?;
    }
    Ok(totals)
}

pub fn validate_commission_assessment_response(
    tenant_id: Uuid,
    order_id: Uuid,
    response: &AssessMarketplaceOrderCommissionsResponse,
) -> Result<CommissionAssessmentBatchTotals, PortError> {
    if response.order_id != order_id {
        return Err(invalid());
    }
    let totals = validate_commission_assessment_batch(tenant_id, order_id, &response.assessments)?;
    if response.commission_total_amount != totals.commission_total_amount
        || response.seller_proceeds_total_amount != totals.seller_proceeds_total_amount
    {
        return Err(invalid());
    }
    Ok(totals)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn assessment() -> MarketplaceCommissionAssessmentResponse {
        let now = Utc::now().fixed_offset();
        MarketplaceCommissionAssessmentResponse {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            allocation_id: Uuid::new_v4(),
            order_id: Uuid::new_v4(),
            order_line_item_id: Uuid::new_v4(),
            seller_id: Uuid::new_v4(),
            listing_id: Uuid::new_v4(),
            rule_id: Uuid::new_v4(),
            rule_key: Uuid::new_v4(),
            rule_version: 1,
            currency_code: "USD".into(),
            allocation_total_amount: 1_000,
            rate_bps: 1_000,
            fixed_amount: 0,
            commission_amount: 100,
            seller_proceeds_amount: 900,
            status: MarketplaceCommissionAssessmentStatus::Assessed,
            metadata: serde_json::json!({}),
            assessed_at: now,
            created_at: now,
        }
    }

    #[test]
    fn exact_scope_unique_identities_and_checked_totals() {
        let row = assessment();
        let tenant = row.tenant_id;
        let order = row.order_id;
        let valid = AssessMarketplaceOrderCommissionsResponse {
            order_id: order,
            assessments: vec![row.clone()],
            commission_total_amount: 100,
            seller_proceeds_total_amount: 900,
        };
        assert_eq!(
            validate_commission_assessment_response(tenant, order, &valid)
                .unwrap()
                .allocation_total_amount,
            1_000
        );
        for wrong in [
            MarketplaceCommissionAssessmentResponse {
                tenant_id: Uuid::new_v4(),
                ..row.clone()
            },
            MarketplaceCommissionAssessmentResponse {
                order_id: Uuid::new_v4(),
                ..row.clone()
            },
            MarketplaceCommissionAssessmentResponse {
                seller_id: Uuid::nil(),
                ..row.clone()
            },
            MarketplaceCommissionAssessmentResponse {
                rule_version: 0,
                ..row.clone()
            },
            MarketplaceCommissionAssessmentResponse {
                rate_bps: 10_001,
                ..row.clone()
            },
            MarketplaceCommissionAssessmentResponse {
                commission_amount: 101,
                ..row.clone()
            },
            MarketplaceCommissionAssessmentResponse {
                status: MarketplaceCommissionAssessmentStatus::Reversed,
                ..row.clone()
            },
        ] {
            assert!(validate_commission_assessment_batch(tenant, order, &[wrong]).is_err());
        }
        let duplicate_line = MarketplaceCommissionAssessmentResponse {
            id: Uuid::new_v4(),
            allocation_id: Uuid::new_v4(),
            ..row.clone()
        };
        assert!(
            validate_commission_assessment_batch(tenant, order, &[row.clone(), duplicate_line])
                .is_err()
        );
        assert!(
            validate_commission_assessment_batch(tenant, order, &[row.clone(), row.clone()])
                .is_err()
        );
        let mismatched = AssessMarketplaceOrderCommissionsResponse {
            commission_total_amount: 90,
            seller_proceeds_total_amount: 910,
            ..valid.clone()
        };
        assert!(validate_commission_assessment_response(tenant, order, &mismatched).is_err());
        let huge = MarketplaceCommissionAssessmentResponse {
            allocation_total_amount: i64::MAX,
            commission_amount: 0,
            seller_proceeds_amount: i64::MAX,
            ..row.clone()
        };
        let huge_other = MarketplaceCommissionAssessmentResponse {
            id: Uuid::new_v4(),
            allocation_id: Uuid::new_v4(),
            order_line_item_id: Uuid::new_v4(),
            ..huge.clone()
        };
        assert!(validate_commission_assessment_batch(tenant, order, &[huge, huge_other]).is_err());
        let foreign_currency = MarketplaceCommissionAssessmentResponse {
            id: Uuid::new_v4(),
            allocation_id: Uuid::new_v4(),
            order_line_item_id: Uuid::new_v4(),
            currency_code: "EUR".into(),
            ..row.clone()
        };
        assert!(
            validate_commission_assessment_batch(tenant, order, &[row, foreign_currency]).is_err()
        );
    }
}
