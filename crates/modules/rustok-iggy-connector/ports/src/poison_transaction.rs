//! Selected connector-owned transaction-local neutral receipt checks.
use crate::{ConsumerPoisonReceiptError, source_offset_i64, validate_identity_part};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub type NeutralReceiptTails = BTreeMap<(String, String, String, u32), u64>;

/// Physical source coordinate, deliberately independent of a decoded event ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeutralSourceCoordinate {
    pub consumer_group: String,
    pub stream: String,
    pub topic: String,
    pub partition: u32,
    pub offset: u64,
}

impl NeutralSourceCoordinate {
    pub fn validate(&self) -> Result<(), ConsumerPoisonReceiptError> {
        validate_identity_part("consumer_group", &self.consumer_group)?;
        validate_identity_part("source_stream", &self.stream)?;
        validate_identity_part("source_topic", &self.topic)?;
        if self.partition == 0 {
            return Err(ConsumerPoisonReceiptError::InvalidIdentity {
                field: "source_partition",
                reason: "must be positive",
            });
        }
        source_offset_i64(self.offset)?;
        Ok(())
    }

    pub fn validate_for(&self, source: &Self) -> Result<(), ConsumerPoisonReceiptError> {
        source.validate()?;
        if self != source {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        Ok(())
    }
}

/// Closed target and released target use distinct physical namespace rules.
/// Current groups include empty partitions and never fall back to old tails.
/// Neither request attests external broker quiescence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeutralReceiptReconciliation {
    BeforeRelease {
        historical_tails: NeutralReceiptTails,
        target_groups: BTreeSet<String>,
    },
    AfterRelease {
        historical_tails: NeutralReceiptTails,
        current_tails: NeutralReceiptTails,
        current_groups: BTreeSet<String>,
    },
}

