//! Offline, operator-only composition of existing journal and owner checks.
//! Runtime admission changes require an explicit offline operator command.
use std::{collections::BTreeMap, fs::File, io::Read, path::Path, time::Duration};

use async_trait::async_trait;
use rustok_events_module::{
    OfflineContractBoundary, OfflineContractDrainObserver, OfflineIggyConfig,
    OfflineOwnerRouteSettlement, OfflineSubscriptionSettlement,
};
use rustok_modules::{
    MAX_BUILD_SETTLEMENT_ROWS, MODULE_BUILD_CONSUMER_GROUP, SeaOrmModuleBuildService,
};
use rustok_social_graph::{
    index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
    index_dlq_receipt::{
        SocialGraphHistoricalSubscriptionSettlement, SocialGraphIndexDlqReceiptStore,
    },
};
use sea_orm::{ConnectOptions, Database, DatabaseTransaction};
use serde::Deserialize;

use super::forum_search_owner_revision::ForumSearchOfflineRouteSettlement;

const DATABASE_URL_ENV: &str = "RUSTOK_JOURNAL_PREFLIGHT_DATABASE_URL";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
type GroupInventory = BTreeMap<String, Vec<String>>;

// A regular BTreeMap deserializer silently replaces an earlier value for a
// repeated JSON key. Offline inventories must not admit ambiguous manifests.
fn deserialize_group_inventory<'de, D>(deserializer: D) -> Result<GroupInventory, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct InventoryVisitor;

    impl<'de> serde::de::Visitor<'de> for InventoryVisitor {
        type Value = GroupInventory;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a topic-to-group inventory with unique topic keys")
        }

        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            let mut inventory = GroupInventory::new();
            while let Some((topic, groups)) = map.next_entry::<String, Vec<String>>()? {
                if inventory.insert(topic, groups).is_some() {
                    return Err(serde::de::Error::custom("duplicate inventory topic"));
                }
            }
            Ok(inventory)
        }
    }

    deserializer.deserialize_map(InventoryVisitor)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    old_route: String,
    target_route: String,
    old_config: OfflineIggyConfig,
    target_config: OfflineIggyConfig,
    #[serde(deserialize_with = "deserialize_group_inventory")]
    old_required_groups: GroupInventory,
    #[serde(deserialize_with = "deserialize_group_inventory")]
    target_required_groups: GroupInventory,
    module_build_max_rows: u32,
}

struct ModuleBuildOfflineRouteSettlement {
    max_rows: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoricalSubscriptionManifest {
    route: String,
    config: OfflineIggyConfig,
    #[serde(deserialize_with = "deserialize_group_inventory")]
    required_groups: GroupInventory,
    module_build_max_rows: u32,
}

#[async_trait]
impl OfflineSubscriptionSettlement for ModuleBuildOfflineRouteSettlement {
    fn subscription_topic(&self) -> &str {
        rustok_events_module::MODULE_BUILD_TOPIC
    }

    fn group(&self) -> &str {
        MODULE_BUILD_CONSUMER_GROUP
    }

    async fn verify_adoption_on(
        &self,
        txn: &DatabaseTransaction,
        boundary: &OfflineContractBoundary,
    ) -> rustok_core::Result<()> {
        if boundary.topic() != self.subscription_topic() || boundary.group_name() != self.group() {
            return Err(rustok_core::Error::Validation(
                "Module Build historical group scope mismatch".into(),
            ));
        }
        SeaOrmModuleBuildService::verify_global_settlement_in_tx(txn, self.max_rows)
            .await
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))
    }
}

#[async_trait]
impl OfflineOwnerRouteSettlement for ModuleBuildOfflineRouteSettlement {
    fn topic(&self) -> &str {
        rustok_events_module::MODULE_BUILD_TOPIC
    }

    fn predecessor_group(&self) -> &str {
        MODULE_BUILD_CONSUMER_GROUP
    }

    fn successor_group(&self) -> &str {
        MODULE_BUILD_CONSUMER_GROUP
    }

