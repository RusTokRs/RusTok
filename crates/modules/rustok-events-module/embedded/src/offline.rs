//! Native read-only observation and sealed owner callback contracts.
use crate::EventDeliveryProfile;
#[cfg(feature = "profile-read")]
use rustok_iggy::IggyConfig;

pub async fn verify_offline_source_settlement_on(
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
#[cfg(all(feature = "iggy-consumer", feature = "profile-read"))]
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

/// Owner-specific read-only settlement port for one physical group pair.
/// Implementations must inspect their own durable authority on the supplied
/// READ COMMITTED transaction, acquire any required write-exclusion locks
/// with NOWAIT, and never call the broker or another database connection.
/// A successful check is preflight evidence, not permission to activate.
/// Closed handover requires an explicit owner implementation, even for
/// owners that retain their existing logical and physical group name.
#[cfg(all(feature = "iggy-consumer", feature = "profile-read"))]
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

/// Operator-only composition: an already-running broker, no publisher or
/// consumer, and the persisted Events profile rather than a user-selected
/// SQL verification branch.
#[cfg(all(feature = "iggy-consumer", feature = "profile-read"))]
pub struct OfflineContractDrainObserver {
    broker: rustok_iggy::IggyDrainObserver,
    profile: EventDeliveryProfile,
}

#[cfg(feature = "profile-read")]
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

    /// Read-only broker observer for the Events global settlement coordinator.
    /// It does not join groups, mutate topology or authorize a transition.
    pub fn broker(&self) -> &rustok_iggy::IggyDrainObserver {
        &self.broker
    }
    pub fn profile(&self) -> EventDeliveryProfile {
        self.profile
    }
    pub async fn shutdown(&self) -> rustok_core::Result<()> {
        self.broker.shutdown().await
    }
}
