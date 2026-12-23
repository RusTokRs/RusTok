//! Delivery runtime value and canonical route composition.
use std::sync::Arc;

#[cfg(feature = "iggy-worker")]
use rustok_core::events::ReliabilityLevel;
use rustok_core::events::{EventBus, EventTransport};
#[cfg(feature = "iggy-worker")]
use rustok_iggy::{IggyConfig, IggyTransport};
#[cfg(feature = "profile-control")]
use rustok_outbox::{IggyBrokerDelivery, OutboxRelay};
#[cfg(feature = "profile-control")]
use sea_orm::DatabaseConnection;

use crate::EventDeliveryProfile;
#[cfg(feature = "iggy-worker")]
use crate::contract_consumer::ContractConsumer;
#[cfg(feature = "iggy-worker")]
use crate::iggy_module_delivery_worker::IggyJournalPublisherConfig;
#[cfg(feature = "profile-control")]
use crate::iggy_module_delivery_worker::{IggyModuleDeliveryConfig, IggyModuleDeliveryRoute};
#[cfg(feature = "outbox-worker")]
use crate::outbox_relay_worker::RelayRuntimeConfig;
#[cfg(feature = "outbox-worker")]
use crate::outbox_retention_worker::OutboxRetentionRuntimeConfig;
use crate::outbox_retention_worker::OwnerReceiptRetentionRuntimeConfig;

#[cfg(feature = "iggy-worker")]
async fn verify_offline_source_settlement_on(
    txn: &sea_orm::DatabaseTransaction,
    route: &str,
    profile: EventDeliveryProfile,
) -> rustok_core::Result<serde_json::Value> {
    match profile {
        EventDeliveryProfile::OutboxIggy => {
            rustok_outbox_storage::drain::verify_standalone_drain_in_tx(txn).await?;
            Ok(serde_json::json!({"profile": "outbox_iggy"}))
        }
        EventDeliveryProfile::Iggy => {
            let wal = rustok_iggy::postgres_journal::PostgresJournalTransport::verify_offline_wal_drain_on(txn, route).await?;
            // A previously deployed SQL queue must not be stranded.
            if sea_orm_migration::SchemaManager::new(txn)
                .has_table("sys_events")
                .await?
            {
                rustok_outbox_storage::drain::verify_standalone_drain_in_tx(txn).await?;
            }
            Ok(serde_json::json!({"profile": "iggy", "wal": wal}))
        }
        EventDeliveryProfile::Outbox => Err(rustok_core::Error::Validation(
            "Events offline broker drain requires a broker-backed source profile".into(),
        )),
    }
}

/// Same-route historical adoption checks an existing owner's obligations
/// without allocating or authorizing a successor group. The caller keeps
/// all participants offline and retains the owner's SQL fences.
#[cfg(all(feature = "iggy-worker", feature = "profile-read"))]
#[async_trait::async_trait]
pub trait OfflineSubscriptionSettlement: Send + Sync {
    fn subscription_topic(&self) -> &str;
    fn group(&self) -> &str;

    async fn verify_adoption_on(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        boundary: &rustok_iggy::IggyCutoverBoundary,
    ) -> rustok_core::Result<()>;
}

#[cfg(all(feature = "iggy-worker", feature = "profile-read"))]
fn require_historical_owner_inventory(
    expected: &std::collections::BTreeSet<(&str, &str)>,
    required: &std::collections::BTreeMap<String, Vec<String>>,
    owners: &[(&str, &str)],
) -> rustok_core::Result<()> {
    use std::collections::BTreeSet;
    let declared: BTreeSet<_> = required
        .iter()
        .flat_map(|(topic, groups)| {
            groups
                .iter()
                .map(move |group| (topic.as_str(), group.as_str()))
        })
        .collect();
    let claimed: BTreeSet<_> = owners.iter().copied().collect();
    if &declared != expected
        || &claimed != expected
        || claimed.len() != owners.len()
        || declared.len() != required.values().map(Vec::len).sum::<usize>()
        || required.values().any(Vec::is_empty)
    {
        return Err(rustok_core::Error::Validation(
            "Historical adoption requires exact owner coverage of every non-host group".into(),
        ));
    }
    Ok(())
}

#[cfg(all(test, feature = "iggy-worker", feature = "profile-read"))]
#[test]
fn historical_inventory_rejects_unknown_missing_and_duplicate_owner_claims() {
    use std::collections::{BTreeMap, BTreeSet};
    let expected = BTreeSet::from([("domain", "forum"), ("domain", "social")]);
    let required = BTreeMap::from([("domain".into(), vec!["forum".into(), "social".into()])]);
    let owners = [("domain", "forum"), ("domain", "social")];
    assert!(require_historical_owner_inventory(&expected, &required, &owners).is_ok());
    assert!(require_historical_owner_inventory(&expected, &required, &owners[..1]).is_err());
    assert!(
        require_historical_owner_inventory(
            &expected,
            &required,
            &[owners[0], owners[1], owners[1]]
        )
        .is_err()
    );
    assert!(
        require_historical_owner_inventory(
            &expected,
            &required,
            &[owners[0], ("domain", "unknown")]
        )
        .is_err()
    );
    let mut duplicate = required.clone();
    duplicate.get_mut("domain").unwrap().push("forum".into());
    assert!(require_historical_owner_inventory(&expected, &duplicate, &owners).is_err());
    let mut empty = required;
    empty.insert("system".into(), Vec::new());
    assert!(require_historical_owner_inventory(&expected, &empty, &owners).is_err());
}

/// Owner-specific read-only settlement port for one physical group pair.
/// Implementations must inspect their own durable authority on the supplied
/// READ COMMITTED transaction, acquire any required write-exclusion locks
/// with NOWAIT, and never call the broker or another database connection.
/// A successful check is preflight evidence, not permission to activate.
/// Closed handover requires an explicit owner implementation, even for
/// owners that retain their existing logical and physical group name.
#[cfg(all(feature = "iggy-worker", feature = "profile-read"))]
#[async_trait::async_trait]
pub trait OfflineOwnerRouteSettlement: Send + Sync {
    fn topic(&self) -> &str;
    fn predecessor_group(&self) -> &str;
    fn successor_group(&self) -> &str;

    async fn verify_on(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        predecessor: &rustok_iggy::IggyCutoverBoundary,
        successor: &rustok_iggy::IggyCutoverBoundary,
    ) -> rustok_core::Result<()>;

    /// Verify both owner generations before retirement. The predecessor and
    /// pristine successor are sealed evidence; current is the freshly
    /// observed stopped successor. No mutation or broker access is allowed.
    async fn verify_released_on(
        &self,
        _txn: &sea_orm::DatabaseTransaction,
        _predecessor: &rustok_iggy::IggyCutoverBoundary,
        _released: &rustok_iggy::IggyCutoverBoundary,
        _current: &rustok_iggy::IggyCutoverBoundary,
        _source: &serde_json::Value,
        _transition_operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        Err(rustok_core::Error::Validation(
            "Journal owner does not verify released successor settlement".into(),
        ))
    }

    /// Verify already committed owner namespace state before successor release.
    /// No mutation or broker access; all locks remain with the caller.
    async fn verify_closed_on(
        &self,
        _txn: &sea_orm::DatabaseTransaction,
        _predecessor: &rustok_iggy::IggyCutoverBoundary,
        _successor: &rustok_iggy::IggyCutoverBoundary,
        _source: &serde_json::Value,
        _operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        Err(rustok_core::Error::Validation(
            "Journal owner does not verify closed successor state".into(),
        ))
    }

    /// Release the already verified owner in the global transaction. An
    /// owner that cannot safely open refuses the entire release.
    async fn release_closed_on(
        &self,
        _txn: &sea_orm::DatabaseTransaction,
        _predecessor: &rustok_iggy::IggyCutoverBoundary,
        _successor: &rustok_iggy::IggyCutoverBoundary,
        _source: &serde_json::Value,
        _transition_operator: uuid::Uuid,
        _release_operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        Err(rustok_core::Error::Validation(
            "Journal owner does not implement successor release".into(),
        ))
    }

    /// Run only after fresh global settlement and final broker observation,
    /// under the same maintenance transaction. Bind any owner-specific
    /// closed successor namespace; never activate it. Missing adapters
    /// refuse the entire transition instead of silently doing nothing.
    async fn commit_closed_on(
        &self,
        _txn: &sea_orm::DatabaseTransaction,
        _predecessor: &rustok_iggy::IggyCutoverBoundary,
        _successor: &rustok_iggy::IggyCutoverBoundary,
        _source: &serde_json::Value,
        _operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        Err(rustok_core::Error::Validation(
            "Journal owner does not implement closed handover".into(),
        ))
    }
}

#[cfg(all(feature = "iggy-worker", feature = "profile-read"))]
fn require_owner_inventory(
    old: &std::collections::BTreeSet<(String, String)>,
    new: &std::collections::BTreeSet<(String, String)>,
    owners: &[&dyn OfflineOwnerRouteSettlement],
) -> rustok_core::Result<()> {
    use rustok_iggy::postgres_journal::JOURNAL_MODULE_GROUP;
    let mut old_claimed = std::collections::BTreeSet::new();
    let mut new_claimed = std::collections::BTreeSet::new();
    for owner in owners {
        let old_key = (
            owner.topic().to_owned(),
            owner.predecessor_group().to_owned(),
        );
        let new_key = (owner.topic().to_owned(), owner.successor_group().to_owned());
        if old_key.1 == JOURNAL_MODULE_GROUP
            || new_key.1 == JOURNAL_MODULE_GROUP
            || !old.contains(&old_key)
            || !new.contains(&new_key)
            || !old_claimed.insert(old_key)
            || !new_claimed.insert(new_key)
        {
            return Err(rustok_core::Error::Validation(
                "Journal owner settlement has duplicate, unknown or host-group claims".into(),
            ));
        }
    }
    let old_expected: std::collections::BTreeSet<_> = old
        .iter()
        .filter(|(_, group)| group != JOURNAL_MODULE_GROUP)
        .cloned()
        .collect();
    let new_expected: std::collections::BTreeSet<_> = new
        .iter()
        .filter(|(_, group)| group != JOURNAL_MODULE_GROUP)
        .cloned()
        .collect();
    if old_claimed != old_expected || new_claimed != new_expected {
        return Err(rustok_core::Error::Validation(
            "Journal owner settlement inventory does not cover every observed non-host group"
                .into(),
        ));
    }
    Ok(())
}

#[cfg(all(test, feature = "iggy-worker", feature = "profile-read"))]
mod offline_owner_inventory_tests {
    use super::*;

    struct Owner(&'static str, &'static str, &'static str);

    #[async_trait::async_trait]
    impl OfflineOwnerRouteSettlement for Owner {
        fn topic(&self) -> &str {
            self.0
        }
        fn predecessor_group(&self) -> &str {
            self.1
        }
        fn successor_group(&self) -> &str {
            self.2
        }
        async fn verify_on(
            &self,
            _: &sea_orm::DatabaseTransaction,
            _: &rustok_iggy::IggyCutoverBoundary,
            _: &rustok_iggy::IggyCutoverBoundary,
        ) -> rustok_core::Result<()> {
            panic!("inventory check must not call owner storage")
        }
    }

    #[test]
    fn inventory_requires_exact_non_host_bijection() {
        use rustok_iggy::postgres_journal::JOURNAL_MODULE_GROUP;
        let keys = |owner: &str| {
            std::collections::BTreeSet::from([
                ("domain".to_owned(), JOURNAL_MODULE_GROUP.to_owned()),
                ("domain".to_owned(), owner.to_owned()),
            ])
        };
        let old = keys("old");
        let new = keys("new");
        let owner = Owner("domain", "old", "new");
        let unknown = Owner("domain", "old", "missing");
        let host = Owner("domain", JOURNAL_MODULE_GROUP, JOURNAL_MODULE_GROUP);
        assert!(require_owner_inventory(&old, &new, &[&owner]).is_ok());
        assert!(require_owner_inventory(&old, &new, &[]).is_err());
        assert!(require_owner_inventory(&old, &new, &[&owner, &owner]).is_err());
        assert!(require_owner_inventory(&old, &new, &[&unknown]).is_err());
        assert!(require_owner_inventory(&old, &new, &[&owner, &host]).is_err());
        let mut extra = new.clone();
        extra.insert(("domain".to_owned(), "extra".to_owned()));
        assert!(require_owner_inventory(&old, &extra, &[&owner]).is_err());
    }
}

/// Operator-only composition: an already-running broker, no publisher or
/// consumer, and the persisted Events profile rather than a user-selected
/// SQL verification branch.
#[cfg(all(feature = "iggy-worker", feature = "profile-read"))]
pub struct OfflineContractDrainObserver {
    broker: rustok_iggy::IggyDrainObserver,
    profile: EventDeliveryProfile,
}

// Only fully implemented retirement destinations belong here. The target
// owns its admission checks; the coordinator owns source settlement,
// transaction fences and the atomic retirement/profile commit.
#[cfg(feature = "profile-control")]
enum SuccessorRetirementTarget {
    Outbox(rustok_outbox::RelayConfig),
}

#[cfg(feature = "profile-control")]
impl SuccessorRetirementTarget {
    fn profile(&self) -> EventDeliveryProfile {
        match self {
            Self::Outbox(_) => EventDeliveryProfile::Outbox,
        }
    }

