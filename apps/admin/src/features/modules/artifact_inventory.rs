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
                && (item.scope_kind == "tenant"
                    || (item.scope_kind == "platform"
                        && item.status == "active"
                        && item.previous_installation_id.is_none()
                        && item.rollback_prohibited
                        && item.tenant_intent.is_some()))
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
                && positive_revision(&item.capability_grant_revision).is_some()
                && item
                    .previous_installation_id
                    .is_none_or(|id| !id.is_nil() && id != item.installation_id)
                && item.tenant_intent.as_ref().is_none_or(|intent| {
                    positive_revision(&intent.expected_revision).is_some()
                        && if intent.revision == "0" {
                            intent.enabled && intent.expected_revision == "1"
                        } else {
                            positive_revision(&intent.revision).is_some()
                                && intent.revision == intent.expected_revision
                        }
                })
        })
}

pub fn activation_eligible(item: &ArtifactInstallationInventoryItem) -> bool {
    item.scope_kind == "tenant"
        && matches!(item.status.as_str(), "admitted" | "installed" | "inactive")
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InventoryAction {
    Activate,
    Enable,
    Disable,
    Deactivate,
    Uninstall,
    Rollback,
}

impl InventoryAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Activate => "modules.inventory.review",
            Self::Enable => "modules.inventory.enable",
            Self::Disable => "modules.inventory.disable",
            Self::Deactivate => "modules.inventory.deactivate",
            Self::Uninstall => "modules.inventory.uninstall",
            Self::Rollback => "modules.inventory.rollback",
        }
    }
}

fn safe_revision(value: &str) -> bool {
    positive_revision(value).is_some_and(|revision| revision < MAX_BROWSER_REVISION)
}

pub fn rollback_target<'a>(
    item: &ArtifactInstallationInventoryItem,
    rows: &'a [ArtifactInstallationInventoryItem],
) -> Option<&'a ArtifactInstallationInventoryItem> {
    if item.scope_kind != "tenant"
        || item.status != "active"
        || item.rollback_prohibited
        || !safe_revision(&item.revision)
    {
        return None;
    }
    let target_id = item.previous_installation_id?;
    rows.iter().find(|target| {
        target.installation_id == target_id
            && target.scope_kind == "tenant"
            && target.slug == item.slug
            && matches!(
                target.status.as_str(),
                "admitted" | "installed" | "inactive" | "rolled_back"
            )
            && matches!(
                target.permission_registration.as_str(),
                "registered" | "not_required"
            )
            && safe_revision(&target.capability_grant_revision)
            && safe_revision(&target.revision)
    })
}

pub fn inventory_actions(
    item: &ArtifactInstallationInventoryItem,
    rows: &[ArtifactInstallationInventoryItem],
) -> Vec<InventoryAction> {
    let mut actions = Vec::new();
    if activation_eligible(item) {
        actions.push(InventoryAction::Activate);
    }
    if let Some(intent) = &item.tenant_intent
        && safe_revision(&intent.expected_revision)
    {
        actions.push(if intent.enabled {
            InventoryAction::Disable
        } else {
            InventoryAction::Enable
        });
    }
    if item.scope_kind == "tenant" && safe_revision(&item.revision) {
        if item.status == "active" {
            actions.push(InventoryAction::Deactivate);
        }
        if item.status == "inactive"
            && !rows.iter().any(|other| {
                other.status == "active"
                    && other.previous_installation_id == Some(item.installation_id)
            })
        {
            actions.push(InventoryAction::Uninstall);
        }
        if rollback_target(item, rows).is_some() {
            actions.push(InventoryAction::Rollback);
        }
    }
    actions
}