    async fn verify_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &OfflineContractBoundary,
        successor: &OfflineContractBoundary,
    ) -> rustok_core::Result<()> {
        use rustok_core::Error;
        if predecessor.topic() != self.topic()
            || successor.topic() != self.topic()
            || predecessor.group_name() != self.predecessor_group()
            || successor.group_name() != self.successor_group()
            || predecessor.route_fingerprint() == successor.route_fingerprint()
            || successor.offsets().is_empty()
            || successor.offsets().values().any(Option::is_some)
        {
            return Err(Error::Validation(
                "Module Build offline group scope mismatch".into(),
            ));
        }
        SeaOrmModuleBuildService::verify_global_settlement_in_tx(txn, self.max_rows)
            .await
            .map_err(|error| Error::Validation(error.to_string()))
    }

    async fn verify_released_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &OfflineContractBoundary,
        released: &OfflineContractBoundary,
        current: &OfflineContractBoundary,
        _source: &serde_json::Value,
        _transition_operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        if !released.same_incarnation(current) {
            return Err(rustok_core::Error::Validation(
                "Released owner incarnation changed".into(),
            ));
        }
        // The owner ledger spans both routes; check its current complete
        // state using the original sealed pristine boundary for scope.
        self.verify_on(txn, predecessor, released).await
    }

    async fn verify_closed_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &OfflineContractBoundary,
        successor: &OfflineContractBoundary,
        _source: &serde_json::Value,
        _operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        self.verify_on(txn, predecessor, successor).await
    }

    async fn release_closed_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &OfflineContractBoundary,
        successor: &OfflineContractBoundary,
        source: &serde_json::Value,
        transition_operator: uuid::Uuid,
        _release_operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        self.verify_closed_on(txn, predecessor, successor, source, transition_operator)
            .await
    }

    async fn commit_closed_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &OfflineContractBoundary,
        successor: &OfflineContractBoundary,
        _source: &serde_json::Value,
        _operator: uuid::Uuid,
    ) -> rustok_core::Result<()> {
        // The immutable build request ledger is global, not a mutable
        // physical namespace. Retain the canonical group only after
        // rechecking every terminal obligation under its existing fence.
        self.verify_on(txn, predecessor, successor).await
    }
}

fn require_manifest_inventory(
    inventory: &GroupInventory,
    owners: &[&dyn OfflineOwnerRouteSettlement],
    successor: bool,
) -> eyre::Result<()> {
    let mut expected = std::collections::BTreeSet::new();
    for owner in owners {
        let group = if successor {
            owner.successor_group()
        } else {
            owner.predecessor_group()
        };
        if !expected.insert((owner.topic(), group)) {
            return Err(eyre::eyre!(
                "Duplicate owner group in preflight composition"
            ));
        }
    }
    let mut actual = std::collections::BTreeSet::new();
    for (topic, groups) in inventory {
        if groups.is_empty() {
            return Err(eyre::eyre!(
                "Empty group list in journal preflight manifest"
            ));
        }
        for group in groups {
            if !actual.insert((topic.as_str(), group.as_str())) {
                return Err(eyre::eyre!("Duplicate group in journal preflight manifest"));
            }
        }
    }
    if actual != expected {
        return Err(eyre::eyre!(
            "Journal manifest does not exactly match supported owner groups"
        ));
    }
    Ok(())
}

/// Trusted CLI entry point only. All participants must remain offline; the
/// returned observation grants no authority to change a checkpoint.
pub async fn verify_manifest(path: &Path) -> eyre::Result<serde_json::Value> {
    observe_manifest(path, None, false, None).await
}

pub async fn record_manifest(
    path: &Path,
    observation_id: uuid::Uuid,
    operator_id: uuid::Uuid,
) -> eyre::Result<serde_json::Value> {
    if observation_id.is_nil() || operator_id.is_nil() {
        return Err(eyre::eyre!(
            "Observation and operator IDs must be non-nil UUIDs"
        ));
    }
    observe_manifest(
        path,
        Some((observation_id, operator_id, false)),
        false,
        None,
    )
    .await
}