    async fn verify_execution_admission_on(
        &self,
        txn: &sea_orm::DatabaseTransaction,
    ) -> rustok_core::Result<()> {
        match self {
            Self::Outbox(config) => {
                config.verify_execution_admission_in_tx(txn).await?;
                Ok(())
            }
        }
    }

    async fn verify_resume_on(
        &self,
        txn: &sea_orm::DatabaseTransaction,
    ) -> rustok_core::Result<()> {
        match self {
            Self::Outbox(_) => crate::profile_control::verify_outbox_resume_on(txn).await,
        }
    }
}

#[cfg(all(feature = "iggy-worker", feature = "profile-read"))]
enum SuccessorSettlementAction {
    Verify {
        neutral: bool,
    },
    #[cfg(feature = "profile-control")]
    Retire {
        old_route: String,
        observation_id: uuid::Uuid,
        operator_id: uuid::Uuid,
        target: SuccessorRetirementTarget,
    },
}

#[cfg(all(feature = "iggy-worker", feature = "profile-read"))]
impl OfflineContractDrainObserver {
    pub async fn connect(
        db: &sea_orm::DatabaseConnection,
        config: IggyConfig,
        route: &str,
    ) -> rustok_core::Result<Self> {
        let profile = crate::desired_profile(db, EventDeliveryProfile::Outbox)
            .await
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
        if !profile.requires_iggy() {
            return Err(rustok_core::Error::Validation(
                "Offline contract drain requires a persisted broker-backed Events profile".into(),
            ));
        }
        let broker = rustok_iggy::IggyDrainObserver::connect(config, route).await?;
        Ok(Self { broker, profile })
    }

    pub async fn verify_paused_contract_group_drain(
        &self,
        group: &str,
        topic: &str,
    ) -> rustok_core::Result<rustok_iggy::IggyCutoverBoundary> {
        self.broker.verify_paused_group_drain(group, topic).await
    }

    /// Target-side observation only. Source SQL/WAL settlement is checked
    /// separately against the predecessor's observer.
    pub async fn verify_pristine_contract_group(
        &self,
        group: &str,
        topic: &str,
    ) -> rustok_core::Result<rustok_iggy::IggyCutoverBoundary> {
        self.broker.verify_pristine_group(group, topic).await
    }

    pub async fn verify_offline_contract_source_drain_on(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        route: &str,
    ) -> rustok_core::Result<serde_json::Value> {
        use sea_orm::{ConnectionTrait, DatabaseBackend};
        if txn.get_database_backend() != DatabaseBackend::Postgres
            || self.broker.route_fingerprint() != route
        {
            return Err(rustok_core::Error::Validation(
                "Offline drain source mismatch".into(),
            ));
        }
        txn.execute_unprepared("LOCK TABLE event_delivery_settings IN SHARE MODE NOWAIT")
            .await?;
        let visibility = txn.query_one_raw(sea_orm::Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT NOT pg_catalog.row_security_active('event_delivery_settings'::regclass) AS complete",
        )).await?.ok_or_else(|| rustok_core::Error::Validation("Events profile visibility unavailable".into()))?;
        if !visibility.try_get::<bool>("", "complete")? {
            return Err(rustok_core::Error::Validation(
                "Events offline drain requires complete profile visibility".into(),
            ));
        }
        let profile = crate::desired_profile(txn, EventDeliveryProfile::Outbox)
            .await
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
        if profile != self.profile {
            return Err(rustok_core::Error::Validation(
                "Events profile changed during offline drain".into(),
            ));
        }
        verify_offline_source_settlement_on(txn, route, profile).await
    }

    /// Verify the two-generation host ledger against the saved old
    /// boundaries and current stopped successor. No owner release or
    /// retirement is authorized; the predecessor broker is not needed.
    pub async fn verify_successor_host_settlement(
        &self,
        db: &sea_orm::DatabaseConnection,
        required_groups: &std::collections::BTreeMap<String, Vec<String>>,
    ) -> rustok_core::Result<serde_json::Value> {
        self.inspect_successor_settlement(
            db,
            required_groups,
            None,
            SuccessorSettlementAction::Verify { neutral: false },
        )
        .await
    }

    /// Owner and host settlement under one maintenance transaction. Neutral
    /// receipt history and retirement/profile mutation are separate gates.
    pub async fn verify_successor_owner_settlement(
        &self,
        db: &sea_orm::DatabaseConnection,
        required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: &[&dyn OfflineOwnerRouteSettlement],
    ) -> rustok_core::Result<serde_json::Value> {
        self.inspect_successor_settlement(
            db,
            required_groups,
            Some(owners),
            SuccessorSettlementAction::Verify { neutral: false },
        )
        .await
    }

    /// Full read-only successor settlement, including the complete neutral
    /// receipt inventory. No retirement or profile mutation is authorized.
    pub async fn verify_successor_global_settlement(
        &self,
        db: &sea_orm::DatabaseConnection,
        required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: &[&dyn OfflineOwnerRouteSettlement],
    ) -> rustok_core::Result<serde_json::Value> {
        self.inspect_successor_settlement(
            db,
            required_groups,
            Some(owners),
            SuccessorSettlementAction::Verify { neutral: true },
        )
        .await
    }

    /// One-shot offline transition. The caller attests that all publishers,
    /// consumers, application writers and broker administrators remain stopped.
    /// No diagnostic report is accepted as retirement authority.
    #[cfg(feature = "profile-control")]
    pub async fn retire_successor_to_outbox(
        &self,
        db: &sea_orm::DatabaseConnection,
        required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: &[&dyn OfflineOwnerRouteSettlement],
        old_route: &str,
        observation_id: uuid::Uuid,
        operator_id: uuid::Uuid,
        relay_config: rustok_outbox::RelayConfig,
    ) -> rustok_core::Result<serde_json::Value> {
        if old_route.is_empty()
            || old_route == self.broker.route_fingerprint()
            || observation_id.is_nil()
            || operator_id.is_nil()
        {
            return Err(rustok_core::Error::Validation(
                "Invalid successor retirement identity".into(),
            ));
        }
        self.inspect_successor_settlement(
            db,
            required_groups,
            Some(owners),
            SuccessorSettlementAction::Retire {
                old_route: old_route.to_owned(),
                observation_id,
                operator_id,
                target: SuccessorRetirementTarget::Outbox(relay_config),
            },
        )
        .await
    }

