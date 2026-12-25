//! Framework-neutral exact inventory review and governed activation intent.
use rustok_api::module_marketplace::ArtifactInstallationInventoryItem;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

const MAX_BROWSER_REVISION: i64 = 9_007_199_254_740_991;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GovernedActivationCommand {
    pub installation_id: Uuid,
    pub expected_revision: i64,
    pub observation_seconds: i64,
    pub reason: String,
    pub idempotency_key: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GovernedActivationReceipt {
    pub operation_id: Uuid,
    pub checkpoint_revision: i64,
    pub installation_id: Uuid,
    pub installation_revision: i64,
    pub predecessor_installation_id: Option<Uuid>,
    pub predecessor_revision: Option<i64>,
    pub readiness_receipt_ids: Vec<Uuid>,
    pub resumed: bool,
}

fn positive_revision(value: &str) -> Option<i64> {
    if value.is_empty()
        || value.starts_with('0')
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    value.parse::<i64>().ok().filter(|value| *value > 0)
}

fn digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

pub fn valid_inventory(items: &[ArtifactInstallationInventoryItem]) -> bool {
    let mut identities = HashSet::new();
    items.len() <= 1000
        && items.iter().all(|item| {
            !item.installation_id.is_nil()
                && identities.insert(item.installation_id)
                && !item.slug.is_empty()
                && !item.version.is_empty()
                && digest(&item.manifest_digest)
                && digest(&item.payload_digest)
                && matches!(
                    item.status.as_str(),
                    "resolved"
                        | "verifying"
                        | "admitted"
                        | "installed"
                        | "active"
                        | "failed"
                        | "inactive"
                        | "rolled_back"
                )
                && matches!(
                    item.permission_registration.as_str(),
                    "not_required" | "pending" | "registered"
                )
                && positive_revision(&item.revision).is_some()
        })
}

pub fn activation_eligible(item: &ArtifactInstallationInventoryItem) -> bool {
    matches!(item.status.as_str(), "admitted" | "installed" | "inactive")
        && matches!(
            item.permission_registration.as_str(),
            "not_required" | "registered"
        )
        && positive_revision(&item.revision).is_some_and(|value| value < MAX_BROWSER_REVISION)
}

pub fn activation_input_valid(
    item: &ArtifactInstallationInventoryItem,
    reason: &str,
    seconds: &str,
) -> bool {
    activation_eligible(item)
        && !item.installation_id.is_nil()
        && !reason.trim().is_empty()
        && reason.trim().chars().count() <= 512
        && positive_revision(seconds).is_some_and(|value| value <= 604_800)
}

impl GovernedActivationCommand {
    pub fn freeze(
        item: &ArtifactInstallationInventoryItem,
        reason: &str,
        seconds: &str,
        key: Uuid,
    ) -> Option<Self> {
        if !activation_input_valid(item, reason, seconds) || key.is_nil() {
            return None;
        }
        Some(Self {
            installation_id: item.installation_id,
            expected_revision: positive_revision(&item.revision)?,
            observation_seconds: positive_revision(seconds)?,
            reason: reason.trim().to_string(),
            idempotency_key: key,
        })
    }

    pub fn validates(&self, receipt: &GovernedActivationReceipt) -> bool {
        receipt.installation_id == self.installation_id
            && !receipt.operation_id.is_nil()
            && receipt.checkpoint_revision > 0
            && self.expected_revision.checked_add(1) == Some(receipt.installation_revision)
            && match (
                receipt.predecessor_installation_id,
                receipt.predecessor_revision,
            ) {
                (None, None) => true,
                (Some(id), Some(revision)) => {
                    !id.is_nil() && id != self.installation_id && revision > 0
                }
                _ => false,
            }
            && receipt.readiness_receipt_ids.iter().all(|id| !id.is_nil())
            && (receipt.resumed || !receipt.readiness_receipt_ids.is_empty())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum InventoryActivationState {
    #[default]
    Idle,
    Review(ArtifactInstallationInventoryItem),
    Confirming(ArtifactInstallationInventoryItem, GovernedActivationCommand),
    Uncertain(
        ArtifactInstallationInventoryItem,
        GovernedActivationCommand,
        String,
    ),
    Receipt(ArtifactInstallationInventoryItem, GovernedActivationReceipt),
}

impl InventoryActivationState {
    pub fn selected(&self) -> Option<&ArtifactInstallationInventoryItem> {
        match self {
            Self::Idle => None,
            Self::Review(item)
            | Self::Confirming(item, _)
            | Self::Uncertain(item, _, _)
            | Self::Receipt(item, _) => Some(item),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item() -> ArtifactInstallationInventoryItem {
        ArtifactInstallationInventoryItem {
            installation_id: Uuid::new_v4(),
            slug: "demo".into(),
            version: "1.0.0".into(),
            manifest_digest: format!("sha256:{}", "a".repeat(64)),
            payload_digest: format!("sha256:{}", "b".repeat(64)),
            status: "admitted".into(),
            permission_registration: "registered".into(),
            revision: "1".into(),
        }
    }

    #[test]
    fn artifact_inventory_review_requires_exact_bounded_revision_reason_and_registration() {
        let mut row = item();
        assert!(valid_inventory(std::slice::from_ref(&row)));
        assert!(!valid_inventory(&[row.clone(), row.clone()]));
        let key = Uuid::new_v4();
        assert!(GovernedActivationCommand::freeze(&row, "", "300", key).is_none());
        assert!(GovernedActivationCommand::freeze(&row, "review", "604801", key).is_none());
        let command = GovernedActivationCommand::freeze(&row, " review ", "300", key).unwrap();
        assert_eq!(command.reason, "review");
        assert_eq!(command.idempotency_key, key);
        let receipt = GovernedActivationReceipt {
            operation_id: Uuid::new_v4(),
            checkpoint_revision: 2,
            installation_id: row.installation_id,
            installation_revision: 2,
            predecessor_installation_id: None,
            predecessor_revision: None,
            readiness_receipt_ids: vec![Uuid::new_v4()],
            resumed: false,
        };
        assert!(command.validates(&receipt));
        assert!(!command.validates(&GovernedActivationReceipt {
            installation_id: Uuid::new_v4(),
            ..receipt
        }));
        row.permission_registration = "pending".into();
        assert!(!activation_eligible(&row));
        row.permission_registration = "registered".into();
        row.revision = "9007199254740991".into();
        assert!(!activation_eligible(&row));
    }
}
