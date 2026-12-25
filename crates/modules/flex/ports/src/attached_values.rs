//! Native attached-value storage proofs for owner-local shared values.
//! The provider owns localized persistence; callers own the donor aggregate,
//! schema and pure payload validation. No ORM, transaction implementation or
//! cross-process transaction claim belongs in this package.
use async_trait::async_trait;
use rustok_api::{PortError, RuntimeLocale, normalize_locale_tag};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};
use uuid::Uuid;

pub const MAX_ATTACHED_VALUES_BATCH: usize = 200;

use crate::FlexDonorId;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexAttachedValueScope {
    pub tenant_id: Uuid,
    pub donor: FlexDonorId,
    pub entity_id: Uuid,
}

impl FlexAttachedValueScope {
    pub fn validate(&self) -> Result<(), PortError> {
        if self.tenant_id.is_nil()
            || self.entity_id.is_nil()
            || !crate::valid_registered_donor(self.donor.entity_type())
        {
            return Err(PortError::validation(
                "flex.attached_scope_invalid",
                "Attached value scope requires exact tenant and entity identities",
            ));
        }
        Ok(())
    }
}

pub fn validate_exact_attached_locale(locale: &str) -> Result<(), PortError> {
    if !RuntimeLocale::new(locale).is_ok_and(|canonical| canonical.as_str() == locale) {
        return Err(PortError::validation(
            "flex.attached_locale_invalid",
            "Attached value locale must be canonical",
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexAttachedBatchScope {
    pub tenant_id: Uuid,
    pub donor: FlexDonorId,
    pub entity_ids: Vec<Uuid>,
}
impl FlexAttachedBatchScope {
    pub fn validate(&self) -> Result<(), PortError> {
        let mut seen = HashSet::new();
        if self.tenant_id.is_nil()
            || !crate::valid_registered_donor(self.donor.entity_type())
            || self.entity_ids.len() > MAX_ATTACHED_VALUES_BATCH
            || self
                .entity_ids
                .iter()
                .any(|id| id.is_nil() || !seen.insert(*id))
        {
            return Err(PortError::validation(
                "flex.attached_batch_invalid",
                "Attached value batch requires bounded unique scoped identities",
            ));
        }
        Ok(())
    }
}

pub type FlexAttachedLocalizedValuesByEntity = BTreeMap<Uuid, BTreeMap<String, Map<String, Value>>>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlexAttachedLocaleSnapshot {
    pub scope: FlexAttachedValueScope,
    pub locale: String,
    /// Missing rows are an empty exact locale, never permission to seed fallback.
    pub values: Map<String, Value>,
}
impl FlexAttachedLocaleSnapshot {
    pub fn verify_scope(
        &self,
        scope: &FlexAttachedValueScope,
        locale: &str,
    ) -> Result<(), PortError> {
        scope.validate()?;
        validate_exact_attached_locale(locale)?;
        if &self.scope != scope || self.locale != locale {
            return Err(invalid_proof());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlexAttachedBatchSnapshot {
    pub scope: FlexAttachedBatchScope,
    pub values: FlexAttachedLocalizedValuesByEntity,
}
impl FlexAttachedBatchSnapshot {
    pub fn verify_scope(&self, scope: &FlexAttachedBatchScope) -> Result<(), PortError> {
        scope.validate()?;
        let expected: HashSet<_> = scope.entity_ids.iter().copied().collect();
        if &self.scope != scope
            || self.values.iter().any(|(id, locales)| {
                !expected.contains(id)
                    || locales
                        .keys()
                        .any(|locale| normalize_locale_tag(locale).as_deref() != Some(locale))
            })
        {
            return Err(invalid_proof());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexAttachedWriteProof {
    pub scope: FlexAttachedValueScope,
    /// Some exact locale for replacement; None for complete donor cleanup.
    pub locale: Option<String>,
}
impl FlexAttachedWriteProof {
    pub fn verify_scope(
        &self,
        scope: &FlexAttachedValueScope,
        locale: Option<&str>,
    ) -> Result<(), PortError> {
        scope.validate()?;
        if let Some(locale) = locale {
            validate_exact_attached_locale(locale)?;
        }
        if &self.scope != scope || self.locale.as_deref() != locale {
            return Err(invalid_proof());
        }
        Ok(())
    }
}

fn invalid_proof() -> PortError {
    PortError::invariant_violation(
        "flex.attached_scope_mismatch",
        "Attached value proof belongs to a different scope",
    )
}

/// A selected owner reads only the caller's existing snapshot. The caller
/// supplies admitted donor identity; this contract does not authorize it.
#[async_trait]
pub trait FlexAttachedValuesReadPort<C: Sync>: Send + Sync {
    async fn read_exact_locale_on(
        &self,
        connection: &C,
        scope: &FlexAttachedValueScope,
        locale: &str,
    ) -> Result<FlexAttachedLocaleSnapshot, PortError>;
    async fn read_localized_batch_on(
        &self,
        connection: &C,
        scope: &FlexAttachedBatchScope,
    ) -> Result<FlexAttachedBatchSnapshot, PortError>;
}

/// Localized value replacement and cleanup inside the exact caller transaction.
/// Only the donor locks its aggregate, validates fields, and commits or rolls
/// back; the provider never starts or commits a replacement transaction.
#[async_trait]
pub trait FlexAttachedValuesTransactionPort<T: Sync>: FlexAttachedValuesReadPort<T> {
    async fn replace_exact_locale_in_tx(
        &self,
        txn: &T,
        scope: &FlexAttachedValueScope,
        locale: &str,
        values: &Map<String, Value>,
    ) -> Result<FlexAttachedWriteProof, PortError>;
    async fn delete_all_locales_in_tx(
        &self,
        txn: &T,
        scope: &FlexAttachedValueScope,
    ) -> Result<FlexAttachedWriteProof, PortError>;
}

pub type SharedFlexAttachedValuesReadPort<C> = Arc<dyn FlexAttachedValuesReadPort<C>>;
pub type SharedFlexAttachedValuesTransactionPort<T> = Arc<dyn FlexAttachedValuesTransactionPort<T>>;

/// Consumer-side proof verification is centralized so no caller can confuse an
/// empty exact locale with a foreign response or read-time fallback.
pub async fn read_verified_exact_locale<C: Sync, P: FlexAttachedValuesReadPort<C> + ?Sized>(
    port: &P,
    connection: &C,
    scope: &FlexAttachedValueScope,
    locale: &str,
) -> Result<Map<String, Value>, PortError> {
    scope.validate()?;
    validate_exact_attached_locale(locale)?;
    let snapshot = port.read_exact_locale_on(connection, scope, locale).await?;
    snapshot.verify_scope(scope, locale)?;
    Ok(snapshot.values)
}

pub async fn read_verified_localized_batch<C: Sync, P: FlexAttachedValuesReadPort<C> + ?Sized>(
    port: &P,
    connection: &C,
    scope: &FlexAttachedBatchScope,
) -> Result<FlexAttachedLocalizedValuesByEntity, PortError> {
    scope.validate()?;
    let snapshot = port.read_localized_batch_on(connection, scope).await?;
    snapshot.verify_scope(scope)?;
    Ok(snapshot.values)
}

pub async fn replace_verified_exact_locale<
    T: Sync,
    P: FlexAttachedValuesTransactionPort<T> + ?Sized,
>(
    port: &P,
    txn: &T,
    scope: &FlexAttachedValueScope,
    locale: &str,
    values: &Value,
) -> Result<(), PortError> {
    scope.validate()?;
    validate_exact_attached_locale(locale)?;
    let fields = values.as_object().ok_or_else(|| {
        PortError::invariant_violation(
            "flex.attached_payload_invalid",
            "Prepared localized values are not an object",
        )
    })?;
    port.replace_exact_locale_in_tx(txn, scope, locale, fields)
        .await?
        .verify_scope(scope, Some(locale))?;
    let actual = read_verified_exact_locale(port, txn, scope, locale).await?;
    if !map_equivalent(fields, &actual) {
        return Err(PortError::invariant_violation(
            "flex.attached_write_readback_mismatch",
            "Attached values differ from the prepared replacement",
        ));
    }
    Ok(())
}

/// JSONB may normalize an integral float. Never round distinct large integers
/// into equality; compare all other values recursively.
fn map_equivalent(left: &Map<String, Value>, right: &Map<String, Value>) -> bool {
    left.len() == right.len()
        && left.iter().all(|(key, value)| {
            right
                .get(key)
                .is_some_and(|other| value_equivalent(value, other))
        })
}

fn value_equivalent(left: &Value, right: &Value) -> bool {
    if left == right {
        return true;
    }
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => map_equivalent(a, b),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| value_equivalent(a, b))
        }
        (Value::Number(a), Value::Number(b)) if a.is_f64() != b.is_f64() => {
            const MAX_EXACT_INTEGER: f64 = 9_007_199_254_740_991.0;
            a.as_f64().zip(b.as_f64()).is_some_and(|(a, b)| {
                // Readback requires exact numerical equality, not a tolerance.
                // Partial ordering preserves equality for signed zero.
                a.partial_cmp(&b) == Some(std::cmp::Ordering::Equal) && a.abs() <= MAX_EXACT_INTEGER
            })
        }
        _ => false,
    }
}

pub async fn delete_verified_all_locales<
    T: Sync,
    P: FlexAttachedValuesTransactionPort<T> + ?Sized,
>(
    port: &P,
    txn: &T,
    scope: &FlexAttachedValueScope,
) -> Result<(), PortError> {
    scope.validate()?;
    port.delete_all_locales_in_tx(txn, scope)
        .await?
        .verify_scope(scope, None)?;
    let batch = FlexAttachedBatchScope {
        tenant_id: scope.tenant_id,
        donor: scope.donor.clone(),
        entity_ids: vec![scope.entity_id],
    };
    let actual = read_verified_localized_batch(port, txn, &batch).await?;
    if actual
        .values()
        .any(|locales| locales.values().any(|values| !values.is_empty()))
    {
        return Err(PortError::invariant_violation(
            "flex.attached_delete_readback_mismatch",
            "Attached values remain after complete cleanup",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readback_compares_nested_values_without_rounding_large_integers() {
        use serde_json::json;
        assert!(value_equivalent(
            &json!({"nested":[1.0, 2]}),
            &json!({"nested":[1, 2.0]})
        ));
        assert!(!value_equivalent(
            &json!({"nested":[1, 2]}),
            &json!({"nested":[1, 3]})
        ));
        assert!(value_equivalent(&json!(0), &json!(-0.0)));
        assert!(!value_equivalent(&json!(1), &json!(1.0000000000000002)));
        assert!(!value_equivalent(
            &json!(9007199254740993_u64),
            &json!(9007199254740992.0)
        ));
        assert!(!value_equivalent(
            &json!(9007199254740993_u64),
            &json!(9007199254740992_u64)
        ));
    }
    #[test]
    fn exact_scope_and_locale_proofs_reject_corruption() {
        let tenant_id = Uuid::new_v4();
        let entity_id = Uuid::new_v4();
        let scope = FlexAttachedValueScope {
            tenant_id,
            donor: FlexDonorId("order".into()),
            entity_id,
        };
        let exact = FlexAttachedLocaleSnapshot {
            scope: scope.clone(),
            locale: "en".into(),
            values: Map::new(),
        };
        assert!(exact.verify_scope(&scope, "en").is_ok());
        assert!(exact.verify_scope(&scope, "fr").is_err());
        assert!(exact.verify_scope(&scope, "EN").is_err());
        let other = FlexAttachedValueScope {
            donor: FlexDonorId("topic".into()),
            ..scope.clone()
        };
        assert!(exact.verify_scope(&other, "en").is_err());
        let foreign = FlexAttachedValueScope {
            tenant_id: Uuid::new_v4(),
            ..scope.clone()
        };
        assert!(exact.verify_scope(&foreign, "en").is_err());
        let batch_scope = FlexAttachedBatchScope {
            tenant_id,
            donor: scope.donor.clone(),
            entity_ids: vec![entity_id],
        };
        let mut batch = FlexAttachedBatchSnapshot {
            scope: batch_scope.clone(),
            values: BTreeMap::new(),
        };
        assert!(batch.verify_scope(&batch_scope).is_ok());
        batch.values.insert(Uuid::new_v4(), BTreeMap::new());
        assert!(batch.verify_scope(&batch_scope).is_err());
        batch.values.clear();
        batch
            .values
            .insert(entity_id, BTreeMap::from([("EN".into(), Map::new())]));
        assert!(batch.verify_scope(&batch_scope).is_err());
        let duplicate = FlexAttachedBatchScope {
            entity_ids: vec![entity_id, entity_id],
            ..batch_scope.clone()
        };
        assert!(duplicate.validate().is_err());
        let oversized = FlexAttachedBatchScope {
            entity_ids: (0..MAX_ATTACHED_VALUES_BATCH + 1)
                .map(|_| Uuid::new_v4())
                .collect(),
            ..batch_scope
        };
        assert!(oversized.validate().is_err());
        let proof = FlexAttachedWriteProof {
            scope: scope.clone(),
            locale: Some("en".into()),
        };
        assert!(proof.verify_scope(&scope, Some("en")).is_ok());
        assert!(proof.verify_scope(&scope, None).is_err());
        assert!(proof.verify_scope(&foreign, Some("en")).is_err());
        let nil = FlexAttachedValueScope {
            entity_id: Uuid::nil(),
            ..scope
        };
        assert!(nil.validate().is_err());
    }
}

#[cfg(test)]
mod runtime_locale_tests {
    use super::validate_exact_attached_locale;
    #[test]
    fn runtime_locales_allow_new_script_region_but_not_unknown_provenance() {
        assert!(validate_exact_attached_locale("sr-Latn-RS").is_ok());
        assert!(validate_exact_attached_locale("ga-IE").is_ok());
        assert!(validate_exact_attached_locale("und").is_err());
        assert!(validate_exact_attached_locale("sr_latn_rs").is_err());
    }
}