    async fn inspect_successor_settlement(
        &self,
        db: &sea_orm::DatabaseConnection,
        required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: Option<&[&dyn OfflineOwnerRouteSettlement]>,
        action: SuccessorSettlementAction,
    ) -> rustok_core::Result<serde_json::Value> {
        use rustok_core::Error;
        use rustok_iggy::postgres_journal::PostgresJournalTransport;
        use sea_orm::{ConnectionTrait, DatabaseBackend, TransactionTrait};
        if self.profile != EventDeliveryProfile::Iggy
            || db.get_database_backend() != DatabaseBackend::Postgres
        {
            return Err(Error::Validation(
                "Successor settlement requires standalone Iggy on PostgreSQL".into(),
            ));
        }
        let observe = || async {
            tokio::time::timeout(
                std::time::Duration::from_secs(30),
                PostgresJournalTransport::observe_offline_journal_groups(
                    &self.broker,
                    required_groups,
                    false,
                ),
            )
            .await
            .map_err(|_| Error::Validation("Successor host broker observation timed out".into()))?
        };
        let current = observe().await?;
        let route = self.broker.route_fingerprint();
        let txn = db.begin().await?;
        let result = async {
            let verify_neutral = match &action {
                SuccessorSettlementAction::Verify { neutral } => {
                    txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED").await?;
                    *neutral
                }
                #[cfg(feature = "profile-control")]
                SuccessorSettlementAction::Retire { target, .. } => {
                    // Bound the target admission lock wait before any owner,
                    // profile or source fence. SET LOCAL establishes no snapshot.
                    txn.execute_unprepared("SET LOCAL lock_timeout = '5s'").await?;
                    txn.execute_unprepared("SET LOCAL row_security = off").await?;
                    target.verify_execution_admission_on(&txn).await?;
                    true
                }
            };
            txn.execute_unprepared("SET LOCAL row_security = off").await?;
            let mut owner_evidence = None;
            if verify_neutral && owners.is_none() {
                return Err(Error::Validation("Global receipt settlement requires owner inventory".into()));
            }
            if let Some(owners) = owners {
                // Read immutable identity first, then acquire owner fences
                // in canonical order before the profile/journal fences.
                let row = txn.query_one_raw(sea_orm::Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT o.evidence, o.operator_id, o.observation_id
                     FROM iggy_journal_closed_rebind r
                     JOIN iggy_journal_successor_releases u USING (observation_id)
                     JOIN iggy_journal_rebind_observations o USING (observation_id)
                     WHERE r.singleton AND r.target_route = $1",
                    [route.into()],
                )).await?.ok_or_else(|| Error::Validation("Released owner transition missing".into()))?;
                let saved: serde_json::Value = row.try_get("", "evidence")?;
                let operator: uuid::Uuid = row.try_get("", "operator_id")?;
                let observation_id: uuid::Uuid = row.try_get("", "observation_id")?;
                let decode = |key: &str| -> rustok_core::Result<Vec<rustok_iggy::IggyCutoverBoundary>> {
                    Ok(serde_json::from_value(saved.get(key).cloned()
                        .ok_or_else(|| Error::Validation(format!("Missing settlement inventory {key}")))?)?)
                };
                let old = decode("old_groups")?;
                let released = decode("target_groups")?;
                let old_keys = old.iter().map(|b| (b.topic().to_owned(), b.group_name().to_owned())).collect();
                let current_keys = current.iter().map(|b| (b.topic().to_owned(), b.group_name().to_owned())).collect();
                require_owner_inventory(&old_keys, &current_keys, owners)?;
                let mut owners = owners.to_vec();
                owners.sort_by(|a, b| (a.topic(), a.predecessor_group()).cmp(&(b.topic(), b.predecessor_group())));
                let source = saved.get("source").ok_or_else(|| Error::Validation("Missing historical source evidence".into()))?;
                let mut pairs = Vec::with_capacity(owners.len());
                for owner in owners {
                    let predecessor = old.iter().find(|b| b.topic() == owner.topic() && b.group_name() == owner.predecessor_group())
                        .ok_or_else(|| Error::Validation("Missing historical owner boundary".into()))?;
                    let pristine = released.iter().find(|b| b.topic() == owner.topic() && b.group_name() == owner.successor_group())
                        .ok_or_else(|| Error::Validation("Missing released owner boundary".into()))?;
                    let drained = current.iter().find(|b| b.topic() == owner.topic() && b.group_name() == owner.successor_group())
                        .ok_or_else(|| Error::Validation("Missing current owner boundary".into()))?;
                    if !pristine.same_incarnation(drained) {
                        return Err(Error::Validation("Owner successor incarnation changed".into()));
                    }
                    owner.verify_released_on(&txn, predecessor, pristine, drained, source, operator).await?;
                    pairs.push(serde_json::json!({
                        "topic": owner.topic(), "predecessor_group": owner.predecessor_group(),
                        "successor_group": owner.successor_group(),
                    }));
                }
                if saved.get("owner_pairs") != Some(&serde_json::json!(pairs)) {
                    return Err(Error::Validation("Owner settlement differs from committed owner pairs".into()));
                }
                if verify_neutral {
                    // Include every current group, even pristine partitions
                    // with no tail. A reused name must never fall back to
                    // the historical coordinate space.
                    let current_groups = current.iter().map(|b| b.group_name().to_owned()).collect();
                    let tails = |boundaries: &[rustok_iggy::IggyCutoverBoundary]| -> rustok_core::Result<_> {
                        let mut coordinates = std::collections::BTreeMap::new();
                        let mut seen = std::collections::BTreeSet::new();
                        for boundary in boundaries {
                            for (&partition, &tail) in boundary.offsets() {
                                let key = (boundary.group_name().to_owned(), boundary.stream().to_owned(),
                                    boundary.topic().to_owned(), partition);
                                if partition == 0 || !seen.insert(key.clone()) {
                                    return Err(Error::Validation("Invalid or duplicate neutral receipt boundary".into()));
                                }
                                if let Some(tail) = tail {
                                    coordinates.insert(key, tail);
                                }
                            }
                        }
                        Ok(coordinates)
                    };
                    rustok_iggy_connector::migrations::ConsumerPoisonReceiptStore::verify_released_rebind_receipts_on(
                        &txn, &tails(&old)?, &tails(&current)?, &current_groups,
                    ).await.map_err(|error| Error::Validation(error.stable_code().into()))?;
                }
                owner_evidence = Some((observation_id, pairs));
            }
            #[cfg(feature = "profile-control")]
            if matches!(&action, SuccessorSettlementAction::Retire { .. }) {
                crate::profile_control::lock_offline_profile_on(&txn).await?;
            }
            let source = self.verify_offline_contract_source_drain_on(&txn, route).await?;
            let settlement = PostgresJournalTransport::verify_released_successor_host_settlement_on(
                &txn, route, &current,
            ).await?;
            #[cfg(feature = "profile-control")]
            if let SuccessorSettlementAction::Retire { old_route, observation_id, target, .. } = &action {
                if settlement.get("old_route").and_then(serde_json::Value::as_str) != Some(old_route.as_str())
                    || settlement.get("observation_id") != Some(&serde_json::json!(observation_id))
                {
                    return Err(Error::Validation("Successor retirement references another transition".into()));
                }
                target.verify_resume_on(&txn).await?;
            }
            if source.get("wal") != settlement.get("wal") || observe().await? != current
                || PostgresJournalTransport::verify_offline_wal_drain_on(&txn, route).await? != settlement["wal"]
            {
                return Err(Error::Validation("Successor host settlement changed during observation".into()));
            }
            if let Some((id, _)) = &owner_evidence {
                if settlement.get("observation_id") != Some(&serde_json::json!(id)) {
                    return Err(Error::Validation("Host and owner transition identities differ".into()));
                }
            }
            let committed_profile: Option<EventDeliveryProfile> = match &action {
                SuccessorSettlementAction::Verify { .. } => None,
                #[cfg(feature = "profile-control")]
                SuccessorSettlementAction::Retire { operator_id, target, .. } => {
                    let profile = target.profile();
                    PostgresJournalTransport::retire_released_successor_on(
                        &txn, route, &current, &settlement, *operator_id,
                    ).await?;
                    crate::profile_control::persist_profile_on(&txn, profile, *operator_id)
                        .await.map_err(|error| Error::Validation(error.to_string()))?;
                    Some(profile)
                }
            };
            Ok(serde_json::json!({
                "host_settlement": settlement,
                "current_groups": current,
                "owner_settlement_verified": owner_evidence.is_some(),
                "owner_pairs": owner_evidence.map(|(_, pairs)| pairs),
                "neutral_receipt_settlement_verified": verify_neutral,
                "retirement_authorized": committed_profile.is_some(),
                "outbox_profile_committed": committed_profile == Some(EventDeliveryProfile::Outbox),
            }))
        }.await;
        match result {
            Ok(evidence) => {
                txn.commit().await?;
                Ok(evidence)
            }
            Err(error) => {
                txn.rollback().await?;
                Err(error)
            }
        }
    }

    /// Revalidate a committed first handover while both runtimes remain
    /// stopped. This is a diagnostic, not permission to reopen admission.
    pub async fn verify_closed_journal_successor(
        &self,
        db: &sea_orm::DatabaseConnection,
        target: &Self,
        old_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        target_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: &[&dyn OfflineOwnerRouteSettlement],
    ) -> rustok_core::Result<serde_json::Value> {
        self.inspect_closed_journal_successor(
            db,
            target,
            old_required_groups,
            target_required_groups,
            owners,
            None,
        )
        .await
    }

    pub async fn release_closed_journal_successor(
        &self,
        db: &sea_orm::DatabaseConnection,
        target: &Self,
        old_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        target_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: &[&dyn OfflineOwnerRouteSettlement],
        observation_id: uuid::Uuid,
        operator_id: uuid::Uuid,
    ) -> rustok_core::Result<serde_json::Value> {
        if observation_id.is_nil() || operator_id.is_nil() {
            return Err(rustok_core::Error::Validation(
                "Invalid successor release identity".into(),
            ));
        }
        self.inspect_closed_journal_successor(
            db,
            target,
            old_required_groups,
            target_required_groups,
            owners,
            Some((observation_id, operator_id)),
        )
        .await
    }

    async fn inspect_closed_journal_successor(
        &self,
        db: &sea_orm::DatabaseConnection,
        target: &Self,
        old_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        target_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: &[&dyn OfflineOwnerRouteSettlement],
        release: Option<(uuid::Uuid, uuid::Uuid)>,
    ) -> rustok_core::Result<serde_json::Value> {
        use rustok_core::Error;
        use rustok_iggy::postgres_journal::{JOURNAL_MODULE_GROUP, PostgresJournalTransport};
        use rustok_iggy_connector::migrations::ConsumerPoisonReceiptStore;
        use sea_orm::{ConnectionTrait, DatabaseBackend, TransactionTrait};
        if db.get_database_backend() != DatabaseBackend::Postgres
            || self.profile != EventDeliveryProfile::Iggy
            || target.profile != self.profile
            || self.broker.route_fingerprint() == target.broker.route_fingerprint()
        {
            return Err(Error::Validation(
                "Closed successor inspection requires distinct Iggy routes".into(),
            ));
        }
        let (old, new) = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            tokio::try_join!(
                PostgresJournalTransport::observe_offline_journal_groups(
                    &self.broker,
                    old_required_groups,
                    false
                ),
                PostgresJournalTransport::observe_offline_journal_groups(
                    &target.broker,
                    target_required_groups,
                    true
                ),
            )
        })
        .await
        .map_err(|_| Error::Validation("Closed successor broker observation timed out".into()))??;
        let old_keys = old
            .iter()
            .map(|b| (b.topic().to_owned(), b.group_name().to_owned()))
            .collect();
        let new_keys = new
            .iter()
            .map(|b| (b.topic().to_owned(), b.group_name().to_owned()))
            .collect();
        require_owner_inventory(&old_keys, &new_keys, owners)?;
        let mut owners = owners.to_vec();
        owners.sort_by(|a, b| {
            (a.topic(), a.predecessor_group()).cmp(&(b.topic(), b.predecessor_group()))
        });
        let txn = db.begin().await?;
        let result = async {
            txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                .await?;
            txn.execute_unprepared("SET LOCAL row_security = off")
                .await?;
            // Read immutable transition identity without taking journal
            // write-exclusion locks before the owner fences.
            let row = txn
                .query_one_raw(sea_orm::Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT o.evidence, o.operator_id FROM iggy_journal_closed_rebind r
                 JOIN iggy_journal_rebind_observations o ON o.observation_id = r.observation_id
                 WHERE r.singleton AND r.old_route = $1 AND r.target_route = $2",
                    [
                        self.broker.route_fingerprint().into(),
                        target.broker.route_fingerprint().into(),
                    ],
                ))
                .await?
                .ok_or_else(|| Error::Validation("Closed journal transition missing".into()))?;
            let saved: serde_json::Value = row.try_get("", "evidence")?;
            let operator: uuid::Uuid = row.try_get("", "operator_id")?;
            let source = saved.get("source").ok_or_else(|| {
                Error::Validation("Closed transition source evidence missing".into())
            })?;
            let mut owner_pairs = Vec::with_capacity(owners.len());
            for owner in &owners {
                let predecessor = old
                    .iter()
                    .find(|b| {
                        b.topic() == owner.topic() && b.group_name() == owner.predecessor_group()
                    })
                    .ok_or_else(|| {
                        Error::Validation("Closed predecessor boundary missing".into())
                    })?;
                let successor = new
                    .iter()
                    .find(|b| {
                        b.topic() == owner.topic() && b.group_name() == owner.successor_group()
                    })
                    .ok_or_else(|| Error::Validation("Closed successor boundary missing".into()))?;
                owner
                    .verify_closed_on(&txn, predecessor, successor, source, operator)
                    .await?;
                owner_pairs.push(serde_json::json!({
                    "topic": owner.topic(), "predecessor_group": owner.predecessor_group(),
                    "successor_group": owner.successor_group(),
                }));
            }
            ConsumerPoisonReceiptStore::lock_receipts_for_offline_reconciliation_on(&txn)
                .await
                .map_err(|error| Error::Validation(error.to_string()))?;
            let mut old_tails = std::collections::BTreeMap::new();
            for boundary in &old {
                for (&partition, &tail) in boundary.offsets() {
                    if let Some(tail) = tail {
                        let key = (
                            boundary.group_name().to_owned(),
                            boundary.stream().to_owned(),
                            boundary.topic().to_owned(),
                            partition,
                        );
                        if old_tails.insert(key, tail).is_some() {
                            return Err(Error::Validation(
                                "Duplicate closed journal drain coordinate".into(),
                            ));
                        }
                    }
                }
            }
            let target_groups = new.iter().map(|b| b.group_name().to_owned()).collect();
            ConsumerPoisonReceiptStore::verify_global_rebind_receipts_on(
                &txn,
                &old_tails,
                &target_groups,
            )
            .await
            .map_err(|error| Error::Validation(error.to_string()))?;
            let current_source = target
                .verify_offline_contract_source_drain_on(&txn, target.broker.route_fingerprint())
                .await?;
            let transition = PostgresJournalTransport::verify_closed_successor_on(
                &txn,
                self.broker.route_fingerprint(),
                target.broker.route_fingerprint(),
            )
            .await?;
            PostgresJournalTransport::verify_completion_boundaries(
                &txn,
                self.broker.route_fingerprint(),
                &old,
                old_required_groups
                    .get(rustok_iggy::MODULE_BUILD_TOPIC)
                    .is_some_and(|groups| groups.iter().any(|group| group != JOURNAL_MODULE_GROUP)),
            )
            .await?;
            if transition.get("evidence") != Some(&saved)
                || transition.get("operator_id") != Some(&serde_json::json!(operator))
                || source != &current_source
                || saved.get("old_groups") != Some(&serde_json::to_value(&old)?)
                || saved.get("target_groups") != Some(&serde_json::to_value(&new)?)
                || saved.get("owner_pairs") != Some(&serde_json::json!(owner_pairs))
            {
                return Err(Error::Validation(
                    "Closed successor evidence changed".into(),
                ));
            }
            let (old_after, new_after) =
                tokio::time::timeout(std::time::Duration::from_secs(30), async {
                    tokio::try_join!(
                        PostgresJournalTransport::observe_offline_journal_groups(
                            &self.broker,
                            old_required_groups,
                            false
                        ),
                        PostgresJournalTransport::observe_offline_journal_groups(
                            &target.broker,
                            target_required_groups,
                            true
                        ),
                    )
                })
                .await
                .map_err(|_| {
                    Error::Validation("Closed successor broker re-observation timed out".into())
                })??;
            if old_after != old
                || new_after != new
                || PostgresJournalTransport::verify_closed_successor_on(
                    &txn,
                    self.broker.route_fingerprint(),
                    target.broker.route_fingerprint(),
                )
                .await?
                    != transition
            {
                return Err(Error::Validation(
                    "Closed successor changed under maintenance fences".into(),
                ));
            }
            if let Some((observation_id, release_operator)) = release {
                if transition.get("observation_id") != Some(&serde_json::json!(observation_id)) {
                    return Err(Error::Validation(
                        "Successor release references another observation".into(),
                    ));
                }
                for owner in &owners {
                    let predecessor = old
                        .iter()
                        .find(|b| {
                            b.topic() == owner.topic()
                                && b.group_name() == owner.predecessor_group()
                        })
                        .ok_or_else(|| {
                            Error::Validation("Closed predecessor boundary missing".into())
                        })?;
                    let successor = new
                        .iter()
                        .find(|b| {
                            b.topic() == owner.topic() && b.group_name() == owner.successor_group()
                        })
                        .ok_or_else(|| {
                            Error::Validation("Closed successor boundary missing".into())
                        })?;
                    owner
                        .release_closed_on(
                            &txn,
                            predecessor,
                            successor,
                            source,
                            operator,
                            release_operator,
                        )
                        .await?;
                }
                PostgresJournalTransport::release_closed_successor_on(
                    &txn,
                    self.broker.route_fingerprint(),
                    target.broker.route_fingerprint(),
                    observation_id,
                    release_operator,
                )
                .await?;
            }
            Ok(serde_json::json!({
                "transition": transition,
                "closed_successor_verified": true,
                "successor_activation_admitted": release.is_some(),
            }))
        }
        .await;
        match result {
            Ok(evidence) => {
                txn.commit().await?;
                Ok(evidence)
            }
            Err(error) => {
                txn.rollback().await?;
                Err(error)
            }
        }
    }

    /// Global standalone journal preflight, not source release. A single
    /// owner group drain cannot authorize rebinding the shared checkpoint.
    /// The deployment must keep every publisher, worker and administrator
    /// quiescent and supply the complete old/new required group inventories.
    /// Adopt an existing first-generation inventory only after full same-route
    /// owner, neutral receipt, WAL and host settlement. No route transition
    /// or admission reopening is performed.
    pub async fn adopt_historical_subscriptions(
        &self,
        db: &sea_orm::DatabaseConnection,
        required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: &[&dyn OfflineSubscriptionSettlement],
        operator: uuid::Uuid,
    ) -> rustok_core::Result<serde_json::Value> {
        use rustok_core::Error;
        use rustok_iggy::postgres_journal::{JOURNAL_MODULE_GROUP, PostgresJournalTransport};
        use sea_orm::{ConnectionTrait, DatabaseBackend, TransactionTrait};
        use std::collections::{BTreeMap, BTreeSet};

        if operator.is_nil()
            || db.get_database_backend() != DatabaseBackend::Postgres
            || self.profile != EventDeliveryProfile::Iggy
        {
            return Err(Error::Validation(
                "Historical subscription adoption requires standalone Iggy and an operator".into(),
            ));
        }
        let observe = || async {
            tokio::time::timeout(
                std::time::Duration::from_secs(30),
                PostgresJournalTransport::observe_offline_journal_groups(
                    &self.broker,
                    required_groups,
                    false,
                ),
            )
            .await
            .map_err(|_| {
                Error::Validation("Historical subscription observation timed out".into())
            })?
        };
        let boundaries = observe().await?;
        let expected: BTreeSet<_> = boundaries
            .iter()
            .filter(|boundary| boundary.group_name() != JOURNAL_MODULE_GROUP)
            .map(|boundary| (boundary.topic(), boundary.group_name()))
            .collect();
        let claimed: Vec<_> = owners
            .iter()
            .map(|owner| (owner.subscription_topic(), owner.group()))
            .collect();
        require_historical_owner_inventory(&expected, required_groups, &claimed)?;
        let mut owners = owners.to_vec();
        owners.sort_by(|a, b| {
            (a.subscription_topic(), a.group()).cmp(&(b.subscription_topic(), b.group()))
        });
        let route = self.broker.route_fingerprint();
        let txn = db.begin().await?;
        let result = async {
            txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED").await?;
            txn.execute_unprepared("SET LOCAL row_security = off").await?;
            txn.execute_unprepared("SET LOCAL lock_timeout = '5s'").await?;
            for owner in owners {
                let boundary = boundaries.iter()
                    .find(|b| b.topic() == owner.subscription_topic() && b.group_name() == owner.group())
                    .ok_or_else(|| Error::Validation("Missing historical owner boundary".into()))?;
                owner.verify_adoption_on(&txn, boundary).await?;
            }

            let mut tails = BTreeMap::new();
            let groups = boundaries.iter().map(|b| b.group_name().to_owned()).collect();
            for boundary in &boundaries {
                for (&partition, &tail) in boundary.offsets() {
                    if let Some(tail) = tail {
                        let key = (boundary.group_name().to_owned(), boundary.stream().to_owned(),
                            boundary.topic().to_owned(), partition);
                        if tails.insert(key, tail).is_some() {
                            return Err(Error::Validation("Duplicate historical drain coordinate".into()));
                        }
                    }
                }
            }
            // There is no predecessor/target transfer here. Every neutral
            // receipt must be terminal and covered by the same live route.
            rustok_iggy_connector::migrations::ConsumerPoisonReceiptStore::verify_released_rebind_receipts_on(
                &txn, &BTreeMap::new(), &tails, &groups,
            ).await.map_err(|error| Error::Validation(error.to_string()))?;
            let source = self.verify_offline_contract_source_drain_on(&txn, route).await?;
            let wal = PostgresJournalTransport::verify_offline_route_rebind_readiness_on(
                &txn, route, &boundaries, required_groups,
            ).await?;
            if source.get("wal") != Some(&wal) || observe().await? != boundaries
                || PostgresJournalTransport::verify_offline_wal_drain_on(&txn, route).await? != wal
            {
                return Err(Error::Validation("Historical adoption evidence changed during settlement".into()));
            }
            PostgresJournalTransport::record_historical_subscription_inventory_on(
                &txn, route, operator, &boundaries, required_groups,
            ).await?;
            Ok(serde_json::json!({
                "kind": "historical_subscription_adoption",
                "route": route,
                "operator_id": operator,
                "boundaries": boundaries,
                "source": source,
                "admission_reopened": false,
            }))
        }.await;
        match result {
            Ok(evidence) => {
                txn.commit().await?;
                Ok(evidence)
            }
            Err(error) => match txn.rollback().await {
                Ok(()) => Err(error),
                Err(cleanup) => Err(Error::External(format!(
                    "{error}; adoption rollback failed: {cleanup}"
                ))),
            },
        }
    }

    pub async fn verify_journal_source_rebind_readiness(
        &self,
        db: &sea_orm::DatabaseConnection,
        target: &Self,
        old_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        target_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: &[&dyn OfflineOwnerRouteSettlement],
    ) -> rustok_core::Result<serde_json::Value> {
        self.observe_journal_source_rebind(
            db,
            target,
            old_required_groups,
            target_required_groups,
            owners,
            None,
        )
        .await
    }

    /// Record freshly checked, immutable audit evidence under the same owner
    /// fences. A retained observation never authorizes checkpoint mutation.
    pub async fn record_journal_source_rebind_observation(
        &self,
        db: &sea_orm::DatabaseConnection,
        target: &Self,
        old_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        target_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: &[&dyn OfflineOwnerRouteSettlement],
        observation_id: uuid::Uuid,
        operator_id: uuid::Uuid,
    ) -> rustok_core::Result<serde_json::Value> {
        if observation_id.is_nil() || operator_id.is_nil() {
            return Err(rustok_core::Error::Validation(
                "Invalid journal observation or operator identity".into(),
            ));
        }
        self.observe_journal_source_rebind(
            db,
            target,
            old_required_groups,
            target_required_groups,
            owners,
            Some((observation_id, operator_id, false)),
        )
        .await
    }

    /// First closed handover only. No successor runtime is activated.
    pub async fn commit_closed_journal_rebind(
        &self,
        db: &sea_orm::DatabaseConnection,
        target: &Self,
        old_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        target_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: &[&dyn OfflineOwnerRouteSettlement],
        observation_id: uuid::Uuid,
        operator_id: uuid::Uuid,
    ) -> rustok_core::Result<serde_json::Value> {
        if observation_id.is_nil() || operator_id.is_nil() {
            return Err(rustok_core::Error::Validation(
                "Invalid journal transition identity".into(),
            ));
        }
        self.observe_journal_source_rebind(
            db,
            target,
            old_required_groups,
            target_required_groups,
            owners,
            Some((observation_id, operator_id, true)),
        )
        .await
    }

    async fn observe_journal_source_rebind(
        &self,
        db: &sea_orm::DatabaseConnection,
        target: &Self,
        old_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        target_required_groups: &std::collections::BTreeMap<String, Vec<String>>,
        owners: &[&dyn OfflineOwnerRouteSettlement],
        record: Option<(uuid::Uuid, uuid::Uuid, bool)>,
    ) -> rustok_core::Result<serde_json::Value> {
        use rustok_iggy::postgres_journal::PostgresJournalTransport;
        use sea_orm::{ConnectionTrait, DatabaseBackend, TransactionTrait};
        if db.get_database_backend() != DatabaseBackend::Postgres
            || self.profile != EventDeliveryProfile::Iggy
            || target.profile != self.profile
            || self.broker.route_fingerprint() == target.broker.route_fingerprint()
        {
            return Err(rustok_core::Error::Validation(
                "Standalone journal rebind preflight requires distinct routes and the Iggy profile"
                    .into(),
            ));
        }
        let old = PostgresJournalTransport::observe_offline_journal_groups(
            &self.broker,
            old_required_groups,
            false,
        )
        .await?;
        let new = PostgresJournalTransport::observe_offline_journal_groups(
            &target.broker,
            target_required_groups,
            true,
        )
        .await?;
        let old_keys = old
            .iter()
            .map(|b| (b.topic().to_owned(), b.group_name().to_owned()))
            .collect();
        let new_keys = new
            .iter()
            .map(|b| (b.topic().to_owned(), b.group_name().to_owned()))
            .collect();
        require_owner_inventory(&old_keys, &new_keys, owners)?;
        let mut owners = owners.to_vec();
        owners.sort_by(|a, b| {
            (a.topic(), a.predecessor_group()).cmp(&(b.topic(), b.predecessor_group()))
        });
        let txn = db.begin().await?;
        let result = async {
            txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                .await?;
            // Every global SQL scan must fail rather than silently apply a
            // tenant RLS filter. Keep the setting local to maintenance.
            txn.execute_unprepared("SET LOCAL row_security = off")
                .await?;
            // Owner locks first, before the global neutral receipt and
            // journal locks. All checks share this transaction.
            let mut owner_pairs = Vec::with_capacity(owners.len());
            for owner in &owners {
                let predecessor = old
                    .iter()
                    .find(|b| {
                        b.topic() == owner.topic() && b.group_name() == owner.predecessor_group()
                    })
                    .ok_or_else(|| {
                        rustok_core::Error::Validation("Missing predecessor owner boundary".into())
                    })?;
                let successor = new
                    .iter()
                    .find(|b| {
                        b.topic() == owner.topic() && b.group_name() == owner.successor_group()
                    })
                    .ok_or_else(|| {
                        rustok_core::Error::Validation("Missing successor owner boundary".into())
                    })?;
                owner.verify_on(&txn, predecessor, successor).await?;
                owner_pairs.push(serde_json::json!({
                    "topic": owner.topic(),
                    "predecessor_group": owner.predecessor_group(),
                    "successor_group": owner.successor_group(),
                }));
            }
            // Neutral receipt identities are global, not journal-route
            // scoped. Check every retained decision, not just the host or
            // Social Graph group, before any future route release.
            use rustok_iggy_connector::migrations::ConsumerPoisonReceiptStore;
            ConsumerPoisonReceiptStore::lock_receipts_for_offline_reconciliation_on(&txn)
                .await
                .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
            let mut old_tails = std::collections::BTreeMap::new();
            for boundary in &old {
                for (&partition, &tail) in boundary.offsets() {
                    if let Some(tail) = tail {
                        let key = (
                            boundary.group_name().to_owned(),
                            boundary.stream().to_owned(),
                            boundary.topic().to_owned(),
                            partition,
                        );
                        if old_tails.insert(key, tail).is_some() {
                            return Err(rustok_core::Error::Validation(
                                "Duplicate journal drain coordinate".into(),
                            ));
                        }
                    }
                }
            }
            let target_groups = new
                .iter()
                .map(|boundary| boundary.group_name().to_owned())
                .collect();
            ConsumerPoisonReceiptStore::verify_global_rebind_receipts_on(
                &txn,
                &old_tails,
                &target_groups,
            )
            .await
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
            let source = self
                .verify_offline_contract_source_drain_on(&txn, self.broker.route_fingerprint())
                .await?;
            let wal = PostgresJournalTransport::verify_offline_route_rebind_readiness_on(
                &txn,
                self.broker.route_fingerprint(),
                &old,
                old_required_groups,
            )
            .await?;
            if source.get("wal") != Some(&wal) {
                return Err(rustok_core::Error::Validation(
                    "Journal WAL boundary changed during global preflight".into(),
                ));
            }
            // Re-observe both complete broker inventories under the SQL
            // fences. Owner checks never call the broker; only this offline
            // Events composition does. Bound the external wait so a failed
            // observer cannot indefinitely retain the maintenance locks.
            let (old_after, new_after) =
                tokio::time::timeout(std::time::Duration::from_secs(30), async {
                    tokio::try_join!(
                        PostgresJournalTransport::observe_offline_journal_groups(
                            &self.broker,
                            old_required_groups,
                            false,
                        ),
                        PostgresJournalTransport::observe_offline_journal_groups(
                            &target.broker,
                            target_required_groups,
                            true,
                        ),
                    )
                })
                .await
                .map_err(|_| {
                    rustok_core::Error::Validation(
                        "Journal broker re-observation timed out under settlement fences".into(),
                    )
                })??;
            if old_after != old || new_after != new {
                return Err(rustok_core::Error::Validation(
                    "Journal broker inventory or boundary changed during global preflight".into(),
                ));
            }
            // A replication slot is external to relation locking. Check
            // its stopped state and exact WAL boundary again after broker I/O.
            let wal_after = PostgresJournalTransport::verify_offline_wal_drain_on(
                &txn,
                self.broker.route_fingerprint(),
            )
            .await?;
            if wal_after != wal {
                return Err(rustok_core::Error::Validation(
                    "Journal WAL boundary changed during broker re-observation".into(),
                ));
            }
            let evidence = serde_json::json!({
                "kind": "offline_journal_rebind_observation_v1",
                "source": source,
                "old_route": self.broker.route_fingerprint(),
                "target_route": target.broker.route_fingerprint(),
                "old_groups": old,
                "target_groups": new,
                "owner_pairs": owner_pairs,
            });
            if let Some((observation_id, operator_id, commit_closed)) = record {
                if commit_closed {
                    // The original owner fences remain held. Commit closed
                    // namespace bindings in the same deterministic order
                    // before moving the shared checkpoint. Any refusal
                    // rolls back every owner's writes and the observation.
                    for owner in &owners {
                        let predecessor = old
                            .iter()
                            .find(|b| {
                                b.topic() == owner.topic()
                                    && b.group_name() == owner.predecessor_group()
                            })
                            .ok_or_else(|| {
                                rustok_core::Error::Validation(
                                    "Missing predecessor owner boundary".into(),
                                )
                            })?;
                        let successor = new
                            .iter()
                            .find(|b| {
                                b.topic() == owner.topic()
                                    && b.group_name() == owner.successor_group()
                            })
                            .ok_or_else(|| {
                                rustok_core::Error::Validation(
                                    "Missing successor owner boundary".into(),
                                )
                            })?;
                        owner
                            .commit_closed_on(
                                &txn,
                                predecessor,
                                successor,
                                evidence.get("source").ok_or_else(|| {
                                    rustok_core::Error::Validation(
                                        "Missing source settlement evidence".into(),
                                    )
                                })?,
                                operator_id,
                            )
                            .await?;
                    }
                    PostgresJournalTransport::commit_closed_first_rebind_on(
                        &txn,
                        observation_id,
                        operator_id,
                        self.broker.route_fingerprint(),
                        target.broker.route_fingerprint(),
                        &evidence,
                    )
                    .await?;
                } else {
                    PostgresJournalTransport::record_offline_rebind_observation_on(
                        &txn,
                        observation_id,
                        operator_id,
                        &evidence,
                    )
                    .await?;
                }
                Ok(serde_json::json!({
                    "observation_id": observation_id,
                    "operator_id": operator_id,
                    "evidence": evidence,
                    "authorizes_rebind": false,
                    "closed_rebind_committed": commit_closed,
                    "successor_activation_admitted": false,
                }))
            } else {
                Ok(evidence)
            }
        }
        .await;
        match result {
            Ok(evidence) => {
                txn.commit().await?;
                Ok(evidence)
            }
            Err(error) => {
                txn.rollback().await?;
                Err(error)
            }
        }
    }

    pub async fn shutdown(&self) -> rustok_core::Result<()> {
        self.broker.shutdown().await
    }
}

