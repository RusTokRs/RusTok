use crate::entities::payment_collection;
use crate::error::PaymentResult;
pub use rustok_payment_ports::{
    CheckoutAdmissionDecision, CheckoutAdmissionLinkState, CheckoutAdmissionRefusal,
    CheckoutExecutionAdmissionPort, CheckoutExecutionAdmissionRecord, ProviderExecutionAdmission,
    ProviderExecutionEffect, ReadCheckoutExecutionAdmissionRequest,
    checkout_operation_id_from_metadata, decide_checkout_admission_claim,
    refusal_metric_operation_label, validate_checkout_execution_admission_record,
};
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter};
use uuid::Uuid;

/// Resolves the checkout operation a payment collection belongs to.
pub async fn resolve_checkout_operation_id<C>(
    db: &C,
    tenant_id: Uuid,
    payment_collection_id: Uuid,
) -> PaymentResult<Option<Uuid>>
where
    C: ConnectionTrait,
{
    let collection = payment_collection::Entity::find_by_id(payment_collection_id)
        .filter(payment_collection::Column::TenantId.eq(tenant_id))
        .one(db)
        .await?;
    let Some(collection) = collection else {
        return Ok(None);
    };
    Ok(checkout_operation_id_from_metadata(&collection.metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(
        admission: ProviderExecutionAdmission,
        admission_epoch: i64,
    ) -> CheckoutAdmissionLinkState {
        CheckoutAdmissionLinkState::Resolved(CheckoutExecutionAdmissionRecord {
            tenant_id: Uuid::new_v4(),
            checkout_operation_id: Uuid::new_v4(),
            admission,
            admission_epoch,
        })
    }

    #[test]
    fn admission_level_vocabulary_matches_the_event_contract() {
        for level in [
            ProviderExecutionAdmission::Open,
            ProviderExecutionAdmission::Settling,
            ProviderExecutionAdmission::Closed,
        ] {
            assert_eq!(
                ProviderExecutionAdmission::parse(level.as_str()),
                Some(level)
            );
        }
        assert_eq!(ProviderExecutionAdmission::parse("frozen"), None);
    }

    #[test]
    fn effects_split_extending_from_unwinding_operations() {
        assert_eq!(
            ProviderExecutionEffect::for_operation("authorize"),
            Some(ProviderExecutionEffect::Extending)
        );
        assert_eq!(
            ProviderExecutionEffect::for_operation("capture"),
            Some(ProviderExecutionEffect::Extending)
        );
        assert_eq!(
            ProviderExecutionEffect::for_operation("cancel"),
            Some(ProviderExecutionEffect::Unwinding)
        );
        assert_eq!(
            ProviderExecutionEffect::for_operation("refund"),
            Some(ProviderExecutionEffect::Unwinding)
        );
        assert_eq!(ProviderExecutionEffect::for_operation("chargeback"), None);
    }

    #[test]
    fn unlinked_collections_are_not_fenced() {
        for effect in [
            Some(ProviderExecutionEffect::Extending),
            Some(ProviderExecutionEffect::Unwinding),
            None,
        ] {
            assert_eq!(
                decide_checkout_admission_claim(CheckoutAdmissionLinkState::Unlinked, effect, 0),
                CheckoutAdmissionDecision::Unfenced
            );
        }
    }

    #[test]
    fn extending_claims_are_fenced_by_level_and_generation() {
        assert_eq!(
            decide_checkout_admission_claim(
                record(ProviderExecutionAdmission::Open, 7),
                Some(ProviderExecutionEffect::Extending),
                7
            ),
            CheckoutAdmissionDecision::Admitted {
                epoch: 7,
                adopt_unobserved_epoch: false
            }
        );
        assert_eq!(
            decide_checkout_admission_claim(
                record(ProviderExecutionAdmission::Open, 7),
                Some(ProviderExecutionEffect::Extending),
                0
            ),
            CheckoutAdmissionDecision::Admitted {
                epoch: 7,
                adopt_unobserved_epoch: true
            }
        );
        assert_eq!(
            decide_checkout_admission_claim(
                record(ProviderExecutionAdmission::Open, 7),
                Some(ProviderExecutionEffect::Extending),
                6
            ),
            CheckoutAdmissionDecision::Refused(CheckoutAdmissionRefusal::EpochMismatch)
        );

        for (admission, refusal) in [
            (
                ProviderExecutionAdmission::Settling,
                CheckoutAdmissionRefusal::Settling,
            ),
            (
                ProviderExecutionAdmission::Closed,
                CheckoutAdmissionRefusal::Closed,
            ),
        ] {
            assert_eq!(
                decide_checkout_admission_claim(
                    record(admission, 7),
                    Some(ProviderExecutionEffect::Extending),
                    7
                ),
                CheckoutAdmissionDecision::Refused(refusal)
            );
        }
    }

    #[test]
    fn unwinding_effects_stay_admitted_while_the_checkout_settles() {
        for link in [
            record(ProviderExecutionAdmission::Settling, 3),
            record(ProviderExecutionAdmission::Closed, 4),
            CheckoutAdmissionLinkState::Unavailable,
            CheckoutAdmissionLinkState::Unlinked,
        ] {
            assert_eq!(
                decide_checkout_admission_claim(link, Some(ProviderExecutionEffect::Unwinding), 3),
                CheckoutAdmissionDecision::Unfenced
            );
        }
    }

    #[test]
    fn unreadable_admission_and_unknown_effects_fail_closed() {
        assert_eq!(
            decide_checkout_admission_claim(
                CheckoutAdmissionLinkState::Unavailable,
                Some(ProviderExecutionEffect::Extending),
                1
            ),
            CheckoutAdmissionDecision::Refused(CheckoutAdmissionRefusal::Unavailable)
        );
        assert_eq!(
            decide_checkout_admission_claim(CheckoutAdmissionLinkState::Unavailable, None, 1),
            CheckoutAdmissionDecision::Refused(CheckoutAdmissionRefusal::EffectUnknown)
        );
        assert_eq!(
            decide_checkout_admission_claim(record(ProviderExecutionAdmission::Open, 1), None, 1),
            CheckoutAdmissionDecision::Refused(CheckoutAdmissionRefusal::EffectUnknown)
        );
    }

    #[test]
    fn refusal_vocabulary_is_bounded() {
        for refusal in CheckoutAdmissionRefusal::ALL {
            assert!(refusal.as_str().starts_with("checkout_admission_"));
            assert!(
                refusal
                    .error_code()
                    .starts_with("payment.checkout_admission_")
            );
            assert_eq!(
                CheckoutAdmissionRefusal::parse(refusal.as_str()),
                Some(refusal)
            );
        }
        // The refusal codes the database `CHECK` and the metric label use are the
        // same five strings, in the same order.
        assert_eq!(
            CheckoutAdmissionRefusal::ALL.map(CheckoutAdmissionRefusal::as_str),
            [
                "checkout_admission_settling",
                "checkout_admission_closed",
                "checkout_admission_unavailable",
                "checkout_admission_epoch_mismatch",
                "checkout_admission_effect_unknown",
            ]
        );
    }

    #[test]
    fn checkout_link_is_read_from_the_collection_metadata() {
        let operation_id = Uuid::new_v4();
        assert_eq!(
            checkout_operation_id_from_metadata(&serde_json::json!({
                "checkout": { "operation_id": operation_id.to_string() }
            })),
            Some(operation_id)
        );
        assert_eq!(
            checkout_operation_id_from_metadata(&serde_json::json!({
                "checkout": { "operation_id": "not-a-uuid" }
            })),
            None
        );
        assert_eq!(
            checkout_operation_id_from_metadata(&serde_json::json!({})),
            None
        );
    }
}