pub async fn commit_closed_manifest(
    path: &Path,
    observation_id: uuid::Uuid,
    operator_id: uuid::Uuid,
) -> eyre::Result<serde_json::Value> {
    if observation_id.is_nil() || operator_id.is_nil() {
        return Err(eyre::eyre!(
            "Observation and operator IDs must be non-nil UUIDs"
        ));
    }
    observe_manifest(path, Some((observation_id, operator_id, true)), false, None).await
}

pub async fn verify_closed_manifest(path: &Path) -> eyre::Result<serde_json::Value> {
    observe_manifest(path, None, true, None).await
}

pub async fn release_closed_manifest(
    path: &Path,
    observation_id: uuid::Uuid,
    operator_id: uuid::Uuid,
) -> eyre::Result<serde_json::Value> {
    if observation_id.is_nil() || operator_id.is_nil() {
        return Err(eyre::eyre!("Invalid successor release identity"));
    }
    observe_manifest(path, None, true, Some((observation_id, operator_id))).await
}

async fn observe_manifest(
    path: &Path,
    record: Option<(uuid::Uuid, uuid::Uuid, bool)>,
    inspect_closed: bool,
    release: Option<(uuid::Uuid, uuid::Uuid)>,
) -> eyre::Result<serde_json::Value> {
    let (manifest, db) = load_manifest(path).await?;
    observe_loaded_manifest(manifest, db, record, inspect_closed, release).await
}

fn require_settlement_routes(
    evidence: &serde_json::Value,
    old_route: &str,
    target_route: &str,
) -> eyre::Result<()> {
    if evidence
        .pointer("/host_settlement/old_route")
        .and_then(serde_json::Value::as_str)
        != Some(old_route)
        || evidence
            .pointer("/host_settlement/target_route")
            .and_then(serde_json::Value::as_str)
            != Some(target_route)
    {
        return Err(eyre::eyre!(
            "Successor settlement does not match the manifest routes"
        ));
    }
    Ok(())
}

/// Host-only diagnostic, using the target broker and retained predecessor
/// evidence. The old broker may already have been decommissioned.
pub async fn verify_successor_host_manifest(path: &Path) -> eyre::Result<serde_json::Value> {
    let (manifest, db) = load_manifest(path).await?;
    let target = OfflineContractDrainObserver::connect(
        &db,
        manifest.target_config,
        &manifest.target_route,
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    )
    .await?;
    let result = target
        .verify_successor_host_settlement(&db, &manifest.target_required_groups)
        .await;
    let evidence = finish_observation(result, target.shutdown().await, Ok(()), None)?;
    require_settlement_routes(&evidence, &manifest.old_route, &manifest.target_route)?;
    Ok(evidence)
}

/// Verify all supported owners and host history in one offline transaction.
pub async fn verify_successor_owner_manifest(path: &Path) -> eyre::Result<serde_json::Value> {
    verify_successor_settlement_manifest(path, false, None).await
}

pub async fn verify_successor_global_manifest(path: &Path) -> eyre::Result<serde_json::Value> {
    verify_successor_settlement_manifest(path, true, None).await
}

pub async fn retire_successor_manifest(
    path: &Path,
    observation_id: uuid::Uuid,
    operator_id: uuid::Uuid,
) -> eyre::Result<serde_json::Value> {
    if observation_id.is_nil() || operator_id.is_nil() {
        return Err(eyre::eyre!("Invalid successor retirement identity"));
    }
    verify_successor_settlement_manifest(path, true, Some((observation_id, operator_id))).await
}