#[cfg(feature = "iggy-worker")]
#[derive(Clone)]
pub struct IggyConsumerRuntime {
    transport: Arc<IggyTransport>,
    journal_db: Option<sea_orm::DatabaseConnection>,
}

#[cfg(feature = "iggy-worker")]
impl IggyConsumerRuntime {
    pub fn new(transport: Arc<IggyTransport>) -> Self {
        Self {
            transport,
            journal_db: None,
        }
    }

    pub fn new_journal(transport: Arc<IggyTransport>, db: sea_orm::DatabaseConnection) -> Self {
        Self {
            transport,
            journal_db: Some(db),
        }
    }

    /// Independent hosts resolve their cursor through Events, not from the
    /// absence of a journal alone. A retired journal must never turn into
    /// permission to join the old broker as an unfenced legacy consumer.
    #[cfg(feature = "profile-read")]
    pub async fn for_database(
        db: sea_orm::DatabaseConnection,
        transport: Arc<IggyTransport>,
    ) -> rustok_core::Result<Self> {
        use rustok_iggy::postgres_journal::PostgresEventJournal;
        // Match the Events publisher's bound-journal precedence. An
        // incomplete binding fails here rather than selecting a fallback.
        if PostgresEventJournal::from_bound_checkpoint(&db)
            .await?
            .is_some()
        {
            return Ok(Self::new_journal(transport, db));
        }
        let profile = crate::desired_profile(&db, EventDeliveryProfile::Outbox)
            .await
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
        if profile != EventDeliveryProfile::OutboxIggy
            || PostgresEventJournal::is_retired(&db).await?
        {
            return Err(rustok_core::Error::Validation(format!(
                "Events profile '{}' has no admitted independent Iggy consumer route",
                profile.as_str(),
            )));
        }
        transport.verify_admitted_route().await?;
        Ok(Self::new(transport))
    }

