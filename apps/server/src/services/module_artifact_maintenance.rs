use sea_orm::DatabaseConnection;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::task::JoinHandle;
use tracing::{error, info};
use uuid::Uuid;

use rustok_modules::{
    AdmissionReverificationPolicyRevision, ArtifactAdmissionReverificationCommand,
    ArtifactDataObjectGcCursor, ModuleCommandContext, ModuleControlPlane, ModuleInstallationError,
    ModuleInstallationScope, TrustVerifier,
};
use rustok_storage::StorageRuntime;
use rustok_verification_transport::GrpcTrustVerifier;
use rustok_worker_transport::MutualTlsClientConfig;

use crate::services::stop_handle::may_admit_next_worker_operation;

static MODULE_ARTIFACT_MAINTENANCE_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);

/// Bounded per-pass budgets. A pass repeats on the poll interval, so these
/// bound one tick's database, storage, and verifier work instead of total
/// maintenance progress.
const DATA_OBJECT_GC_TENANT_SCAN_LIMIT: u32 = 256;
const DATA_OBJECT_GC_CANDIDATES_PER_TENANT: u32 = 100;
const ADMISSION_REVERIFICATIONS_PER_PASS: u32 = 32;

pub struct ModuleArtifactMaintenanceHandle {
    pub instance_id: u64,
    pub join_handle: JoinHandle<()>,
}

impl ModuleArtifactMaintenanceHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self.join_handle.is_finished()
    }

    pub fn abort(&self) {
        self.join_handle.abort();
    }

    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self.join_handle.await
    }

    pub(crate) fn into_task(self) -> JoinHandle<()> {
        self.join_handle
    }
}

/// Deployment-owned configuration for the admission-reverification leg.
/// The leg exists only when the operator configures a verification
/// endpoint; pointing it at a worker is an explicit deployment decision,
/// and invalid configuration fails runtime startup rather than silently
/// disabling a configured security operation.
struct AdmissionReverificationConfig {
    endpoint: String,
    tls: MutualTlsClientConfig,
    trust_policy: AdmissionReverificationPolicyRevision,
    actor_id: Uuid,
}

/// An unset verifier endpoint is an explicitly optional leg. Once set,
/// every required configuration value must be valid before worker startup.
fn resolve_admission_reverification_config(
    configured: Option<Result<AdmissionReverificationConfig, String>>,
) -> Result<Option<AdmissionReverificationConfig>, String> {
    configured.transpose().map_err(|error| {
        format!("Invalid artifact admission reverification configuration: {error}")
    })
}

fn admission_reverification_config_from_env()
-> Option<Result<AdmissionReverificationConfig, String>> {
    let endpoint = match std::env::var("RUSTOK_MODULE_MAINTENANCE_VERIFICATION_ENDPOINT") {
        Ok(endpoint) => endpoint,
        Err(std::env::VarError::NotPresent) => return None,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Some(Err(
                "RUSTOK_MODULE_MAINTENANCE_VERIFICATION_ENDPOINT must be valid Unicode".to_string(),
            ));
        }
    };
    let configured = (|| {
        if !endpoint.starts_with("https://") {
            return Err(
                "RUSTOK_MODULE_MAINTENANCE_VERIFICATION_ENDPOINT must use an https:// endpoint for mTLS"
                    .to_string(),
            );
        }
        let tls = MutualTlsClientConfig::from_env_prefix("RUSTOK_MODULE_MAINTENANCE_VERIFICATION")?;
        let trust_policy = AdmissionReverificationPolicyRevision {
            trust_policy_revision: required_positive_u64_env(
                "RUSTOK_MODULE_MAINTENANCE_TRUST_POLICY_REVISION",
            )?,
            capability_policy_revision: required_positive_u64_env(
                "RUSTOK_MODULE_MAINTENANCE_CAPABILITY_POLICY_REVISION",
            )?,
        };
        let actor_id = std::env::var("RUSTOK_MODULE_MAINTENANCE_ACTOR_ID")
            .map_err(|error| match error {
                std::env::VarError::NotUnicode(_) => {
                    "RUSTOK_MODULE_MAINTENANCE_ACTOR_ID must be valid Unicode".to_string()
                }
                std::env::VarError::NotPresent => {
                    "RUSTOK_MODULE_MAINTENANCE_ACTOR_ID is required".to_string()
                }
            })
            .and_then(|value| {
                Uuid::parse_str(value.trim()).map_err(|error| {
                    format!("RUSTOK_MODULE_MAINTENANCE_ACTOR_ID is not a valid UUID: {error}")
                })
            })?;
        if actor_id.is_nil() {
            return Err("RUSTOK_MODULE_MAINTENANCE_ACTOR_ID must not be the nil UUID".to_string());
        }
        Ok(AdmissionReverificationConfig {
            endpoint,
            tls,
            trust_policy,
            actor_id,
        })
    })();
    Some(configured)
}