pub fn inventory_input_valid(
    item: &ArtifactInstallationInventoryItem,
    rows: &[ArtifactInstallationInventoryItem],
    action: InventoryAction,
    reason: &str,
    seconds: &str,
) -> bool {
    inventory_actions(item, rows).contains(&action)
        && !item.installation_id.is_nil()
        && !reason.trim().is_empty()
        && reason.trim().chars().count() <= 512
        && (action != InventoryAction::Activate || activation_input_valid(item, reason, seconds))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InventoryCommand {
    pub action: InventoryAction,
    pub installation_id: Uuid,
    pub expected_revision: i64,
    pub reason: String,
    pub idempotency_key: Uuid,
    pub observation_seconds: Option<i64>,
    pub rollback_target: Option<(Uuid, i64)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntentReceipt {
    pub installation_id: Uuid,
    pub enabled: bool,
    pub revision: i64,
    pub expected_revision: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalReceipt {
    pub installation_id: Uuid,
    pub operation_id: Uuid,
    pub revision: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InventoryReceipt {
    Activation(GovernedActivationReceipt),
    Intent(InventoryAction, IntentReceipt),
    Removal(InventoryAction, RemovalReceipt),
    Rollback(rustok_api::ArtifactRollbackView),
}
impl InventoryReceipt {
    pub fn action(&self) -> InventoryAction {
        match self {
            Self::Activation(_) => InventoryAction::Activate,
            Self::Intent(action, _) | Self::Removal(action, _) => *action,
            Self::Rollback(_) => InventoryAction::Rollback,
        }
    }
    pub fn identity(&self) -> String {
        match self {
            Self::Activation(receipt) => receipt.operation_id.to_string(),
            Self::Intent(_, receipt) => format!("r{}", receipt.revision),
            Self::Removal(_, receipt) => receipt.operation_id.to_string(),
            Self::Rollback(receipt) => receipt.operation_id.clone(),
        }
    }
}

impl InventoryCommand {
    pub fn freeze(
        item: &ArtifactInstallationInventoryItem,
        rows: &[ArtifactInstallationInventoryItem],
        action: InventoryAction,
        reason: &str,
        seconds: &str,
        key: Uuid,
    ) -> Option<Self> {
        if key.is_nil() || !inventory_input_valid(item, rows, action, reason, seconds) {
            return None;
        }
        let expected_revision =
            if matches!(action, InventoryAction::Enable | InventoryAction::Disable) {
                positive_revision(&item.tenant_intent.as_ref()?.expected_revision)?
            } else {
                positive_revision(&item.revision)?
            };
        let rollback_target = if action == InventoryAction::Rollback {
            let target = rollback_target(item, rows)?;
            Some((
                target.installation_id,
                positive_revision(&target.capability_grant_revision)?,
            ))
        } else {
            None
        };
        Some(Self {
            action,
            installation_id: item.installation_id,
            expected_revision,
            reason: reason.trim().to_string(),
            idempotency_key: key,
            observation_seconds: if action == InventoryAction::Activate {
                Some(
                    GovernedActivationCommand::freeze(item, reason, seconds, key)?
                        .observation_seconds,
                )
            } else {
                None
            },
            rollback_target,
        })
    }
    pub fn governed(&self) -> Option<GovernedActivationCommand> {
        if self.action != InventoryAction::Activate {
            return None;
        }
        Some(GovernedActivationCommand {
            installation_id: self.installation_id,
            expected_revision: self.expected_revision,
            observation_seconds: self.observation_seconds?,
            reason: self.reason.clone(),
            idempotency_key: self.idempotency_key,
        })
    }
    pub fn validates(&self, receipt: &InventoryReceipt) -> bool {
        if self.action != receipt.action() {
            return false;
        }
        match receipt {
            InventoryReceipt::Activation(receipt) => self
                .governed()
                .is_some_and(|command| command.validates(receipt)),
            InventoryReceipt::Intent(_, receipt) => {
                receipt.installation_id == self.installation_id
                    && receipt.enabled == (self.action == InventoryAction::Enable)
                    && self.expected_revision.checked_add(1) == Some(receipt.revision)
                    && receipt.expected_revision == receipt.revision
            }
            InventoryReceipt::Removal(_, receipt) => {
                receipt.installation_id == self.installation_id
                    && !receipt.operation_id.is_nil()
                    && self.expected_revision.checked_add(1) == Some(receipt.revision)
            }
            InventoryReceipt::Rollback(receipt) => {
                Uuid::parse_str(&receipt.operation_id).is_ok_and(|id| !id.is_nil())
                    && Uuid::parse_str(&receipt.source_installation_id).ok()
                        == Some(self.installation_id)
                    && self.rollback_target.is_some_and(|(id, _)| {
                        Uuid::parse_str(&receipt.target_installation_id).ok() == Some(id)
                    })
                    && self.expected_revision.checked_add(1) == Some(receipt.source_revision)
                    && (1..=MAX_BROWSER_REVISION).contains(&receipt.target_revision)
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum InventoryActivationState {
    #[default]
    Idle,
    Review(ArtifactInstallationInventoryItem, InventoryAction, u64),
    Confirming(ArtifactInstallationInventoryItem, InventoryCommand),
    Uncertain(ArtifactInstallationInventoryItem, InventoryCommand, String),
    Receipt(ArtifactInstallationInventoryItem, InventoryReceipt),
}

impl InventoryActivationState {
    pub fn selected(&self) -> Option<&ArtifactInstallationInventoryItem> {
        match self {
            Self::Idle => None,
            Self::Review(item, _, _)
            | Self::Confirming(item, _)
            | Self::Uncertain(item, _, _)
            | Self::Receipt(item, _) => Some(item),
        }
    }
    pub fn action(&self) -> Option<InventoryAction> {
        match self {
            Self::Idle => None,
            Self::Review(_, action, _) => Some(*action),
            Self::Confirming(_, command) | Self::Uncertain(_, command, _) => Some(command.action),
            Self::Receipt(_, receipt) => Some(receipt.action()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item() -> ArtifactInstallationInventoryItem {
        ArtifactInstallationInventoryItem {
            installation_id: Uuid::new_v4(),
            scope_kind: "tenant".into(),
            slug: "demo".into(),
            version: "1.0.0".into(),
            manifest_digest: format!("sha256:{}", "a".repeat(64)),
            payload_digest: format!("sha256:{}", "b".repeat(64)),
            status: "admitted".into(),
            permission_registration: "registered".into(),
            revision: "1".into(),
            tenant_intent: Some(
                rustok_api::module_marketplace::ArtifactTenantIntentInventory {
                    enabled: true,
                    revision: "0".into(),
                    expected_revision: "1".into(),
                },
            ),
            capability_grant_revision: "1".into(),
            previous_installation_id: None,
            rollback_prohibited: false,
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
    #[test]
    fn inventory_uses_distinct_intent_revision_and_exact_retained_rollback_target() {
        let mut predecessor = item();
        predecessor.status = "inactive".into();
        predecessor.revision = "4".into();
        predecessor.capability_grant_revision = "7".into();
        let mut active = item();
        active.status = "active".into();
        active.revision = "9".into();
        active.previous_installation_id = Some(predecessor.installation_id);
        active.tenant_intent = Some(
            rustok_api::module_marketplace::ArtifactTenantIntentInventory {
                enabled: true,
                revision: "2".into(),
                expected_revision: "2".into(),
            },
        );
        let rows = vec![active.clone(), predecessor.clone()];
        assert!(valid_inventory(&rows));
        assert_eq!(
            inventory_actions(&active, &rows),
            vec![
                InventoryAction::Disable,
                InventoryAction::Deactivate,
                InventoryAction::Rollback
            ]
        );
        assert!(!inventory_actions(&predecessor, &rows).contains(&InventoryAction::Uninstall));
        let key = Uuid::new_v4();
        let disable = InventoryCommand::freeze(
            &active,
            &rows,
            InventoryAction::Disable,
            "withdraw",
            "300",
            key,
        )
        .unwrap();
        assert_eq!(disable.expected_revision, 2);
        assert!(disable.validates(&InventoryReceipt::Intent(
            InventoryAction::Disable,
            IntentReceipt {
                installation_id: active.installation_id,
                enabled: false,
                revision: 3,
                expected_revision: 3
            }
        )));
        assert!(!disable.validates(&InventoryReceipt::Intent(
            InventoryAction::Disable,
            IntentReceipt {
                installation_id: active.installation_id,
                enabled: true,
                revision: 3,
                expected_revision: 3
            }
        )));
        let rollback = InventoryCommand::freeze(
            &active,
            &rows,
            InventoryAction::Rollback,
            "restore",
            "300",
            key,
        )
        .unwrap();
        assert_eq!(
            rollback.rollback_target,
            Some((predecessor.installation_id, 7))
        );
        let receipt = rustok_api::ArtifactRollbackView {
            operation_id: Uuid::new_v4().to_string(),
            source_installation_id: active.installation_id.to_string(),
            target_installation_id: predecessor.installation_id.to_string(),
            source_revision: 10,
            target_revision: 5,
        };
        assert!(rollback.validates(&InventoryReceipt::Rollback(receipt.clone())));
        assert!(!rollback.validates(&InventoryReceipt::Rollback(
            rustok_api::ArtifactRollbackView {
                target_installation_id: active.installation_id.to_string(),
                ..receipt
            }
        )));
        let mut platform = active.clone();
        platform.scope_kind = "platform".into();
        platform.previous_installation_id = None;
        platform.rollback_prohibited = true;
        assert!(valid_inventory(std::slice::from_ref(&platform)));
        assert_eq!(
            inventory_actions(&platform, std::slice::from_ref(&platform)),
            vec![InventoryAction::Disable]
        );
        active.rollback_prohibited = true;
        assert!(!inventory_actions(&active, &rows).contains(&InventoryAction::Rollback));
    }
}