    pub async fn open_contract_consumer(
        &self,
        group: &str,
        topic: &str,
        stop: &tokio::sync::watch::Receiver<bool>,
    ) -> std::result::Result<Option<ContractConsumer>, ConsumerOpenError<rustok_core::Error>> {
        use rustok_iggy::postgres_journal::PostgresJournalTransport;
        if !rustok_runtime::may_admit_next_worker_operation(stop) {
            return Ok(None);
        }
        let generation = match &self.journal_db {
            Some(db) => Some(
                PostgresJournalTransport::verify_consumer_group_route(
                    db,
                    &self.transport,
                    group,
                    topic,
                )
                .await
                .map_err(ConsumerOpenError::Open)?,
            ),
            None => None,
        };
        let opened = open_iggy_consumer(
            stop,
            || {
                self.transport
                    .open_persistent_contract_consumer_group(group, topic)
            },
            |consumer| async move { consumer.shutdown().await },
        )
        .await?;
        let Some(cursor) = opened else {
            return Ok(None);
        };
        let checked = if let (Some(db), Some(expected)) = (&self.journal_db, generation) {
            PostgresJournalTransport::verify_consumer_group_route(db, &self.transport, group, topic)
                .await
                .and_then(|actual| {
                    if actual == expected {
                        Ok(())
                    } else {
                        Err(rustok_core::Error::Validation(
                            "Iggy consumer generation changed while joining".into(),
                        ))
                    }
                })
        } else {
            Ok(())
        };
        // Route revalidation is asynchronous too. Do not return an admitted
        // cursor if shutdown began during that final check.
        let Some(cursor) =
            finish_contract_consumer_admission(cursor, stop, checked, |cursor| async move {
                cursor.shutdown().await
            })
            .await?
        else {
            return Ok(None);
        };
        let journal = self.journal_db.clone().zip(generation);
        Ok(Some(ContractConsumer::new(
            cursor,
            Arc::clone(&self.transport),
            group.to_owned(),
            journal,
        )))
    }

    pub(crate) fn observer_config(&self) -> &IggyConfig {
        self.transport.config()
    }

    /// Read-only diagnostic connection. Does not start a broker or join
    /// the consumer group, and never mutates offsets.
    pub async fn open_position_observer(
        &self,
        group: &str,
        topic: &str,
    ) -> std::result::Result<
        rustok_iggy::IggyConsumerPositionObserver,
        rustok_iggy::ConsumerPositionError,
    > {
        rustok_iggy::IggyConsumerPositionObserver::connect(self.observer_config(), group, topic)
            .await
    }

    async fn shutdown(&self) -> rustok_core::Result<()> {
        self.transport.shutdown().await
    }
}

#[derive(Clone)]
pub struct EventRuntime {
    pub delivery_profile: EventDeliveryProfile,
    #[cfg(feature = "iggy-worker")]
    pub iggy_mode: Option<rustok_iggy::config::IggyMode>,
    /// Opaque Events-owned broker authority for persistent contract cursors.
    #[cfg(feature = "iggy-worker")]
    pub iggy_consumer_runtime: Option<IggyConsumerRuntime>,
    pub transport: Arc<dyn EventTransport>,
    /// Events accepted by the configured transport are delivered to module listeners on this bus.
    /// This is deliberately separate from the outbound publisher bus to avoid relay-to-outbox loops.
    pub listener_bus: EventBus,
    #[cfg(feature = "outbox-worker")]
    pub relay_config: Option<RelayRuntimeConfig>,
    /// Present when delivered-event retention is enabled for this deployment.
    #[cfg(feature = "outbox-worker")]
    pub outbox_retention: Option<OutboxRetentionRuntimeConfig>,
    /// Shared command-receipt maintenance when the delivery path is standalone Iggy.
    pub owner_receipt_retention: Option<OwnerReceiptRetentionRuntimeConfig>,
    pub channel_capacity: usize,
    pub relay_fallback_active: bool,
}

/// The durable source admission a domain consumer must use. The module
/// chooses its own ingestion/retention policy by source semantics, not by a
/// broker brand or host delivery profile.
#[cfg(feature = "iggy-worker")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractConsumerSource {
    Journal,
    HistoricalRelay,
}

