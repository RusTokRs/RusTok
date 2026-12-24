/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

//! Immutable ordered caller batch; the owner decides each independent Product command.
use super::write_journal::{
    JournalScope, JournalState, RecoveryQueryKey, WriteJournal, WriteJournalError, valid_uuid,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

pub(crate) const MAX_CATALOG_BATCH: usize = 256;

pub(crate) fn valid_catalog_targets(ids: &[String]) -> bool {
    let mut seen = HashSet::new();
    !ids.is_empty()
        && ids.len() <= MAX_CATALOG_BATCH
        && ids.iter().all(|id| {
            valid_uuid(id)
                && Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == *id)
                && seen.insert(id.as_str())
        })
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CatalogWriteScope {
    pub tenant_id: String,
    pub actor_id: String,
    pub locale: String,
}

impl JournalScope for CatalogWriteScope {
    fn valid(&self) -> bool {
        valid_uuid(&self.tenant_id)
            && valid_uuid(&self.actor_id)
            && rustok_api::TenantLocale::new(self.locale.as_str()).is_ok()
    }
    fn same_identity(&self, other: &Self) -> bool {
        self.tenant_id == other.tenant_id && self.actor_id == other.actor_id
    }
    fn storage_key<S: JournalState>(&self) -> String {
        format!("{}:{}:{}", S::STORAGE_PREFIX, self.tenant_id, self.actor_id)
    }
    fn for_locale(&self, locale: String) -> Self {
        Self {
            locale,
            ..self.clone()
        }
    }
    #[cfg(any(target_arch = "wasm32", test))]
    fn peer_identity(&self, product_id: &str) -> Option<(String, String)> {
        valid_uuid(product_id).then(|| (self.tenant_id.clone(), self.actor_id.clone()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CatalogOperation {
    Activate,
    Draft,
    Archive,
    Delete,
}

impl CatalogOperation {
    pub fn from_status(status: &str) -> Option<Self> {
        match status {
            "ACTIVE" => Some(Self::Activate),
            "DRAFT" => Some(Self::Draft),
            "ARCHIVED" => Some(Self::Archive),
            _ => None,
        }
    }

    pub fn status(self) -> Option<&'static str> {
        match self {
            Self::Activate => Some("ACTIVE"),
            Self::Draft => Some("DRAFT"),
            Self::Archive => Some("ARCHIVED"),
            Self::Delete => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CatalogItemState {
    Pending,
    Confirmed,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CatalogItem {
    pub product_id: String,
    pub key: Uuid,
    pub state: CatalogItemState,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum CatalogWritePhase {
    Ready,
    Batch {
        operation: CatalogOperation,
        items: Vec<CatalogItem>,
    },
}

impl CatalogWritePhase {
    pub fn is_pending(&self) -> bool {
        self.next_pending().is_some()
    }

    pub fn next_pending(&self) -> Option<(CatalogOperation, &CatalogItem)> {
        match self {
            Self::Batch { operation, items } => items
                .iter()
                .find(|item| item.state == CatalogItemState::Pending)
                .map(|item| (*operation, item)),
            Self::Ready => None,
        }
    }

    pub fn operation(&self) -> Option<CatalogOperation> {
        match self {
            Self::Ready => None,
            Self::Batch { operation, .. } => Some(*operation),
        }
    }

    pub fn items(&self) -> &[CatalogItem] {
        match self {
            Self::Ready => &[],
            Self::Batch { items, .. } => items,
        }
    }

    pub fn blocks_product(&self, product_id: &str) -> bool {
        self.items()
            .iter()
            .any(|item| item.product_id == product_id && item.state == CatalogItemState::Pending)
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        self.items().iter().fold(
            (0, 0, 0),
            |(confirmed, rejected, pending), item| match item.state {
                CatalogItemState::Confirmed => (confirmed + 1, rejected, pending),
                CatalogItemState::Rejected => (confirmed, rejected + 1, pending),
                CatalogItemState::Pending => (confirmed, rejected, pending + 1),
            },
        )
    }
}

impl JournalState for CatalogWritePhase {
    type Scope = CatalogWriteScope;
    const STORAGE_PREFIX: &'static str = "rustok.product.catalog_attempt";
    const DOCUMENT_QUERY: RecoveryQueryKey = RecoveryQueryKey::Catalog;

    fn ready() -> Self {
        Self::Ready
    }
    fn is_ready(&self) -> bool {
        matches!(self, Self::Ready)
    }
    fn is_terminal(&self) -> bool {
        !self.is_ready() && !self.is_pending()
    }
    #[cfg(any(target_arch = "wasm32", test))]
    fn is_confirmed(&self) -> bool {
        self.items()
            .iter()
            .any(|item| item.state == CatalogItemState::Confirmed)
    }
    #[cfg(any(target_arch = "wasm32", test))]
    fn confirmed_product_ids(&self, _scope: &Self::Scope) -> Vec<String> {
        self.items()
            .iter()
            .filter(|item| item.state == CatalogItemState::Confirmed)
            .map(|item| item.product_id.clone())
            .collect()
    }
    fn valid(&self) -> bool {
        if self.is_ready() {
            return true;
        }
        let items = self.items();
        if items.is_empty() || items.len() > MAX_CATALOG_BATCH {
            return false;
        }
        let mut ids = HashSet::new();
        let mut keys = HashSet::new();
        let mut pending_seen = false;
        items.iter().all(|item| {
            if item.state == CatalogItemState::Pending {
                pending_seen = true;
            }
            valid_uuid(&item.product_id)
                && Uuid::parse_str(&item.product_id)
                    .is_ok_and(|id| id.to_string() == item.product_id)
                && !item.key.is_nil()
                && ids.insert(item.product_id.as_str())
                && keys.insert(item.key)
                && (!pending_seen || item.state == CatalogItemState::Pending)
        })
    }
    fn can_follow(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::Ready, Self::Batch { items, .. }) => items
                .iter()
                .all(|item| item.state == CatalogItemState::Pending),
            (
                Self::Batch { operation, items },
                Self::Batch {
                    operation: next_operation,
                    items: next_items,
                },
            ) => {
                if operation != next_operation || items.len() != next_items.len() {
                    return false;
                }
                let Some(index) = items
                    .iter()
                    .position(|item| item.state == CatalogItemState::Pending)
                else {
                    return false;
                };
                items
                    .iter()
                    .zip(next_items)
                    .enumerate()
                    .all(|(i, (old, new))| {
                        if i == index {
                            old.product_id == new.product_id
                                && old.key == new.key
                                && new.state != CatalogItemState::Pending
                        } else {
                            old == new
                        }
                    })
            }
            _ => false,
        }
    }
}

pub(crate) type CatalogWriteRecord = WriteJournal<CatalogWritePhase>;

#[cfg(test)]
mod peer_write_tests {
    use super::*;

    #[test]
    fn only_confirmed_catalog_items_are_published_as_peer_writes() {
        let scope = CatalogWriteScope {
            tenant_id: "11111111-1111-1111-1111-111111111111".into(),
            actor_id: "22222222-2222-2222-2222-222222222222".into(),
            locale: "en".into(),
        };
        let confirmed = "33333333-3333-3333-3333-333333333333".to_string();
        let rejected = "44444444-4444-4444-4444-444444444444".to_string();
        let pending = "55555555-5555-5555-5555-555555555555".to_string();
        let phase = CatalogWritePhase::Batch {
            operation: CatalogOperation::Delete,
            items: vec![
                CatalogItem {
                    product_id: confirmed.clone(),
                    key: Uuid::new_v4(),
                    state: CatalogItemState::Confirmed,
                },
                CatalogItem {
                    product_id: rejected,
                    key: Uuid::new_v4(),
                    state: CatalogItemState::Rejected,
                },
                CatalogItem {
                    product_id: pending,
                    key: Uuid::new_v4(),
                    state: CatalogItemState::Pending,
                },
            ],
        };
        assert_eq!(phase.confirmed_product_ids(&scope), vec![confirmed]);
    }
}

impl WriteJournal<CatalogWritePhase> {
    pub fn begin_catalog(
        &self,
        operation: CatalogOperation,
        ids: Vec<String>,
        locale: String,
    ) -> Result<Self, WriteJournalError> {
        if !valid_catalog_targets(&ids) {
            return Err(WriteJournalError::Invalid);
        }
        let mut next = self.clone();
        next.scope.locale = locale;
        next.state = CatalogWritePhase::Batch {
            operation,
            items: ids
                .into_iter()
                .map(|product_id| CatalogItem {
                    product_id,
                    key: Uuid::new_v4(),
                    state: CatalogItemState::Pending,
                })
                .collect(),
        };
        if self.can_transition_to(&next) {
            Ok(next)
        } else {
            Err(WriteJournalError::Invalid)
        }
    }

    pub fn settle_catalog_item(
        &self,
        key: Uuid,
        confirmed: bool,
    ) -> Result<Self, WriteJournalError> {
        let (_, pending) = self
            .state
            .next_pending()
            .ok_or(WriteJournalError::Changed)?;
        if pending.key != key {
            return Err(WriteJournalError::Changed);
        }
        let mut next = self.clone();
        if let CatalogWritePhase::Batch { items, .. } = &mut next.state {
            let item = items
                .iter_mut()
                .find(|item| item.key == key)
                .ok_or(WriteJournalError::Changed)?;
            item.state = if confirmed {
                CatalogItemState::Confirmed
            } else {
                CatalogItemState::Rejected
            };
        }
        if self.can_transition_to(&next) {
            Ok(next)
        } else {
            Err(WriteJournalError::Invalid)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope() -> CatalogWriteScope {
        CatalogWriteScope {
            tenant_id: "11111111-1111-1111-1111-111111111111".into(),
            actor_id: "22222222-2222-2222-2222-222222222222".into(),
            locale: "en".into(),
        }
    }
    fn ids() -> Vec<String> {
        vec![
            "33333333-3333-3333-3333-333333333333".into(),
            "44444444-4444-4444-4444-444444444444".into(),
            "55555555-5555-5555-5555-555555555555".into(),
        ]
    }

    #[test]
    fn partial_batch_reloads_only_first_unsettled_item_with_original_key() {
        let batch = CatalogWriteRecord::new(scope())
            .unwrap()
            .begin_catalog(CatalogOperation::Delete, ids(), "ru".into())
            .unwrap();
        let keys: Vec<_> = batch.state.items().iter().map(|item| item.key).collect();
        assert!(batch.settle_catalog_item(keys[1], true).is_err());
        let partial = batch.settle_catalog_item(keys[0], true).unwrap();
        let restored = CatalogWriteRecord::decode(&partial.encode().unwrap(), &scope()).unwrap();
        assert_eq!(restored.state.counts(), (1, 0, 2));
        assert_eq!(restored.state.next_pending().unwrap().1.key, keys[1]);
        assert!(!restored.state.blocks_product(&ids()[0]));
        assert!(restored.state.blocks_product(&ids()[1]));
        assert!(restored.fresh("en".into()).is_err());
        let rejected = restored.settle_catalog_item(keys[1], false).unwrap();
        let terminal = rejected.settle_catalog_item(keys[2], true).unwrap();
        assert_eq!(terminal.state.counts(), (2, 1, 0));
        assert!(terminal.state.is_terminal());
        assert_ne!(terminal.fresh("en".into()).unwrap().intent, batch.intent);
    }

    #[test]
    fn duplicate_targets_and_rewritten_batch_are_rejected() {
        let ready = CatalogWriteRecord::new(scope()).unwrap();
        assert!(
            ready
                .begin_catalog(
                    CatalogOperation::Delete,
                    vec![ids()[0].clone(); 2],
                    "en".into()
                )
                .is_err()
        );
        let batch = ready
            .begin_catalog(CatalogOperation::Archive, ids(), "en".into())
            .unwrap();
        let key = batch.state.next_pending().unwrap().1.key;
        let mut changed = batch.settle_catalog_item(key, true).unwrap();
        if let CatalogWritePhase::Batch { operation, .. } = &mut changed.state {
            *operation = CatalogOperation::Delete;
        }
        assert!(!batch.can_transition_to(&changed));
        let mut foreign = scope();
        foreign.actor_id = ids()[0].clone();
        assert!(CatalogWriteRecord::decode(&batch.encode().unwrap(), &foreign).is_err());
    }
}