impl NeutralReceiptReconciliation {
    pub fn validate(&self) -> Result<(), ConsumerPoisonReceiptError> {
        let (historical, current, groups) = match self {
            Self::BeforeRelease {
                historical_tails,
                target_groups,
            } => (historical_tails, None, target_groups),
            Self::AfterRelease {
                historical_tails,
                current_tails,
                current_groups,
            } => (historical_tails, Some(current_tails), current_groups),
        };
        if groups.is_empty() {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        for group in groups {
            validate_identity_part("consumer_group", group)?;
        }
        for ((group, stream, topic, partition), offset) in historical
            .iter()
            .chain(current.into_iter().flat_map(|t| t.iter()))
        {
            NeutralSourceCoordinate {
                consumer_group: group.clone(),
                stream: stream.clone(),
                topic: topic.clone(),
                partition: *partition,
                offset: *offset,
            }
            .validate()?;
        }
        if current.is_some_and(|tails| tails.keys().any(|(group, _, _, _)| !groups.contains(group)))
        {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        Ok(())
    }
}

/// Result from the exact selected transaction participant. This is neither a
/// durable receipt nor a proof of external broker quiescence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeutralReceiptReconciliationProof(pub NeutralReceiptReconciliation);

impl NeutralReceiptReconciliationProof {
    pub fn validate_for(
        &self,
        request: &NeutralReceiptReconciliation,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        request.validate()?;
        if &self.0 != request {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        Ok(())
    }
}

#[async_trait::async_trait]
pub trait NeutralReceiptReconciliationPort<Transaction: Sync>: Send + Sync {
    /// Acquire receipt write exclusion and check the complete receipt inventory
    /// on the caller's already admitted transaction. Never commit or open a
    /// second transaction. The caller separately proves broker/host quiescence.
    async fn verify_reconciliation_on(
        &self,
        transaction: &Transaction,
        request: &NeutralReceiptReconciliation,
    ) -> Result<NeutralReceiptReconciliationProof, ConsumerPoisonReceiptError>;
}

pub type SharedNeutralReceiptReconciliationPort<Transaction> =
    Arc<dyn NeutralReceiptReconciliationPort<Transaction>>;

/// Reverse poison choice fence. The returned exact physical coordinate is
/// valid only on the borrowed transaction, before any owner receipt or Index
/// mutation locks. The native connector retains the shared advisory fence.
#[async_trait::async_trait]
pub trait ConsumerPoisonSourceFencePort<Transaction: Sync>: Send + Sync {
    async fn fence_owner_choice_on(
        &self,
        transaction: &Transaction,
        source: &NeutralSourceCoordinate,
    ) -> Result<NeutralSourceCoordinate, ConsumerPoisonReceiptError>;
}
pub type SharedConsumerPoisonSourceFencePort<Transaction> =
    Arc<dyn ConsumerPoisonSourceFencePort<Transaction>>;

/// Group-specific receipt queries use the original borrowed transaction.
/// A lock proof attests SQL write exclusion only, not broker quiescence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeutralGroupReceiptCheck {
    LockInventory,
    History {
        group: String,
    },
    Pending {
        group: String,
    },
    WithinBoundary {
        group: String,
        stream: String,
        topic: String,
        tails: BTreeMap<u32, Option<u64>>,
    },
}

impl NeutralGroupReceiptCheck {
    pub fn validate(&self) -> Result<(), ConsumerPoisonReceiptError> {
        match self {
            Self::LockInventory => Ok(()),
            Self::History { group } | Self::Pending { group } => {
                validate_identity_part("consumer_group", group)
            }
            Self::WithinBoundary {
                group,
                stream,
                topic,
                tails,
            } => {
                validate_identity_part("consumer_group", group)?;
                validate_identity_part("source_stream", stream)?;
                validate_identity_part("source_topic", topic)?;
                if tails.is_empty() || tails.contains_key(&0) {
                    return Err(ConsumerPoisonReceiptError::IdentityConflict);
                }
                for offset in tails.values().flatten() {
                    source_offset_i64(*offset)?;
                }
                Ok(())
            }
        }
    }
    fn expects_presence(&self) -> bool {
        matches!(self, Self::History { .. } | Self::Pending { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeutralGroupReceiptProof {
    pub request: NeutralGroupReceiptCheck,
    pub present: Option<bool>,
}
impl NeutralGroupReceiptProof {
    pub fn validate_for(
        &self,
        request: &NeutralGroupReceiptCheck,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        request.validate()?;
        if &self.request != request || self.present.is_some() != request.expects_presence() {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        Ok(())
    }
}

#[async_trait::async_trait]
pub trait NeutralGroupReceiptPort<Transaction: Sync>: Send + Sync {
    async fn check_on(
        &self,
        transaction: &Transaction,
        request: &NeutralGroupReceiptCheck,
    ) -> Result<NeutralGroupReceiptProof, ConsumerPoisonReceiptError>;
}
pub type SharedNeutralGroupReceiptPort<Transaction> = Arc<dyn NeutralGroupReceiptPort<Transaction>>;

/// The selected group authority and its canonical response validator.
/// All checks borrow the same caller-owned transaction, without fallback.
pub struct NeutralGroupReceiptBinding<Transaction: Sync> {
    selected: SharedNeutralGroupReceiptPort<Transaction>,
}
impl<Transaction: Sync> Clone for NeutralGroupReceiptBinding<Transaction> {
    fn clone(&self) -> Self {
        Self {
            selected: Arc::clone(&self.selected),
        }
    }
}
impl<Transaction: Sync> NeutralGroupReceiptBinding<Transaction> {
    pub fn new(selected: SharedNeutralGroupReceiptPort<Transaction>) -> Self {
        Self { selected }
    }
    async fn checked(
        &self,
        txn: &Transaction,
        request: NeutralGroupReceiptCheck,
    ) -> Result<NeutralGroupReceiptProof, ConsumerPoisonReceiptError> {
        request.validate()?;
        let proof = self.selected.check_on(txn, &request).await?;
        proof.validate_for(&request)?;
        Ok(proof)
    }
    pub async fn lock_on(&self, txn: &Transaction) -> Result<(), ConsumerPoisonReceiptError> {
        self.checked(txn, NeutralGroupReceiptCheck::LockInventory)
            .await
            .map(|_| ())
    }
    pub async fn has_history_on(
        &self,
        txn: &Transaction,
        group: &str,
    ) -> Result<bool, ConsumerPoisonReceiptError> {
        self.checked(
            txn,
            NeutralGroupReceiptCheck::History {
                group: group.into(),
            },
        )
        .await?
        .present
        .ok_or(ConsumerPoisonReceiptError::IdentityConflict)
    }
    pub async fn has_pending_on(
        &self,
        txn: &Transaction,
        group: &str,
    ) -> Result<bool, ConsumerPoisonReceiptError> {
        self.checked(
            txn,
            NeutralGroupReceiptCheck::Pending {
                group: group.into(),
            },
        )
        .await?
        .present
        .ok_or(ConsumerPoisonReceiptError::IdentityConflict)
    }
    pub async fn verify_boundary_on(
        &self,
        txn: &Transaction,
        group: &str,
        stream: &str,
        topic: &str,
        tails: &BTreeMap<u32, Option<u64>>,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        self.checked(
            txn,
            NeutralGroupReceiptCheck::WithinBoundary {
                group: group.into(),
                stream: stream.into(),
                topic: topic.into(),
                tails: tails.clone(),
            },
        )
        .await
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(group: &str) -> (String, String, String, u32) {
        (group.into(), "stream".into(), "topic".into(), 1)
    }
    #[test]
    fn per_group_proof_rejects_foreign_absence_and_changed_boundary() {
        let request = NeutralGroupReceiptCheck::History {
            group: "group-a".into(),
        };
        let result = NeutralGroupReceiptProof {
            request: NeutralGroupReceiptCheck::History {
                group: "group-b".into(),
            },
            present: Some(false),
        };
        assert!(result.validate_for(&request).is_err());
        let result = NeutralGroupReceiptProof {
            request: request.clone(),
            present: None,
        };
        assert!(result.validate_for(&request).is_err());
        let boundary = NeutralGroupReceiptCheck::WithinBoundary {
            group: "group-a".into(),
            stream: "stream".into(),
            topic: "topic".into(),
            tails: BTreeMap::from([(1, None)]),
        };
        boundary.validate().unwrap();
        let foreign = NeutralGroupReceiptCheck::WithinBoundary {
            group: "group-a".into(),
            stream: "stream".into(),
            topic: "topic".into(),
            tails: BTreeMap::from([(1, Some(0))]),
        };
        assert!(
            NeutralGroupReceiptProof {
                request: foreign,
                present: None
            }
            .validate_for(&boundary)
            .is_err()
        );
    }

    #[test]
    fn reverse_fence_proof_binds_all_physical_coordinates() {
        let source = NeutralSourceCoordinate {
            consumer_group: "group".into(),
            stream: "stream".into(),
            topic: "topic".into(),
            partition: 1,
            offset: 2,
        };
        source.validate_for(&source).unwrap();
        let mut foreign = source.clone();
        foreign.offset += 1;
        assert!(foreign.validate_for(&source).is_err());
        foreign = source.clone();
        foreign.consumer_group = "other".into();
        assert!(foreign.validate_for(&source).is_err());
    }

    #[test]
    fn reconciliation_proof_binds_phase_group_and_tails() {
        let before = NeutralReceiptReconciliation::BeforeRelease {
            historical_tails: BTreeMap::from([(key("old"), 9)]),
            target_groups: BTreeSet::from(["new".into()]),
        };
        let after = NeutralReceiptReconciliation::AfterRelease {
            historical_tails: BTreeMap::from([(key("old"), 9)]),
            current_tails: BTreeMap::new(),
            current_groups: BTreeSet::from(["new".into()]),
        };
        before.validate().unwrap();
        after.validate().unwrap(); // pristine target is valid and remains in group inventory
        assert!(
            NeutralReceiptReconciliationProof(before.clone())
                .validate_for(&after)
                .is_err()
        );
        assert!(
            NeutralReceiptReconciliationProof(before.clone())
                .validate_for(&before)
                .is_ok()
        );
        let bad = NeutralReceiptReconciliation::AfterRelease {
            historical_tails: BTreeMap::new(),
            current_tails: BTreeMap::from([(key("foreign"), 7)]),
            current_groups: BTreeSet::from(["new".into()]),
        };
        assert!(bad.validate().is_err());
        let invalid_partition = NeutralReceiptReconciliation::BeforeRelease {
            historical_tails: BTreeMap::from([(
                ("old".into(), "stream".into(), "topic".into(), 0),
                9,
            )]),
            target_groups: BTreeSet::from(["new".into()]),
        };
        assert!(invalid_partition.validate().is_err());
    }
}