#[cfg(feature = "iggy-worker")]
fn select_contract_consumer_source(
    profile: EventDeliveryProfile,
    reliability: ReliabilityLevel,
    journal: Option<bool>,
    fallback: bool,
) -> rustok_core::Result<ContractConsumerSource> {
    if fallback {
        return Err(rustok_core::Error::Validation(
            "Persistent Events contract delivery is unavailable on a degraded route".into(),
        ));
    }
    let source = match profile {
        EventDeliveryProfile::Outbox => {
            return Err(rustok_core::Error::Validation(
                "Selected Events route does not provide persistent contract consumers".into(),
            ));
        }
        EventDeliveryProfile::OutboxIggy => ContractConsumerSource::HistoricalRelay,
        EventDeliveryProfile::Iggy => ContractConsumerSource::Journal,
    };
    if !profile.worker_is_compiled() {
        return Err(rustok_core::Error::Validation(
            "Persistent Events contract consumer is unavailable in this build".into(),
        ));
    }
    let journal = journal.ok_or_else(|| {
        rustok_core::Error::External(
            "Persistent Events contract consumer runtime is unavailable".into(),
        )
    })?;
    let expected = match source {
        ContractConsumerSource::Journal => ReliabilityLevel::Streaming,
        ContractConsumerSource::HistoricalRelay => ReliabilityLevel::Outbox,
    };
    if journal != (source == ContractConsumerSource::Journal) || reliability != expected {
        return Err(rustok_core::Error::Validation(
            "Persistent Events contract consumer source does not match the admitted delivery route"
                .into(),
        ));
    }
    Ok(source)
}

impl EventRuntime {
    #[cfg(feature = "iggy-worker")]
    pub fn external_iggy_settings_changed(&self, desired: &IggyConfig) -> bool {
        self.iggy_consumer_runtime
            .as_ref()
            .is_some_and(|runtime| runtime.transport.config().external != desired.external)
    }

    /// Prepare a reverse cutover using the broker attached to the admitted
    /// journal runtime. The profile commit still revalidates the proof.
    #[cfg(feature = "profile-control")]
    pub async fn prepare_iggy_retirement(
        &self,
        db: &DatabaseConnection,
        settings: &crate::IggyJournalSettings,
        groups: std::collections::BTreeMap<String, Vec<String>>,
    ) -> rustok_core::Result<(
        rustok_iggy::postgres_journal::PostgresJournalTransport,
        rustok_iggy::postgres_journal::JournalRetirement,
    )> {
        let runtime = self
            .iggy_consumer_runtime
            .as_ref()
            .filter(|runtime| {
                self.delivery_profile == EventDeliveryProfile::Iggy && runtime.journal_db.is_some()
            })
            .ok_or_else(|| {
                rustok_core::Error::Validation(
                    "Run the reverse cutover on an active Iggy host".into(),
                )
            })?;
        crate::profile_control::prepare_iggy_retirement(db, settings, &runtime.transport, groups)
            .await
    }

    /// Refuse an unavailable, degraded or inconsistent persistent consumer
    /// route before a domain worker performs retention/admission side effects.
    #[cfg(feature = "iggy-worker")]
    pub fn contract_consumer_source(&self) -> rustok_core::Result<ContractConsumerSource> {
        select_contract_consumer_source(
            self.delivery_profile,
            self.transport.reliability_level(),
            self.iggy_consumer_runtime
                .as_ref()
                .map(|runtime| runtime.journal_db.is_some()),
            self.relay_fallback_active,
        )
    }

    /// Observe the route of the transport used to open contract cursors.
    /// This is not a broker-issued incarnation lease or replay floor.
    #[cfg(feature = "iggy-worker")]
    pub async fn verified_contract_consumer_route(&self) -> rustok_core::Result<String> {
        self.contract_consumer_source()?;
        let runtime = self.iggy_consumer_runtime.as_ref().ok_or_else(|| {
            rustok_core::Error::External("Events Iggy consumer runtime is unavailable".into())
        })?;
        runtime.transport.verify_admitted_route().await?;
        Ok(runtime.transport.admitted_route_fingerprint().to_owned())
    }

    #[cfg(feature = "iggy-worker")]
    pub async fn open_contract_consumer(
        &self,
        group: &str,
        topic: &str,
        stop: &tokio::sync::watch::Receiver<bool>,
    ) -> std::result::Result<Option<ContractConsumer>, ConsumerOpenError<rustok_core::Error>> {
        self.contract_consumer_source()
            .map_err(ConsumerOpenError::Open)?;
        let Some(runtime) = self.iggy_consumer_runtime.as_ref() else {
            return Err(ConsumerOpenError::Open(rustok_core::Error::External(
                "Events Iggy consumer runtime is unavailable"
                    .to_string()
                    .into(),
            )));
        };
        runtime.open_contract_consumer(group, topic, stop).await
    }

    /// Read-only broker observation for a stopped contract group. The caller
    /// still owns producer/worker quiescence and durable SQL obligations.
    #[cfg(feature = "iggy-worker")]
    pub async fn verify_paused_contract_group_drain(
        &self,
        group: &str,
        topic: &str,
    ) -> rustok_core::Result<rustok_iggy::IggyCutoverBoundary> {
        let runtime = self.iggy_consumer_runtime.as_ref().ok_or_else(|| {
            rustok_core::Error::External("Events Iggy consumer runtime is unavailable".into())
        })?;
        runtime
            .transport
            .verify_paused_group_drain(group, topic)
            .await
    }

    /// Verify the SQL source of this runtime under the caller's maintenance
    /// transaction. This is not a profile change or permission to retire a
    /// journal; historical Outbox-Iggy and standalone Iggy use their owners.
    #[cfg(feature = "iggy-worker")]
    pub async fn verify_offline_contract_source_drain_on(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        route: &str,
    ) -> rustok_core::Result<serde_json::Value> {
        let runtime = self.iggy_consumer_runtime.as_ref().ok_or_else(|| {
            rustok_core::Error::External("Events Iggy consumer runtime is unavailable".into())
        })?;
        if self.relay_fallback_active || runtime.transport.admitted_route_fingerprint() != route {
            return Err(rustok_core::Error::Validation(
                "Events offline drain route mismatch".into(),
            ));
        }
        verify_offline_source_settlement_on(txn, route, self.delivery_profile).await
    }

    #[cfg(feature = "iggy-worker")]
    pub async fn shutdown_transport(&self) -> rustok_core::Result<()> {
        match self.iggy_consumer_runtime.as_ref() {
            Some(runtime) => runtime.shutdown().await,
            None => Ok(()),
        }
    }

    /// Compatibility for callers of the historical broker-specific API.
    #[cfg(feature = "iggy-worker")]
    pub async fn shutdown_iggy(&self) -> rustok_core::Result<()> {
        self.shutdown_transport().await
    }

    #[cfg(feature = "outbox-publisher")]
    pub fn outbox_queue_observer(
        &self,
        db: &sea_orm::DatabaseConnection,
    ) -> Option<crate::OutboxQueueObserver> {
        crate::OutboxQueueObserver::for_transport(db, self.transport.as_ref())
    }

    pub async fn check_transport_readiness(
        &self,
        #[cfg(feature = "iggy-worker")] publisher: Option<&IggyJournalPublisherConfig>,
    ) -> std::result::Result<(), String> {
        if self.relay_fallback_active {
            return Err(
                "event relay target is degraded: fallback-to-memory mode is active".to_string(),
            );
        }
        if !self.delivery_profile.worker_is_compiled() {
            return Err(format!(
                "Events delivery profile '{}' is not supported by this worker build",
                self.delivery_profile.as_str()
            ));
        }

        #[cfg(feature = "iggy-worker")]
        if self.delivery_profile == EventDeliveryProfile::Iggy {
            let publisher =
                publisher.ok_or_else(|| "Iggy journal is not initialized".to_string())?;
            return crate::check_iggy_publisher_readiness(
                &publisher.transport,
                &publisher.replication,
                &publisher.broker,
            )
            .await;
        }
        Ok(())
    }
}

/// Wait for a cancellation-safe consumer receive, never for a handler or ACK.
/// The outer option denotes stop; the receive result (including idle or
/// transport errors) is preserved while admission remains open.
#[cfg(feature = "iggy-worker")]
pub async fn receive_delivery_until_stop<T>(
    stop: &mut tokio::sync::watch::Receiver<bool>,
    receive: impl std::future::Future<Output = T>,
) -> Option<T> {
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        return None;
    }
    let result = tokio::select! {
        biased;
        _ = stop.wait_for(|stopped| *stopped) => return None,
        result = receive => result,
    };
    rustok_runtime::may_admit_next_worker_operation(stop).then_some(result)
}

/// Terminal consumer outcome, independent of the cursor close result.
/// A stop during retry is not a processing failure; a failure must not
/// disappear merely because shutdown was requested afterwards.
#[cfg(feature = "iggy-worker")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumerLoopExit {
    Stopped,
    Failed(&'static str),
}

/// Settle the cursor once and preserve the primary delivery failure, even
/// when closing the cursor succeeds or fails. The host joins this result.
#[cfg(feature = "iggy-worker")]
pub async fn finish_iggy_consumer<E>(
    worker: &'static str,
    exit: ConsumerLoopExit,
    close: impl std::future::Future<Output = std::result::Result<(), E>>,
) -> rustok_core::Result<()> {
    let close_failed = close.await.is_err();
    match exit {
        ConsumerLoopExit::Failed(code) => {
            if close_failed {
                tracing::error!(
                    worker,
                    error_code = code,
                    "Consumer cursor close also failed"
                );
            }
            Err(rustok_core::Error::External(
                format!("{worker}: {code}").into(),
            ))
        }
        ConsumerLoopExit::Stopped if close_failed => Err(rustok_core::Error::External(
            format!("{worker}: consumer group shutdown failed").into(),
        )),
        ConsumerLoopExit::Stopped => Ok(()),
    }
}

/// Distinguish startup failure from failure to close an unpublished cursor.
/// The host must record the latter as incomplete shutdown.
#[cfg(feature = "iggy-worker")]
#[derive(Debug, PartialEq, Eq)]
pub enum ConsumerOpenError<E> {
    Open(E),
    Close(E),
}

#[cfg(feature = "iggy-worker")]
impl<E: std::fmt::Display> std::fmt::Display for ConsumerOpenError<E> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(error) => write!(formatter, "consumer open failed: {error}"),
            Self::Close(error) => write!(formatter, "unpublished consumer close failed: {error}"),
        }
    }
}

/// Complete the post-open route check without losing cleanup failures.
/// A refused cursor is closed even when stop and validation failure coincide.
#[cfg(feature = "iggy-worker")]
async fn finish_contract_consumer_admission<T, CloseFuture>(
    cursor: T,
    stop: &tokio::sync::watch::Receiver<bool>,
    checked: rustok_core::Result<()>,
    close: impl FnOnce(T) -> CloseFuture,
) -> std::result::Result<Option<T>, ConsumerOpenError<rustok_core::Error>>
where
    CloseFuture: std::future::Future<Output = rustok_core::Result<()>>,
{
    match checked {
        Err(error) => match close(cursor).await {
            Ok(()) => Err(ConsumerOpenError::Open(error)),
            Err(cleanup) => Err(ConsumerOpenError::Close(rustok_core::Error::External(
                format!("{error}; failed to close refused Iggy cursor: {cleanup}").into(),
            ))),
        },
        Ok(()) if !rustok_runtime::may_admit_next_worker_operation(stop) => {
            close(cursor).await.map_err(ConsumerOpenError::Close)?;
            Ok(None)
        }
        Ok(()) => Ok(Some(cursor)),
    }
}