fn required_positive_u64_env(name: &str) -> Result<u64, String> {
    let raw = std::env::var(name).map_err(|error| match error {
        std::env::VarError::NotUnicode(_) => format!("{name} must be valid Unicode"),
        std::env::VarError::NotPresent => format!("{name} is required"),
    })?;
    let value: u64 = raw
        .trim()
        .parse()
        .map_err(|error| format!("{name} must be an unsigned integer: {error}"))?;
    if value == 0 {
        return Err(format!("{name} must be positive"));
    }
    Ok(value)
}

/// Deterministic per-candidate idempotency key: re-driving the same stale
/// admission under the same policy revisions replays the durable owner
/// command instead of paying a second verifier round-trip, while any
/// revision movement produces a fresh key because the inputs are part of
/// the digest.
fn reverification_idempotency_key(
    installation_id: Uuid,
    expected_revision: u64,
    trust_policy: &AdmissionReverificationPolicyRevision,
) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(b"rustok:module-admission-reverification:v1\0");
    hasher.update(installation_id.as_bytes());
    hasher.update(expected_revision.to_be_bytes());
    hasher.update(trust_policy.trust_policy_revision.to_be_bytes());
    hasher.update(trust_policy.capability_policy_revision.to_be_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

async fn connect_verifier(
    config: &AdmissionReverificationConfig,
) -> Result<Arc<dyn TrustVerifier>, String> {
    let endpoint = tonic::transport::Endpoint::from_shared(config.endpoint.clone())
        .map_err(|error| error.to_string())?;
    let verifier = GrpcTrustVerifier::connect_with_tls(endpoint, config.tls.tls_config()).await?;
    verifier.check_readiness().await?;
    Ok(Arc::new(verifier))
}

/// Runs the artifact control-plane maintenance passes that no request
/// path can trigger: published-blob garbage collection, tenant
/// data-object garbage collection, and current-policy reverification of
/// admissions whose durable evidence predates the configured policy
/// revisions. Each leg is fail-isolated per pass (one failing leg logs
/// and the others still run) and fail-closed inside the crate owners
/// (no deletion or evidence refresh happens on partial knowledge).
pub fn spawn_module_artifact_maintenance_handle(
    db: DatabaseConnection,
    storage: StorageRuntime,
    poll_interval_ms: u64,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) -> Result<ModuleArtifactMaintenanceHandle, String> {
    // Validate configured security policy before spawning any worker task.
    // A malformed configured verifier must fail bootstrap, not look healthy
    // while indefinitely skipping required admission reverification.
    let reverification_config =
        resolve_admission_reverification_config(admission_reverification_config_from_env())?;
    let instance_id = MODULE_ARTIFACT_MAINTENANCE_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    let min_interval_ms = if cfg!(test) { 5 } else { 1_000 };
    let interval = Duration::from_millis(poll_interval_ms.max(min_interval_ms));

    if reverification_config.is_none() {
        info!(
            worker = "module_artifact_maintenance",
            instance_id,
            "Admission reverification endpoint is not configured; evidence refresh leg disabled"
        );
    }

    info!(
        worker = "module_artifact_maintenance",
        instance_id, poll_interval_ms, "Starting module artifact maintenance background worker"
    );

    let join_handle = tokio::spawn(async move {
        let control_plane = ModuleControlPlane::new(db);
        let mut verifier: Option<Arc<dyn TrustVerifier>> = None;
        // Keep tenant discovery fair across bounded maintenance passes. A
        // process restart starts at the first page; the durable candidate rows
        // remain authoritative and no tenant is lost when this cursor resets.
        let mut data_object_gc_tenant_cursor = None;
        // Keep only unfinished per-tenant rounds. Moving cursors between
        // rounds of tenant discovery also drops tenants no longer in the queue.
        let mut data_object_gc_previous = HashMap::<Uuid, ArtifactDataObjectGcCursor>::new();
        let mut data_object_gc_current = HashMap::new();
        // Admission reverification also scans bounded pages. Keep the last
        // examined installation ID so a persistent stale prefix or a large
        // fresh prefix cannot monopolize every maintenance pass.
        let mut admission_reverification_cursor = None;
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            if !may_admit_next_worker_operation(&stop_rx) {
                break;
            }
            tokio::select! {
                biased;
                changed = stop_rx.changed() => {
                    if changed.is_err() || !may_admit_next_worker_operation(&stop_rx) {
                        info!(
                            worker = "module_artifact_maintenance",
                            instance_id,
                            "Module artifact maintenance stopping"
                        );
                        break;
                    }
                }
                _ = ticker.tick() => {
                    if !may_admit_next_worker_operation(&stop_rx) {
                        info!(
                            worker = "module_artifact_maintenance",
                            instance_id,
                            "Module artifact maintenance received shutdown signal"
                        );
                        break;
                    }

                    // Published-blob garbage collection. The retention
                    // snapshot is reloaded per pass so holds recorded
                    // between passes protect bytes before any deletion.
                    match control_plane.artifact_blob_retention_policy().await {
                        Ok(policy) => {
                            // Loading the retention policy is preparation, not
                            // permission to begin destructive reconciliation.
                            // Shutdown may have arrived while that read waited.
                            if !may_admit_next_worker_operation(&stop_rx) {
                                break;
                            }
                            let reconciler = control_plane.artifact_blob_reconciler(storage.clone());
                            match reconciler.reconcile_published_blobs(&policy).await {
                                Ok(report) if report.has_changes() => {
                                    info!(
                                        worker = "module_artifact_maintenance",
                                        instance_id,
                                        scanned = report.scanned,
                                        referenced = report.referenced,
                                        retained_by_policy = report.retained_by_policy,
                                        newly_marked = report.newly_marked,
                                        pending_grace = report.pending_grace,
                                        claim_in_progress = report.claim_in_progress,
                                        revoked = report.revoked,
                                        raced_candidates = report.raced_candidates,
                                        deleted = report.deleted,
                                        held_digests = policy.held_digest_count(),
                                        "Reconciled published artifact blobs"
                                    );
                                }
                                Ok(_) => {}
                                Err(err) => {
                                    error!(
                                        worker = "module_artifact_maintenance",
                                        instance_id,
                                        error = %err,
                                        "Published artifact blob reconciliation failed"
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            error!(
                                worker = "module_artifact_maintenance",
                                instance_id,
                                error = %err,
                                "Loading the blob retention snapshot failed; no blob deletion this pass"
                            );
                        }
                    }

                    // The blob sweep may have blocked during shutdown. Finish
                    // that operation but never enter the next independent GC
                    // leg once admission of new work has closed.
                    if !may_admit_next_worker_operation(&stop_rx) {
                        break;
                    }

                    // Tenant data-object garbage collection. The
                    // retention-hold snapshot is loaded once for the pass
                    // (and only when at least one tenant has candidates),
                    // then reused for every tenant sweep.
                    let data_object_gc = control_plane.artifact_data_object_gc(storage.clone());
                    match data_object_gc
                        .tenants_with_candidates_after(
                            data_object_gc_tenant_cursor,
                            DATA_OBJECT_GC_TENANT_SCAN_LIMIT,
                        )
                        .await
                    {
                        Ok(tenant_ids) if !tenant_ids.is_empty() => {
                            if !may_admit_next_worker_operation(&stop_rx) {
                                break;
                            }
                            let next_cursor = next_data_object_gc_tenant_cursor(&tenant_ids);
                            match data_object_gc.load_ledger_retention_snapshot().await {
                                Ok(retention) => {
                                    let mut stopped_during_page = false;
                                    for tenant_id in tenant_ids {
                                        // A tenant sweep already underway must
                                        // finish; unstarted tenants remain
                                        // eligible for the next host instance.
                                        if !may_admit_next_worker_operation(&stop_rx) {
                                            stopped_during_page = true;
                                            break;
                                        }
                                        let mut cursor =
                                            data_object_gc_previous.remove(&tenant_id).unwrap_or_default();
                                        let sweep = data_object_gc
                                            .sweep_tenant(
                                                tenant_id,
                                                DATA_OBJECT_GC_CANDIDATES_PER_TENANT,
                                                &retention,
                                                &mut cursor,
                                            )
                                            .await;
                                        if !cursor.is_idle() {
                                            data_object_gc_current.insert(tenant_id, cursor);
                                        }
                                        match sweep {
                                            Ok(result) if result.deleted > 0 || result.retained > 0 => {
                                                info!(
                                                    worker = "module_artifact_maintenance",
                                                    instance_id,
                                                    tenant_id = %tenant_id,
                                                    deleted = result.deleted,
                                                    retained = result.retained,
                                                    held_namespaces = retention.held_namespace_count(),
                                                    "Swept tenant artifact data objects"
                                                );
                                            }
                                            Ok(_) => {}
                                            Err(err) => {
                                                error!(
                                                    worker = "module_artifact_maintenance",
                                                    instance_id,
                                                    tenant_id = %tenant_id,
                                                    error = %err,
                                                    "Tenant artifact data object sweep failed"
                                                );
                                            }
                                        }
                                    }
                                    // Advance even if one tenant sweep failed:
                                    // the failed tenant remains in the durable
                                    // inventory and is retried after the cursor
                                    // wraps, while later tenants get a turn.
                                    if !stopped_during_page {
                                        data_object_gc_tenant_cursor = next_cursor;
                                        if next_cursor.is_none() {
                                            data_object_gc_previous = std::mem::take(&mut data_object_gc_current);
                                        }
                                    }
                                }
                                Err(err) => {
                                    // Preserve the cursor so a failed snapshot
                                    // cannot skip an entirely unprocessed page.
                                    error!(
                                        worker = "module_artifact_maintenance",
                                        instance_id,
                                        error = %err,
                                        "Loading the data-object retention snapshot failed; no data-object deletion this pass"
                                    );
                                }
                            }
                        }
                        Ok(_) => {
                            // Reached the end of the live keyset inventory.
                            // Wrap on the next pass so newly queued work and
                            // previously failed/held tenants are revisited.
                            data_object_gc_tenant_cursor = None;
                            data_object_gc_previous = std::mem::take(&mut data_object_gc_current);
                        }
                        Err(err) => {
                            // A failed discovery must retry the same page.
                            error!(
                                worker = "module_artifact_maintenance",
                                instance_id,
                                error = %err,
                                "Tenant data-object GC discovery failed"
                            );
                        }
                    }

                    // Do not begin a separate verification leg after the
                    // tenant GC pass observes host shutdown.
                    if !may_admit_next_worker_operation(&stop_rx) {
                        break;
                    }

                    // Current-policy reverification of stale admissions.
                    if let Some(config) = &reverification_config {
                        if verifier.is_none() {
                            match connect_verifier(config).await {
                                Ok(connected) => {
                                    info!(
                                        worker = "module_artifact_maintenance",
                                        instance_id,
                                        "Connected to the artifact verification worker"
                                    );
                                    verifier = Some(connected);
                                }
                                Err(err) => {
                                    error!(
                                        worker = "module_artifact_maintenance",
                                        instance_id,
                                        error = %err,
                                        "Verification worker connection failed; reverification deferred to the next pass"
                                    );
                                }
                            }
                        }
                        // Establishing a verifier may be slow. A stop during
                        // that connection must not admit a fresh candidate scan.
                        if !may_admit_next_worker_operation(&stop_rx) {
                            break;
                        }
                        if let Some(verifier) = &verifier {
                            let service = control_plane.admission_reverification(
                                Arc::clone(verifier),
                                config.trust_policy,
                            );
                            match service
                                .list_stale_candidates_after(
                                    admission_reverification_cursor,
                                    ADMISSION_REVERIFICATIONS_PER_PASS,
                                )
                                .await
                            {
                                Ok(page) => {
                                    let next_cursor =
                                        if page.has_more { page.next_cursor } else { None };
                                    let mut stopped_during_page = false;
                                    for candidate in page.candidates {
                                        // Never start another external trust
                                        // reverification once the host is
                                        // stopping. The current call completes
                                        // before this check is reached.
                                        if !may_admit_next_worker_operation(&stop_rx) {
                                            stopped_during_page = true;
                                            break;
                                        }
                                        let idempotency_key = reverification_idempotency_key(
                                            candidate.installation_id,
                                            candidate.expected_revision,
                                            &config.trust_policy,
                                        );
                                        let context = ModuleCommandContext {
                                            actor_id: config.actor_id,
                                            tenant_id: match &candidate.scope {
                                                ModuleInstallationScope::Platform => None,
                                                ModuleInstallationScope::Tenant { tenant_id } => {
                                                    Some(*tenant_id)
                                                }
                                            },
                                            trace_id: format!(
                                                "module-maintenance:{idempotency_key}"
                                            ),
                                            correlation_id: idempotency_key,
                                            idempotency_key,
                                        };
                                        let request = ArtifactAdmissionReverificationCommand {
                                            installation_id: candidate.installation_id,
                                            scope: candidate.scope,
                                            expected_revision: candidate.expected_revision,
                                            context,
                                        };
                                        match service.reverify_admission(request).await {
                                            Ok(revision) => {
                                                info!(
                                                    worker = "module_artifact_maintenance",
                                                    instance_id,
                                                    installation_id = %candidate.installation_id,
                                                    revision,
                                                    "Reverified artifact admission under current policy"
                                                );
                                            }
                                            Err(ModuleInstallationError::AdmissionRevisionConflict(_)) => {
                                                info!(
                                                    worker = "module_artifact_maintenance",
                                                    instance_id,
                                                    installation_id = %candidate.installation_id,
                                                    "Admission changed concurrently; reverification will re-evaluate on the next pass"
                                                );
                                            }
                                            Err(err) => {
                                                error!(
                                                    worker = "module_artifact_maintenance",
                                                    instance_id,
                                                    installation_id = %candidate.installation_id,
                                                    error = %err,
                                                    "Artifact admission reverification failed"
                                                );
                                            }
                                        }
                                    }
                                    // Failed candidates remain stale and are
                                    // retried after wrap; advancing this page
                                    // lets later installations receive a turn.
                                    if !stopped_during_page
                                        && may_admit_next_worker_operation(&stop_rx)
                                    {
                                        admission_reverification_cursor = next_cursor;
                                    }
                                }
                                Err(err) => {
                                    // A failed scan must retry the same page.
                                    error!(
                                        worker = "module_artifact_maintenance",
                                        instance_id,
                                        error = %err,
                                        "Stale admission candidate scan failed"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        // The loop has stopped admitting work and awaited its current pass.
        // Only a current durable cutover may receive the local CAS receipt.
        // Failure remains visible and must not be interpreted as shutdown proof.
        match control_plane
            .artifact_storage_cutover()
            .acknowledge_legacy_worker_shutdown_if_draining()
            .await
        {
            Ok(Some(receipt)) => info!(
                worker = "module_artifact_maintenance",
                instance_id,
                worker_instance_id = %receipt.worker_instance_id,
                drain_id = %receipt.drain_id,
                "Acknowledged local legacy CAS writer shutdown"
            ),
            Ok(None) => {}
            Err(err) => error!(
                worker = "module_artifact_maintenance",
                instance_id,
                error = %err,
                "Legacy CAS writer shutdown acknowledgement failed"
            ),
        }
    });

    Ok(ModuleArtifactMaintenanceHandle {
        instance_id,
        join_handle,
    })
}

fn next_data_object_gc_tenant_cursor(tenant_ids: &[Uuid]) -> Option<Uuid> {
    if tenant_ids.len() == DATA_OBJECT_GC_TENANT_SCAN_LIMIT as usize {
        tenant_ids.last().copied()
    } else {
        None
    }
}

#[cfg(test)]
mod startup_configuration_tests {
    use super::*;

    #[test]
    fn absent_reverification_configuration_is_explicitly_optional() {
        assert!(
            resolve_admission_reverification_config(None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn malformed_configured_reverification_cannot_be_silently_disabled() {
        let result = resolve_admission_reverification_config(Some(Err(
            "RUSTOK_MODULE_MAINTENANCE_TRUST_POLICY_REVISION must be positive".to_string(),
        )));
        let error = match result {
            Err(error) => error,
            Ok(_) => panic!("misconfigured security verifier must reject worker startup"),
        };
        assert!(error.contains("TRUST_POLICY_REVISION"), "{error}");
    }

    #[test]
    fn tenant_gc_cursor_advances_full_pages_and_wraps_after_short_pages() {
        let full_page: Vec<_> = (1..=DATA_OBJECT_GC_TENANT_SCAN_LIMIT as u128)
            .map(Uuid::from_u128)
            .collect();
        assert_eq!(
            next_data_object_gc_tenant_cursor(&full_page),
            full_page.last().copied()
        );
        assert_eq!(
            next_data_object_gc_tenant_cursor(&full_page[..full_page.len() - 1]),
            None
        );
        assert_eq!(next_data_object_gc_tenant_cursor(&[]), None);
    }
}