async fn verify_successor_settlement_manifest(
    path: &Path,
    verify_neutral: bool,
    retirement: Option<(uuid::Uuid, uuid::Uuid)>,
) -> eyre::Result<serde_json::Value> {
    let (manifest, db) = load_manifest(path).await?;
    let social = SocialGraphIndexDlqReceiptStore::new(
        db.clone(),
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    )
    .committed_successor_selection(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP)
    .await
    .map_err(|error| eyre::eyre!("Social Graph successor: {}", error.stable_code()))?
    .ok_or_else(|| eyre::eyre!("No committed Social Graph successor"))?;
    if social.target_route != manifest.target_route {
        return Err(eyre::eyre!("Social Graph successor targets another route"));
    }
    let forum = ForumSearchOfflineRouteSettlement;
    let build = ModuleBuildOfflineRouteSettlement {
        max_rows: manifest.module_build_max_rows,
    };
    let social_settlement = social.settlement(std::sync::Arc::new(
        rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction,
    ));
    let owners: [&dyn OfflineOwnerRouteSettlement; 3] = [&social_settlement, &forum, &build];
    require_manifest_inventory(&manifest.old_required_groups, &owners, false)?;
    require_manifest_inventory(&manifest.target_required_groups, &owners, true)?;
    let retirement = match retirement {
        Some((observation_id, operator_id)) => Some((
            observation_id,
            operator_id,
            crate::host::load_offline_outbox_relay_admission()
                .await
                .map_err(|error| eyre::eyre!("Cannot load deployment relay policy: {error}"))?,
        )),
        None => None,
    };
    let committing = retirement.is_some();
    let target = OfflineContractDrainObserver::connect(
        &db,
        manifest.target_config,
        &manifest.target_route,
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    )
    .await?;
    let result = if let Some((observation_id, operator_id, relay_admission)) = retirement {
        target
            .retire_successor_to_outbox(
                &db,
                &manifest.target_required_groups,
                &owners,
                &manifest.old_route,
                observation_id,
                operator_id,
                relay_admission,
            )
            .await
    } else if verify_neutral {
        target
            .verify_successor_global_settlement(&db, &manifest.target_required_groups, &owners)
            .await
    } else {
        target
            .verify_successor_owner_settlement(&db, &manifest.target_required_groups, &owners)
            .await
    };
    let evidence = finish_observation(
        result,
        target.shutdown().await,
        Ok(()),
        committing.then_some("Retirement"),
    )?;
    if !committing {
        require_settlement_routes(&evidence, &manifest.old_route, &manifest.target_route)?;
    }
    Ok(evidence)
}

async fn load_manifest(path: &Path) -> eyre::Result<(Manifest, sea_orm::DatabaseConnection)> {
    let file = File::open(path).map_err(|_| eyre::eyre!("Cannot open preflight manifest"))?;
    let metadata = file
        .metadata()
        .map_err(|_| eyre::eyre!("Cannot inspect preflight manifest"))?;
    if !metadata.is_file() || metadata.len() > MAX_MANIFEST_BYTES {
        return Err(eyre::eyre!(
            "Preflight manifest must be a regular file of at most 1 MiB"
        ));
    }
    let manifest = read_manifest(file)?;
    if manifest.old_route == manifest.target_route
        || manifest.old_route.trim().is_empty()
        || manifest.target_route.trim().is_empty()
    {
        return Err(eyre::eyre!("Invalid preflight route"));
    }
    require_module_build_budget(manifest.module_build_max_rows)?;
    let db = connect_writer_database().await?;
    Ok((manifest, db))
}

fn require_module_build_budget(max_rows: u32) -> eyre::Result<()> {
    if !(1..=MAX_BUILD_SETTLEMENT_ROWS).contains(&max_rows) {
        return Err(eyre::eyre!(
            "Module Build settlement row budget must be in 1..={MAX_BUILD_SETTLEMENT_ROWS}"
        ));
    }
    Ok(())
}

fn read_manifest(reader: impl Read) -> eyre::Result<Manifest> {
    // Enforce the limit on bytes actually read as well as on file metadata.
    // A file can grow after the metadata check, including with trailing whitespace.
    let mut bytes = Vec::new();
    reader
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| eyre::eyre!("Cannot read preflight manifest"))?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(eyre::eyre!("Preflight manifest must be at most 1 MiB"));
    }
    serde_json::from_slice(&bytes).map_err(|_| eyre::eyre!("Invalid preflight manifest JSON"))
}