/// Open a consumer only while admission is open. Once admitted, opening
/// must settle: it can create broker membership or durable owner obligations.
/// If shutdown arrives during setup, close the unpublished consumer without
/// acknowledging any delivery. Neither open nor close errors are masked by
/// a concurrent stop. The caller still fences final worker publication.
#[cfg(feature = "iggy-worker")]
pub async fn open_iggy_consumer<T, E, Open, Close, OpenFuture, CloseFuture>(
    stop: &tokio::sync::watch::Receiver<bool>,
    open: Open,
    close: Close,
) -> std::result::Result<Option<T>, ConsumerOpenError<E>>
where
    Open: FnOnce() -> OpenFuture,
    OpenFuture: std::future::Future<Output = std::result::Result<T, E>>,
    Close: FnOnce(T) -> CloseFuture,
    CloseFuture: std::future::Future<Output = std::result::Result<(), E>>,
{
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        return Ok(None);
    }
    let consumer = open().await.map_err(ConsumerOpenError::Open)?;
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        close(consumer).await.map_err(ConsumerOpenError::Close)?;
        return Ok(None);
    }
    Ok(Some(consumer))
}

/// Distinguish connector setup from compensating close failures. The host
/// must record an incomplete shutdown when a close cannot be proven.
#[cfg(feature = "iggy-worker")]
#[derive(Debug)]
pub enum IggyTransportOpenError {
    Open(rustok_core::Error),
    /// Admission itself acquired a resource and its compensation failed.
    InitializationCleanupFailed {
        primary: rustok_core::Error,
        cleanup: rustok_core::Error,
    },
    InitializationCleanupTimedOut {
        primary: rustok_core::Error,
    },
    CleanupFailed(rustok_core::Error),
    CleanupTimedOut,
}

#[cfg(feature = "iggy-worker")]
impl From<rustok_iggy::TransportInitializationError> for IggyTransportOpenError {
    fn from(error: rustok_iggy::TransportInitializationError) -> Self {
        use rustok_iggy::TransportInitializationError;
        match error {
            TransportInitializationError::Open(error) => Self::Open(error),
            TransportInitializationError::CleanupFailed { primary, cleanup } => {
                Self::InitializationCleanupFailed { primary, cleanup }
            }
            TransportInitializationError::CleanupTimedOut { primary } => {
                Self::InitializationCleanupTimedOut { primary }
            }
        }
    }
}

#[cfg(feature = "iggy-worker")]
impl std::fmt::Display for IggyTransportOpenError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(error) => write!(formatter, "Iggy transport open failed: {error}"),
            Self::InitializationCleanupFailed { primary, cleanup } => write!(
                formatter,
                "Iggy transport open failed: {primary}; unpublished transport close failed: {cleanup}"
            ),
            Self::InitializationCleanupTimedOut { primary } => write!(
                formatter,
                "Iggy transport open failed: {primary}; unpublished transport close exceeded startup cleanup grace"
            ),
            Self::CleanupFailed(error) => {
                write!(
                    formatter,
                    "unpublished Iggy transport close failed: {error}"
                )
            }
            Self::CleanupTimedOut => formatter
                .write_str("unpublished Iggy transport close exceeded startup cleanup grace"),
        }
    }
}

#[cfg(feature = "iggy-worker")]
impl std::error::Error for IggyTransportOpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Open(error) | Self::CleanupFailed(error) => Some(error),
            Self::InitializationCleanupFailed { primary, .. }
            | Self::InitializationCleanupTimedOut { primary } => Some(primary),
            Self::CleanupTimedOut => None,
        }
    }
}

#[cfg(feature = "iggy-worker")]
const IGGY_STARTUP_CLEANUP_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Close only through the Events connector boundary. Host lifecycle may
/// impose its own shutdown deadline around this operation.
#[cfg(feature = "iggy-worker")]
pub async fn close_iggy_transport(transport: &IggyTransport) -> rustok_core::Result<()> {
    transport.shutdown().await
}

#[cfg(feature = "iggy-worker")]
async fn settle_unpublished_iggy_close(
    close: impl std::future::Future<Output = rustok_core::Result<()>>,
    grace: std::time::Duration,
) -> std::result::Result<(), IggyTransportOpenError> {
    match tokio::time::timeout(grace, close).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(IggyTransportOpenError::CleanupFailed(error)),
        Err(_) => Err(IggyTransportOpenError::CleanupTimedOut),
    }
}

/// Admit connector creation only while admission is open. The admitted
/// operation must settle, even if stop arrives while opening. Preserve
/// cleanup failures separately from a clean stop.
#[cfg(feature = "iggy-worker")]
async fn open_admitted_iggy_transport<T, Open, Close, OpenFuture, CloseFuture>(
    stop: &tokio::sync::watch::Receiver<bool>,
    grace: std::time::Duration,
    open: Open,
    close: Close,
) -> std::result::Result<Option<T>, IggyTransportOpenError>
where
    Open: FnOnce() -> OpenFuture,
    OpenFuture: std::future::Future<Output = std::result::Result<T, IggyTransportOpenError>>,
    Close: FnOnce(T) -> CloseFuture,
    CloseFuture: std::future::Future<Output = rustok_core::Result<()>>,
{
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        return Ok(None);
    }
    let broker = open().await?;
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        settle_unpublished_iggy_close(close(broker), grace).await?;
        return Ok(None);
    }
    Ok(Some(broker))
}

/// Open the connector through Events and retain post-open cleanup evidence.
/// The serving host calls this under its tracked initialization task so setup
/// and compensation are never canceled by dropping a bootstrap waiter.
#[cfg(feature = "iggy-worker")]
pub async fn open_iggy_transport_with_cleanup_evidence(
    config: IggyConfig,
    stop: &tokio::sync::watch::Receiver<bool>,
) -> std::result::Result<Option<Arc<IggyTransport>>, IggyTransportOpenError> {
    open_admitted_iggy_transport(
        stop,
        IGGY_STARTUP_CLEANUP_GRACE,
        || async {
            IggyTransport::new_with_cleanup_evidence(config)
                .await
                .map(Arc::new)
                .map_err(IggyTransportOpenError::from)
        },
        |broker| async move { close_iggy_transport(&broker).await },
    )
    .await
}

/// Compatibility API for hosts that expect a core error. A failed close
/// must never be reported as a clean stopped connector.
#[cfg(feature = "iggy-worker")]
pub async fn open_iggy_transport(
    config: IggyConfig,
    stop: &tokio::sync::watch::Receiver<bool>,
) -> rustok_core::Result<Option<Arc<IggyTransport>>> {
    open_iggy_transport_with_cleanup_evidence(config, stop)
        .await
        .map_err(|error| match error {
            IggyTransportOpenError::Open(error) => error,
            cleanup => rustok_core::Error::External(cleanup.to_string()),
        })
}

/// Legacy best-effort compensation entrypoint. Serving hosts must use the
/// evidence-preserving admission or the fallible close operation above.
#[cfg(feature = "iggy-worker")]
pub async fn shutdown_unpublished_iggy(transport: Option<&Arc<IggyTransport>>) {
    let Some(transport) = transport else {
        return;
    };
    match settle_unpublished_iggy_close(close_iggy_transport(transport), IGGY_STARTUP_CLEANUP_GRACE)
        .await
    {
        Ok(()) => {}
        Err(
            IggyTransportOpenError::CleanupFailed(_)
            | IggyTransportOpenError::InitializationCleanupFailed { .. },
        ) => tracing::warn!(
            failure_code = "event_runtime_unpublished_iggy_shutdown_failed",
            "Failed to shut down unpublished Iggy transport"
        ),
        Err(
            IggyTransportOpenError::CleanupTimedOut
            | IggyTransportOpenError::InitializationCleanupTimedOut { .. },
        ) => tracing::warn!(
            failure_code = "event_runtime_unpublished_iggy_shutdown_timeout",
            "Unpublished Iggy transport shutdown exceeded startup cleanup grace"
        ),
        Err(IggyTransportOpenError::Open(_)) => tracing::warn!(
            failure_code = "event_runtime_unpublished_iggy_shutdown_failed",
            "Unexpected error closing unpublished Iggy transport"
        ),
    }
}

