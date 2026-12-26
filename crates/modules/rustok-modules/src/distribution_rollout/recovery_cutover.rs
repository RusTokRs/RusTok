//! Read-only Recovery cutover preflight. Temporary ingress is not serving
//! authority; nothing here creates a lease, changes a head, or serves a request.
use super::native_drain::native_drain_transaction;
use super::native_serving::load_observed_native_ingress;
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeRecoveryCutoverPlan {
    pub plan_digest: String,
    pub receipt: ModuleStaticNativeIngressObservationReceipt,
    pub boot: ModuleStaticNativeLaunchBootReceipt,
    pub executor_id: Uuid,
    pub ingress_port: u16,
    pub backend_port: u16,
    /// The observation freshness limit can be earlier than ingress expiry.
    pub valid_until: DateTime<Utc>,
}

pub async fn inspect_native_recovery_cutover(
    db: &DatabaseConnection,
    receipt: &ModuleStaticNativeIngressObservationReceipt,
    node_id: &str,
) -> Result<ModuleStaticNativeRecoveryCutoverPlan, ModuleStaticDistributionRolloutError> {
    let tx = native_drain_transaction(db).await?;
    // The Recovery loader walks the whole live authority chain, including
    // the consumed traffic/worker decisions, locked heads and journal.
    let (bridge, executor_id, observed_at, now) =
        load_observed_native_ingress(&tx, receipt, node_id, true).await?;
    let plan = plan_from_observation(receipt, &bridge, executor_id, observed_at, now)?;
    tx.commit().await.map_err(store_error)?;
    Ok(plan)
}

/// The same reviewed identity is recomputed under the serving admission's
/// owner transaction, rather than trusting an earlier read-only reply.
pub(super) fn plan_from_observation(
    receipt: &ModuleStaticNativeIngressObservationReceipt,
    bridge: &ModuleStaticNativeIngressWorkItem,
    executor_id: Uuid,
    observed_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<ModuleStaticNativeRecoveryCutoverPlan, ModuleStaticDistributionRolloutError> {
    let valid_until = bridge
        .expires_at
        .min(super::native_serving::ingress_observation_deadline(
            observed_at,
        ));
    if now >= valid_until
        || bridge.approved_readiness_status != ModuleStaticNativeReadinessStatus::Ok
    {
        return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "Recovery cutover requires a fresh healthy observation".into(),
        ));
    }
    let plan_digest = digest_json(&(
        "rustok.static_distribution.native_recovery_cutover",
        receipt,
        &bridge.boot,
        executor_id,
        bridge.worker_admission_key,
        bridge.traffic_decision_key,
        bridge.ingress_port,
        bridge.backend_port,
        valid_until,
    ))
    .map_err(promotion_error)?;
    Ok(ModuleStaticNativeRecoveryCutoverPlan {
        plan_digest,
        receipt: receipt.clone(),
        boot: bridge.boot.clone(),
        executor_id,
        ingress_port: bridge.ingress_port,
        backend_port: bridge.backend_port,
        valid_until,
    })
}