/// Offline adoption of a fully settled first-generation journal. All
/// supported owner adapters are required; unknown groups fail in Events.
pub async fn adopt_historical_subscription_manifest(
    path: &Path,
    operator: uuid::Uuid,
) -> eyre::Result<serde_json::Value> {
    if operator.is_nil() {
        return Err(eyre::eyre!(
            "Historical subscription adoption requires a non-nil operator UUID"
        ));
    }
    let file = File::open(path).map_err(|_| eyre::eyre!("Cannot open adoption manifest"))?;
    let metadata = file
        .metadata()
        .map_err(|_| eyre::eyre!("Cannot inspect adoption manifest"))?;
    if !metadata.is_file() || metadata.len() > MAX_MANIFEST_BYTES {
        return Err(eyre::eyre!(
            "Adoption manifest must be a regular file of at most 1 MiB"
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| eyre::eyre!("Cannot read adoption manifest"))?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(eyre::eyre!("Adoption manifest must be at most 1 MiB"));
    }
    let manifest: HistoricalSubscriptionManifest = serde_json::from_slice(&bytes)
        .map_err(|_| eyre::eyre!("Invalid adoption manifest JSON"))?;
    if manifest.route.trim().is_empty() {
        return Err(eyre::eyre!("Invalid adoption route"));
    }
    require_module_build_budget(manifest.module_build_max_rows)?;
    let social = SocialGraphHistoricalSubscriptionSettlement::new(std::sync::Arc::new(
        rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction,
    ));
    let forum = ForumSearchOfflineRouteSettlement;
    let build = ModuleBuildOfflineRouteSettlement {
        max_rows: manifest.module_build_max_rows,
    };
    let owners: [&dyn OfflineSubscriptionSettlement; 3] = [&social, &forum, &build];
    let db = connect_writer_database().await?;
    let observer = OfflineContractDrainObserver::connect(
        &db,
        manifest.config,
        &manifest.route,
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    )
    .await?;
    let result = observer
        .adopt_historical_subscriptions(&db, &manifest.required_groups, &owners, operator)
        .await;
    let shutdown = observer.shutdown().await;
    finish_observation(
        result,
        Ok(()),
        shutdown,
        Some("Historical subscription adoption"),
    )
}

pub async fn compact_retired_journal(
    observation_id: uuid::Uuid,
    max_rows: u32,
) -> eyre::Result<serde_json::Value> {
    if observation_id.is_nil() || !(1..=4096).contains(&max_rows) {
        return Err(eyre::eyre!("Invalid compaction identity or batch size"));
    }
    let db = connect_writer_database().await?;
    let count =
        rustok_events_module::compact_retired_journal_completions(&db, observation_id, max_rows)
            .await?;
    Ok(serde_json::json!({
        "observation_id": observation_id,
        "compacted_host_completions": count,
        "complete": count == 0,
    }))
}

async fn connect_writer_database() -> eyre::Result<sea_orm::DatabaseConnection> {
    let url = std::env::var(DATABASE_URL_ENV)
        .map_err(|_| eyre::eyre!("Set {DATABASE_URL_ENV} to the writer PostgreSQL URL"))?;
    if !url.starts_with("postgres://") && !url.starts_with("postgresql://") {
        return Err(eyre::eyre!("{DATABASE_URL_ENV} must be a PostgreSQL URL"));
    }
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .connect_timeout(Duration::from_secs(15))
        .acquire_timeout(Duration::from_secs(15))
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .map_err(|_| eyre::eyre!("Could not connect using {DATABASE_URL_ENV}"))?;
    Ok(db)
}

async fn observe_loaded_manifest(
    manifest: Manifest,
    db: sea_orm::DatabaseConnection,
    record: Option<(uuid::Uuid, uuid::Uuid, bool)>,
    inspect_closed: bool,
    release: Option<(uuid::Uuid, uuid::Uuid)>,
) -> eyre::Result<serde_json::Value> {
    let social_store = SocialGraphIndexDlqReceiptStore::new(
        db.clone(),
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    );
    let social = if inspect_closed {
        social_store
            .committed_successor_selection(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP)
            .await
    } else {
        social_store
            .current_successor_selection(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP)
            .await
    }
    .map_err(|error| eyre::eyre!("Social Graph successor: {}", error.stable_code()))?
    .ok_or_else(|| eyre::eyre!("No current Social Graph successor reservation"))?;
    if social.target_route != manifest.target_route {
        return Err(eyre::eyre!("Social Graph successor targets another route"));
    }
    let forum = ForumSearchOfflineRouteSettlement;
    let build = ModuleBuildOfflineRouteSettlement {
        max_rows: manifest.module_build_max_rows,
    };
    let social_settlement = social.settlement(std::sync::Arc::new(
        rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction,
    ));
    let owners: [&dyn OfflineOwnerRouteSettlement; 3] = [&social_settlement, &forum, &build];
    require_manifest_inventory(&manifest.old_required_groups, &owners, false)?;
    require_manifest_inventory(&manifest.target_required_groups, &owners, true)?;

    let old = OfflineContractDrainObserver::connect(
        &db,
        manifest.old_config,
        &manifest.old_route,
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    )
    .await?;
    let target = match OfflineContractDrainObserver::connect(
        &db,
        manifest.target_config,
        &manifest.target_route,
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    )
    .await
    {
        Ok(target) => target,
        Err(error) => {
            return match old.shutdown().await {
                Ok(()) => Err(error.into()),
                Err(shutdown) => Err(eyre::eyre!(
                    "Target observer connection failed: {error}; predecessor observer shutdown failed: {shutdown}"
                )),
            };
        }
    };
    let committed_operation = match (record, release) {
        (Some((_, _, true)), None) => Some("Closed journal handover"),
        (Some((_, _, false)), None) => Some("Journal observation"),
        (None, Some(_)) => Some("Successor release"),
        _ => None,
    };
    let result = match (record, release) {
        (Some((observation_id, operator_id, true)), None) => {
            old.commit_closed_journal_rebind(
                &db,
                &target,
                &manifest.old_required_groups,
                &manifest.target_required_groups,
                &owners,
                observation_id,
                operator_id,
            )
            .await
        }
        (Some((observation_id, operator_id, false)), None) => {
            old.record_journal_source_rebind_observation(
                &db,
                &target,
                &manifest.old_required_groups,
                &manifest.target_required_groups,
                &owners,
                observation_id,
                operator_id,
            )
            .await
        }
        (None, Some((observation_id, operator_id))) => {
            old.release_closed_journal_successor(
                &db,
                &target,
                &manifest.old_required_groups,
                &manifest.target_required_groups,
                &owners,
                observation_id,
                operator_id,
            )
            .await
        }
        (None, None) if inspect_closed => {
            old.verify_closed_journal_successor(
                &db,
                &target,
                &manifest.old_required_groups,
                &manifest.target_required_groups,
                &owners,
            )
            .await
        }
        (None, None) => {
            old.verify_journal_source_rebind_readiness(
                &db,
                &target,
                &manifest.old_required_groups,
                &manifest.target_required_groups,
                &owners,
            )
            .await
        }
        (Some(_), Some(_)) => Err(rustok_core::Error::Validation(
            "Conflicting journal operator commands".into(),
        )),
    };
    // Close both observers even on refusal. Do not report success if cleanup failed.
    let target_shutdown = target.shutdown().await;
    let old_shutdown = old.shutdown().await;
    finish_observation(result, target_shutdown, old_shutdown, committed_operation)
}

fn finish_observation(
    result: rustok_core::Result<serde_json::Value>,
    target_shutdown: rustok_core::Result<()>,
    old_shutdown: rustok_core::Result<()>,
    committed_operation: Option<&str>,
) -> eyre::Result<serde_json::Value> {
    let cleanup = match (target_shutdown, old_shutdown) {
        (Ok(()), Ok(())) => None,
        (Err(error), Ok(())) => Some(format!("target observer shutdown failed: {error}")),
        (Ok(()), Err(error)) => Some(format!("predecessor observer shutdown failed: {error}")),
        (Err(target), Err(old)) => Some(format!(
            "target observer shutdown failed: {target}; predecessor observer shutdown failed: {old}"
        )),
    };
    match (result, cleanup) {
        (Ok(evidence), None) => Ok(evidence),
        (Ok(_), Some(error)) => match committed_operation {
            Some(operation) => Err(eyre::eyre!(
                "{operation} committed; {error}. Inspect persisted journal evidence before taking further action."
            )),
            None => Err(eyre::eyre!("{error}")),
        },
        (Err(error), None) => Err(error.into()),
        (Err(error), Some(cleanup)) => Err(eyre::eyre!("{error}; {cleanup}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_build_manifest_accepts_explicit_larger_settlement_budget() {
        for budget in [1, 4096, 4100, MAX_BUILD_SETTLEMENT_ROWS] {
            assert!(require_module_build_budget(budget).is_ok());
        }
        for budget in [0, MAX_BUILD_SETTLEMENT_ROWS + 1, u32::MAX] {
            assert!(require_module_build_budget(budget).is_err());
        }
    }

    #[test]
    fn manifest_read_rejects_oversized_input_before_parsing() {
        let bytes = vec![b' '; MAX_MANIFEST_BYTES as usize + 1];
        let error = read_manifest(bytes.as_slice())
            .err()
            .expect("oversized manifest");
        assert!(error.to_string().contains("at most 1 MiB"));

        let bytes = vec![b' '; MAX_MANIFEST_BYTES as usize];
        let error = read_manifest(bytes.as_slice()).err().expect("invalid JSON");
        assert!(
            error
                .to_string()
                .contains("Invalid preflight manifest JSON")
        );
    }

    #[test]
    fn committed_observation_reports_cleanup_failure_without_inviting_retry() {
        let failure = || rustok_core::Error::Validation("broker unavailable".into());
        for operation in [
            "Closed journal handover",
            "Journal observation",
            "Successor release",
        ] {
            let error = finish_observation(
                Ok(serde_json::json!({})),
                Err(failure()),
                Err(failure()),
                Some(operation),
            )
            .expect_err("cleanup failure");
            let message = error.to_string();
            assert!(message.contains(&format!("{operation} committed")));
            assert!(message.contains("target observer shutdown failed"));
            assert!(message.contains("predecessor observer shutdown failed"));
            assert!(message.contains("Inspect persisted journal evidence"));
        }
        let error = finish_observation(
            Err(rustok_core::Error::Validation("owner refused".into())),
            Ok(()),
            Err(failure()),
            Some("Successor release"),
        )
        .expect_err("owner refusal");
        assert!(error.to_string().contains("owner refused"));
        assert!(
            error
                .to_string()
                .contains("predecessor observer shutdown failed")
        );
        assert!(!error.to_string().contains("Successor release committed"));

        let error = finish_observation(Ok(serde_json::json!({})), Ok(()), Err(failure()), None)
            .expect_err("read-only cleanup failure");
        assert!(!error.to_string().contains("committed"));
        let evidence = serde_json::json!({"verified": true});
        assert_eq!(
            finish_observation(Ok(evidence.clone()), Ok(()), Ok(()), None).unwrap(),
            evidence
        );
    }

    #[test]
    fn successor_operations_report_target_shutdown_failure_without_hiding_outcome() {
        let shutdown_error = || rustok_core::Error::Validation("broker unavailable".into());
        for operation in [None, Some("Retirement")] {
            let error = finish_observation(
                Err(rustok_core::Error::Validation("owner refused".into())),
                Err(shutdown_error()),
                Ok(()),
                operation,
            )
            .expect_err("operation and target shutdown both failed");
            let message = error.to_string();
            assert!(message.contains("owner refused"));
            assert!(message.contains("target observer shutdown failed"));
            assert!(!message.contains("Retirement committed"));
        }
        let error = finish_observation(
            Ok(serde_json::json!({})),
            Err(shutdown_error()),
            Ok(()),
            Some("Retirement"),
        )
        .expect_err("committed retirement with cleanup failure");
        assert!(error.to_string().contains("Retirement committed"));
        assert!(
            error
                .to_string()
                .contains("target observer shutdown failed")
        );
    }

    #[test]
    fn successor_diagnostic_rejects_unrelated_manifest_routes() {
        let evidence = serde_json::json!({
            "host_settlement": {"old_route": "old", "target_route": "new"},
        });
        assert!(require_settlement_routes(&evidence, "old", "new").is_ok());
        assert!(require_settlement_routes(&evidence, "wrong", "new").is_err());
        assert!(require_settlement_routes(&evidence, "old", "wrong").is_err());
        assert!(require_settlement_routes(&serde_json::json!({}), "old", "new").is_err());
    }

    #[test]
    fn manifest_inventory_rejects_duplicate_json_topics_before_map_normalization() {
        #[derive(Deserialize)]
        struct Inventories {
            #[serde(deserialize_with = "deserialize_group_inventory")]
            old_required_groups: GroupInventory,
            #[serde(deserialize_with = "deserialize_group_inventory")]
            target_required_groups: GroupInventory,
        }

        for input in [
            r#"{"old_required_groups":{"topic":["group"],"topic":["group"]},"target_required_groups":{"topic":["group"]}}"#,
            r#"{"old_required_groups":{"topic":["group"]},"target_required_groups":{"topic":["wrong"],"topic":["group"]}}"#,
        ] {
            let error = serde_json::from_str::<Inventories>(input)
                .err()
                .expect("duplicate topic must be rejected");
            assert!(error.to_string().contains("duplicate inventory topic"));
        }

        let valid = serde_json::from_str::<Inventories>(
            r#"{"old_required_groups":{"topic":["old"]},"target_required_groups":{"topic":["new"]}}"#,
        ).expect("unique topics");
        assert_eq!(valid.old_required_groups["topic"], vec!["old".to_owned()]);
        assert_eq!(
            valid.target_required_groups["topic"],
            vec!["new".to_owned()]
        );
    }

    #[test]
    fn manifest_inventory_rejects_omitted_duplicate_and_unknown_owner_groups() {
        let forum = ForumSearchOfflineRouteSettlement;
        let build = ModuleBuildOfflineRouteSettlement { max_rows: 1 };
        let owners: [&dyn OfflineOwnerRouteSettlement; 2] = [&forum, &build];
        let mut inventory = GroupInventory::from([
            (
                forum.topic().to_owned(),
                vec![forum.predecessor_group().to_owned()],
            ),
            (
                build.topic().to_owned(),
                vec![build.predecessor_group().to_owned()],
            ),
        ]);
        assert!(require_manifest_inventory(&inventory, &owners, false).is_ok());
        assert!(require_manifest_inventory(&inventory, &owners, true).is_ok());
        inventory.insert("unknown-empty-topic".to_owned(), vec![]);
        assert!(require_manifest_inventory(&inventory, &owners, false).is_err());
        inventory.remove("unknown-empty-topic");
        inventory.remove(build.topic());
        assert!(require_manifest_inventory(&inventory, &owners, false).is_err());
        inventory.insert(
            build.topic().to_owned(),
            vec![build.predecessor_group().to_owned(); 2],
        );
        assert!(require_manifest_inventory(&inventory, &owners, false).is_err());
        inventory.insert(build.topic().to_owned(), vec!["unknown".to_owned()]);
        assert!(require_manifest_inventory(&inventory, &owners, false).is_err());
    }
}

#[cfg(test)]
#[path = "journal_rebind_preflight/module_build_tests.rs"]
mod module_build_tests;