/// Compose the historical broker-only drain and its matching consumer from
/// the same target. This does not open a second connector or select a new
/// steady-state delivery profile.
#[cfg(feature = "profile-control")]
pub fn legacy_iggy_relay(
    db: &DatabaseConnection,
    broker: Arc<IggyTransport>,
    listeners: EventBus,
    decorate: impl Fn(Arc<dyn EventTransport>) -> Arc<dyn EventTransport> + Send + Sync + 'static,
) -> (OutboxRelay, IggyModuleDeliveryConfig) {
    let legacy_route = format!("server-iggy-fanout:{}", broker.admitted_route_fingerprint());
    let target = Arc::new(IggyBrokerDelivery::new(broker, "server-iggy-broker"));
    let route = target.delivery_route().to_owned();
    let relay = OutboxRelay::new_broker_only(db.clone(), target.clone()).with_delivery_route(route);
    let delivery = IggyModuleDeliveryConfig {
        db: db.clone(),
        route: IggyModuleDeliveryRoute::Outbox {
            target,
            legacy_route,
        },
        listeners,
        decorate: Arc::new(decorate),
    };
    (relay, delivery)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::events::MemoryTransport;

    fn runtime(profile: EventDeliveryProfile) -> EventRuntime {
        EventRuntime {
            delivery_profile: profile,
            #[cfg(feature = "iggy-worker")]
            iggy_mode: None,
            #[cfg(feature = "iggy-worker")]
            iggy_consumer_runtime: None,
            transport: Arc::new(MemoryTransport::with_capacity(8)),
            listener_bus: MemoryTransport::with_capacity(8).event_bus(),
            #[cfg(feature = "outbox-worker")]
            relay_config: None,
            #[cfg(feature = "outbox-worker")]
            outbox_retention: None,
            owner_receipt_retention: None,
            channel_capacity: 8,
            relay_fallback_active: false,
        }
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn receive_admission_preserves_idle_and_error_results() {
        let (_signal, mut stop) = tokio::sync::watch::channel(false);
        let idle: Option<Option<u32>> =
            receive_delivery_until_stop(&mut stop, async { None }).await;
        assert_eq!(idle, Some(None));
        let error =
            receive_delivery_until_stop(&mut stop, async { Err::<(), _>("receive failed") }).await;
        assert_eq!(error, Some(Err("receive failed")));
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn receive_admission_rechecks_stop_after_ready_delivery() {
        let (signal, mut stop) = tokio::sync::watch::channel(false);
        let received = receive_delivery_until_stop(&mut stop, async {
            signal.send(true).unwrap();
            42
        })
        .await;
        assert_eq!(received, None);
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn receive_admission_does_not_poll_after_stop_or_channel_close() {
        let (signal, mut stop) = tokio::sync::watch::channel(true);
        let received: Option<()> =
            receive_delivery_until_stop(&mut stop, async { panic!("receive after stop") }).await;
        assert_eq!(received, None);
        drop(signal);
        let (signal, mut stop) = tokio::sync::watch::channel(false);
        drop(signal);
        let received: Option<()> =
            receive_delivery_until_stop(&mut stop, async { panic!("receive after close") }).await;
        assert_eq!(received, None);
    }

    #[cfg(feature = "profile-control")]
    #[test]
    fn contract_consumer_source_requires_matching_writer_and_durable_route() {
        for (profile, reliability, journal, expected) in [
            (
                EventDeliveryProfile::Iggy,
                ReliabilityLevel::Streaming,
                true,
                ContractConsumerSource::Journal,
            ),
            (
                EventDeliveryProfile::OutboxIggy,
                ReliabilityLevel::Outbox,
                false,
                ContractConsumerSource::HistoricalRelay,
            ),
        ] {
            assert_eq!(
                select_contract_consumer_source(profile, reliability, Some(journal), false)
                    .unwrap(),
                expected
            );
            assert!(
                select_contract_consumer_source(profile, reliability, Some(!journal), false)
                    .is_err()
            );
            assert!(
                select_contract_consumer_source(
                    profile,
                    ReliabilityLevel::InMemory,
                    Some(journal),
                    false
                )
                .is_err()
            );
            assert!(select_contract_consumer_source(profile, reliability, None, false).is_err());
            assert!(
                select_contract_consumer_source(profile, reliability, Some(journal), true).is_err()
            );
        }
    }

    #[cfg(feature = "iggy-worker")]
    #[test]
    fn contract_consumer_source_rejects_local_missing_and_degraded_routes() {
        for profile in [
            EventDeliveryProfile::Outbox,
            EventDeliveryProfile::Iggy,
            EventDeliveryProfile::OutboxIggy,
        ] {
            let mut runtime = runtime(profile);
            assert!(runtime.contract_consumer_source().is_err());
            runtime.relay_fallback_active = true;
            assert!(
                runtime
                    .contract_consumer_source()
                    .unwrap_err()
                    .to_string()
                    .contains("degraded")
            );
        }
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn contract_consumer_open_fails_closed_without_events_runtime() {
        let runtime = runtime(EventDeliveryProfile::Outbox);
        let (_signal, stop) = tokio::sync::watch::channel(false);
        let result = runtime
            .open_contract_consumer("fixture-group", "fixture-topic", &stop)
            .await;
        assert!(matches!(result, Err(ConsumerOpenError::Open(_))));
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn consumer_exit_preserves_processing_failure_and_always_closes() {
        for close_failed in [false, true] {
            let closed = std::cell::Cell::new(false);
            let result = finish_iggy_consumer(
                "fixture",
                ConsumerLoopExit::Failed("delivery_failed"),
                async {
                    closed.set(true);
                    if close_failed { Err(()) } else { Ok(()) }
                },
            )
            .await;
            assert!(closed.get());
            assert!(result.unwrap_err().to_string().contains("delivery_failed"));
        }
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn consumer_stop_requires_successful_cursor_close() {
        assert!(
            finish_iggy_consumer("fixture", ConsumerLoopExit::Stopped, async {
                Ok::<(), ()>(())
            })
            .await
            .is_ok()
        );
        assert!(
            finish_iggy_consumer("fixture", ConsumerLoopExit::Stopped, async {
                Err::<(), ()>(())
            })
            .await
            .unwrap_err()
            .to_string()
            .contains("shutdown failed")
        );
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn consumer_open_rejects_stopped_or_closed_admission() {
        let (signal, stop) = tokio::sync::watch::channel(true);
        let result = open_iggy_consumer(
            &stop,
            || async { panic!("open after stop") },
            |_: ()| async { Ok::<(), &str>(()) },
        )
        .await;
        assert_eq!(result, Ok(None));
        drop(signal);
        let (signal, stop) = tokio::sync::watch::channel(false);
        drop(signal);
        let result = open_iggy_consumer(
            &stop,
            || async { panic!("open after channel close") },
            |_: ()| async { Ok::<(), &str>(()) },
        )
        .await;
        assert_eq!(result, Ok(None));
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn consumer_open_closes_unpublished_cursor_on_stop() {
        for close_failed in [false, true] {
            let (signal, stop) = tokio::sync::watch::channel(false);
            let closed = std::cell::Cell::new(false);
            let result = open_iggy_consumer(
                &stop,
                || async {
                    signal.send(true).unwrap();
                    Ok(42)
                },
                |cursor| {
                    let closed = &closed;
                    async move {
                        assert_eq!(cursor, 42);
                        closed.set(true);
                        if close_failed {
                            Err("close failed")
                        } else {
                            Ok(())
                        }
                    }
                },
            )
            .await;
            assert!(closed.get());
            assert_eq!(
                result,
                if close_failed {
                    Err(ConsumerOpenError::Close("close failed"))
                } else {
                    Ok(None)
                }
            );
        }
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn consumer_open_preserves_open_failure_and_live_cursor() {
        let (signal, stop) = tokio::sync::watch::channel(false);
        let result = open_iggy_consumer(
            &stop,
            || async { Ok(42) },
            |_: i32| async { panic!("close while admission is open") },
        )
        .await;
        assert_eq!(result, Ok::<_, ConsumerOpenError<&str>>(Some(42)));

        let result = open_iggy_consumer(
            &stop,
            || async {
                signal.send(true).unwrap();
                Err("open failed")
            },
            |_: i32| async { panic!("close after failed open") },
        )
        .await;
        assert_eq!(result, Err(ConsumerOpenError::Open("open failed")));
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn final_contract_admission_rechecks_shutdown_after_route_validation() {
        for close_failed in [false, true] {
            let (signal, stop) = tokio::sync::watch::channel(false);
            // The cursor is already open when route verification sees stop.
            signal.send(true).unwrap();
            let closed = std::cell::Cell::new(false);
            let result = finish_contract_consumer_admission(42, &stop, Ok(()), |cursor| {
                let closed = &closed;
                async move {
                    assert_eq!(cursor, 42);
                    closed.set(true);
                    if close_failed {
                        Err(rustok_core::Error::External("close failed".into()))
                    } else {
                        Ok(())
                    }
                }
            })
            .await;
            assert!(closed.get());
            if close_failed {
                assert!(matches!(result, Err(ConsumerOpenError::Close(_))));
            } else {
                assert!(matches!(result, Ok(None)));
            }
        }
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn final_contract_admission_preserves_route_and_cleanup_failures() {
        for close_failed in [false, true] {
            let (signal, stop) = tokio::sync::watch::channel(false);
            signal.send(true).unwrap();
            let result = finish_contract_consumer_admission(
                (),
                &stop,
                Err(rustok_core::Error::Validation("generation changed".into())),
                |_| async move {
                    if close_failed {
                        Err(rustok_core::Error::External("close failed".into()))
                    } else {
                        Ok(())
                    }
                },
            )
            .await;
            match result {
                Err(ConsumerOpenError::Close(error)) if close_failed => {
                    assert!(error.to_string().contains("generation changed"));
                    assert!(error.to_string().contains("close failed"));
                }
                Err(ConsumerOpenError::Open(error)) if !close_failed => {
                    assert!(error.to_string().contains("generation changed"));
                }
                other => panic!("unexpected admission result: {other:?}"),
            }
        }
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn final_contract_admission_returns_live_cursor_without_closing_it() {
        let (_signal, stop) = tokio::sync::watch::channel(false);
        let result = finish_contract_consumer_admission(42, &stop, Ok(()), |_| async {
            panic!("admitted cursor must not close")
        })
        .await;
        assert!(matches!(result, Ok(Some(42))));
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn iggy_transport_stop_after_open_preserves_cleanup_evidence() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        for mode in 0..3 {
            let (signal, stop) = tokio::sync::watch::channel(false);
            let closes = AtomicUsize::new(0);
            let result = open_admitted_iggy_transport(
                &stop,
                if mode == 2 {
                    std::time::Duration::ZERO
                } else {
                    std::time::Duration::from_secs(1)
                },
                || async {
                    signal.send_replace(true);
                    Ok(42)
                },
                |broker| {
                    assert_eq!(broker, 42);
                    closes.fetch_add(1, Ordering::SeqCst);
                    async move {
                        match mode {
                            0 => Ok(()),
                            1 => Err(rustok_core::Error::External("close refused".into())),
                            _ => std::future::pending().await,
                        }
                    }
                },
            )
            .await;
            assert_eq!(closes.load(Ordering::SeqCst), 1);
            match (mode, result) {
                (0, Ok(None)) => {}
                (1, Err(IggyTransportOpenError::CleanupFailed(error))) => {
                    assert!(error.to_string().contains("close refused"));
                }
                (2, Err(IggyTransportOpenError::CleanupTimedOut)) => {}
                (_, other) => panic!("unexpected connector result: {other:?}"),
            }
        }
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn iggy_transport_initialization_cleanup_failure_survives_concurrent_stop() {
        use rustok_iggy::TransportInitializationError;
        for timed_out in [false, true] {
            let (signal, stop) = tokio::sync::watch::channel(false);
            let primary = rustok_core::Error::External("topology refused".into());
            let failure = if timed_out {
                TransportInitializationError::CleanupTimedOut { primary }
            } else {
                TransportInitializationError::CleanupFailed {
                    primary,
                    cleanup: rustok_core::Error::External("close refused".into()),
                }
            };
            let result = open_admitted_iggy_transport(
                &stop,
                std::time::Duration::from_secs(1),
                || async {
                    signal.send_replace(true);
                    Err::<(), _>(IggyTransportOpenError::from(failure))
                },
                |_| async { panic!("failed initialization already attempted close") },
            )
            .await
            .unwrap_err();
            assert!(result.to_string().contains("topology refused"));
            assert!(result.to_string().contains("close"));
            match result {
                IggyTransportOpenError::InitializationCleanupTimedOut { .. } if timed_out => {}
                IggyTransportOpenError::InitializationCleanupFailed { cleanup, .. }
                    if !timed_out =>
                {
                    assert!(cleanup.to_string().contains("close refused"));
                }
                other => panic!("initialization evidence lost: {other:?}"),
            }
        }
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn iggy_transport_open_failure_is_not_masked_by_concurrent_stop() {
        let (signal, stop) = tokio::sync::watch::channel(false);
        let result = open_admitted_iggy_transport(
            &stop,
            std::time::Duration::ZERO,
            || async {
                signal.send_replace(true);
                Err::<(), _>(IggyTransportOpenError::Open(rustok_core::Error::External(
                    "open refused".into(),
                )))
            },
            |_| async { panic!("an unsuccessful open has no registered connector to close") },
        )
        .await;
        assert!(
            matches!(result, Err(IggyTransportOpenError::Open(error)) if error.to_string().contains("open refused"))
        );
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn stopped_iggy_bootstrap_does_not_attempt_connector_setup() {
        let (_signal, stop) = tokio::sync::watch::channel(true);
        let mut config = IggyConfig::default();
        config.topology.stream_name.clear();
        // Invalid configuration would fail if setup were actually attempted.
        assert!(open_iggy_transport(config, &stop).await.unwrap().is_none());
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn closed_stop_channel_does_not_admit_connector_setup() {
        let (signal, stop) = tokio::sync::watch::channel(false);
        drop(signal);
        let mut config = IggyConfig::default();
        config.topology.stream_name.clear();
        assert!(open_iggy_transport(config, &stop).await.unwrap().is_none());
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn active_iggy_bootstrap_propagates_configuration_failure() {
        let (_signal, stop) = tokio::sync::watch::channel(false);
        let mut config = IggyConfig::default();
        config.topology.stream_name.clear();
        let error = open_iggy_transport(config, &stop).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Iggy stream name must not be empty")
        );
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn iggy_readiness_requires_the_composed_publisher() {
        let runtime = runtime(EventDeliveryProfile::Iggy);
        assert_eq!(
            runtime.check_transport_readiness(None).await.unwrap_err(),
            "Iggy journal is not initialized",
        );
    }

    async fn check_without_publisher(runtime: &EventRuntime) -> std::result::Result<(), String> {
        #[cfg(feature = "iggy-worker")]
        {
            runtime.check_transport_readiness(None).await
        }
        #[cfg(not(feature = "iggy-worker"))]
        {
            runtime.check_transport_readiness().await
        }
    }

    #[tokio::test]
    async fn unsupported_worker_profiles_are_never_ready() {
        for profile in [
            EventDeliveryProfile::Outbox,
            EventDeliveryProfile::Iggy,
            EventDeliveryProfile::OutboxIggy,
        ] {
            if !profile.worker_is_compiled() {
                assert!(
                    check_without_publisher(&runtime(profile))
                        .await
                        .unwrap_err()
                        .contains("not supported by this worker build")
                );
            }
        }
    }

    #[cfg(feature = "outbox-worker")]
    #[tokio::test]
    async fn outbox_readiness_does_not_require_an_iggy_publisher() {
        assert!(
            check_without_publisher(&runtime(EventDeliveryProfile::Outbox))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn fallback_is_never_ready_even_on_the_outbox_profile() {
        let mut runtime = runtime(EventDeliveryProfile::Outbox);
        runtime.relay_fallback_active = true;
        assert!(
            check_without_publisher(&runtime)
                .await
                .unwrap_err()
                .contains("fallback-to-memory")
        );
    }
}
