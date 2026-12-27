use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use futures_util::FutureExt;
use rustok_installer::{
    DEFAULT_INSTALL_LOCK_TTL_SECS, DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_CODE,
    DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_MESSAGE, InstallApplyOptions, InstallApplyOutput,
    InstallComposition, InstallDeploymentPort, InstallDistributionBinding, InstallExecutor,
    InstallPlan, MAX_INSTALL_LOCK_TTL_SECS, bind_instance_placement, build_install_lock_owner,
    evaluate_preflight_with_host_capabilities, is_valid_install_lock_ttl_secs,
    load_base_distribution_receipt, redact_install_plan,
};
use rustok_installer_persistence::{
    HTTP_INSTALL_JOB_RECOVERY_REQUIRED_MESSAGE, InstallHttpJobModel, InstallStepReceiptItem,
    InstallerDeployment, InstallerPersistenceService, SeaOrmInstallerPorts,
};
use rustok_web::HttpError;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::common::is_production_security_mode;
use crate::error::{Error, Result, http_error};
use crate::installer_execution::ServerInstallExecutor;
use crate::services::server_runtime_context::ServerRuntimeContext;

const INSTALLER_COMPLETION_CONFLICT: &str = "installer setup already completed";
const INSTALLER_JOB_FAILURE_MESSAGE: &str =
    "installer apply failed; inspect durable installer receipts for recovery details";
const INSTALLER_HTTP_JOB_CREATE_MAX_ATTEMPTS: u32 = 3;
const INSTALLER_HTTP_JOB_FINALIZE_MAX_ATTEMPTS: u32 = 5;
const INSTALLER_HTTP_JOB_RETRY_BASE_DELAY_MS: u64 = 100;
const INSTALLER_HTTP_JOB_RETRY_MAX_DELAY_MS: u64 = 1_000;
const INSTALLER_HTTP_JOB_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const INSTALLER_HTTP_JOB_STALE_AFTER_SECS: i64 = 300;
#[derive(Debug, Serialize)]
pub struct InstallPlanResponse {
    pub redacted_plan: serde_json::Value,
}

#[derive(Debug, Serialize)]
struct InstallCompositionPreviewResponse {
    modules: Vec<String>,
    optional_modules: Vec<String>,
    review_hash: String,
    build_blocked: bool,
    missing_from_admitted_build: Vec<String>,
    additional_in_admitted_build: Vec<String>,
    candidate_manifest_toml: Option<String>,
    candidate_manifest_sha256: Option<String>,
    candidate_build_error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct InstallPresetReview {
    pub selection: rustok_modules::ModulePresetSelection,
    pub review_hash: String,
}

#[derive(Debug, Serialize)]
pub struct InstallPreflightResponse {
    pub passed: bool,
    pub report: rustok_installer::PreflightReport,
    pub redacted_plan: serde_json::Value,
}

#[derive(Debug, Deserialize)]
pub struct InstallApplyRequest {
    pub plan: InstallPlan,
    #[serde(default)]
    pub preset_review: Option<InstallPresetReview>,
    /// Optional diagnostic label; the host appends unique job/attempt IDs before using it as a lease owner.
    pub lock_owner: Option<String>,
    pub lock_ttl_secs: Option<i64>,
    pub pg_admin_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallJobState {
    Running,
    Succeeded,
    Failed,
    RecoveryRequired,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallApplyJobResponse {
    pub job_id: Uuid,
    pub status: InstallJobState,
    pub submitted_at: DateTime<Utc>,
    pub status_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallJobStatusResponse {
    pub job_id: Uuid,
    pub status: InstallJobState,
    pub submitted_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub session_id: Option<Uuid>,
    pub tenant_id: Option<Uuid>,
    pub output: Option<InstallApplyOutput>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct InstallReceiptsResponse {
    pub session_id: Uuid,
    pub receipts: Vec<InstallStepReceiptItem>,
}

#[derive(Debug, Serialize)]
pub struct InstallStatusResponse {
    pub status: String,
    pub initialized: bool,
    pub completed: bool,
    pub session_id: Option<Uuid>,
    pub tenant_id: Option<Uuid>,
    pub lock_owner: Option<String>,
    pub lock_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub completed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub job_id: Option<Uuid>,
    pub job_status: Option<InstallJobState>,
}

async fn status(State(ctx): State<ServerRuntimeContext>) -> Result<Json<InstallStatusResponse>> {
    tracing::debug!("Handling installer status request");
    let persistence = InstallerPersistenceService::new(ctx.db_clone());

    let latest_job = match persistence.latest_http_job().await {
        Ok(job) => job,
        Err(error) if installer_http_job_schema_missing(&error) => None,
        Err(error) => return Err(installer_storage_failure("status.latest_job", error)),
    };
    let succeeded = has_successful_host_install(&persistence, true)
        .await
        .map_err(|error| installer_storage_failure("status.host_completion", error))?;
    let completed = match persistence.has_completed_session().await {
        Ok(completed) => completed,
        Err(error) if installer_schema_missing(&error) => {
            return match latest_job.as_ref() {
                Some(job) => Ok(Json(install_status_from_job(job, false, succeeded)?)),
                None => Ok(Json(InstallStatusResponse {
                    status: "not_initialized".to_string(),
                    initialized: false,
                    completed: succeeded,
                    session_id: None,
                    tenant_id: None,
                    lock_owner: None,
                    lock_expires_at: None,
                    completed_at: None,
                    job_id: None,
                    job_status: None,
                })),
            };
        }
        Err(error) => return Err(installer_storage_failure("status.completion", error)),
    };
    let latest_session = persistence
        .latest_session()
        .await
        .map_err(|error| installer_storage_failure("status.latest_session", error))?;

    if let Some(job) = latest_job.as_ref()
        && !latest_session
            .as_ref()
            .is_some_and(|session| job.session_id == Some(session.id))
    {
        return Ok(Json(install_status_from_job(
            job,
            latest_session.is_some(),
            completed || succeeded,
        )?));
    }

    match latest_session {
        Some(session) => Ok(Json(InstallStatusResponse {
            status: session.status,
            initialized: true,
            completed: completed
                || succeeded
                || latest_job
                    .as_ref()
                    .is_some_and(|job| job.status == "succeeded"),
            session_id: Some(session.id),
            tenant_id: session.tenant_id,
            lock_owner: session.lock_owner,
            lock_expires_at: session.lock_expires_at,
            completed_at: session.completed_at,
            job_id: latest_job.as_ref().map(|job| job.id),
            job_status: latest_job
                .as_ref()
                .map(|job| install_job_state(&job.status))
                .transpose()?,
        })),
        None => match latest_job.as_ref() {
            Some(job) => Ok(Json(install_status_from_job(
                job,
                true,
                completed || succeeded,
            )?)),
            None => Ok(Json(InstallStatusResponse {
                status: "not_started".to_string(),
                initialized: true,
                completed: completed || succeeded,
                session_id: None,
                tenant_id: None,
                lock_owner: None,
                lock_expires_at: None,
                completed_at: None,
                job_id: None,
                job_status: None,
            })),
        },
    }
}

fn install_status_from_job(
    job: &InstallHttpJobModel,
    initialized: bool,
    completed: bool,
) -> Result<InstallStatusResponse> {
    Ok(InstallStatusResponse {
        status: job.status.clone(),
        initialized,
        completed: completed || job.status == "succeeded",
        session_id: job.session_id,
        tenant_id: job.tenant_id,
        lock_owner: None,
        lock_expires_at: None,
        completed_at: job.finished_at,
        job_id: Some(job.id),
        job_status: Some(install_job_state(&job.status)?),
    })
}

async fn plan(
    headers: HeaderMap,
    State(ctx): State<ServerRuntimeContext>,
    Json(plan): Json<InstallPlan>,
) -> Result<Json<InstallPlanResponse>> {
    tracing::debug!(environment = ?plan.environment, "Handling installer plan request");
    require_setup_token(&headers)?;
    ensure_setup_not_completed(&ctx).await?;
    let plan = bind_host_install_plan(&ctx, plan).await?;
    Ok(Json(InstallPlanResponse {
        redacted_plan: redact_install_plan(&plan),
    }))
}

/// Named distribution inputs are distinct from functional presets. Read the
/// checked-in build manifests rather than maintaining a second owner roster.
#[derive(Debug, Serialize)]
struct InstallerDistributionProfile {
    id: &'static str,
    label: &'static str,
    optional_roots: Vec<String>,
}

fn installer_distribution_profiles()
-> std::result::Result<Vec<InstallerDistributionProfile>, toml::de::Error> {
    [
        (
            "core",
            "Core",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../modules.browser-smoke.toml"
            )),
        ),
        (
            "content",
            "Content",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../modules.content.toml"
            )),
        ),
        (
            "digital_case",
            "Digital Case",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../modules.digital-case.toml"
            )),
        ),
    ]
    .into_iter()
    .map(|(id, label, source)| {
        let manifest: rustok_manifest::ModulesManifest = toml::from_str(source)?;
        Ok(InstallerDistributionProfile {
            id,
            label,
            optional_roots: manifest
                .modules
                .into_iter()
                .filter(|(_, spec)| !spec.required)
                .map(|(slug, _)| slug)
                .collect(),
        })
    })
    .collect()
}

/// The single functional preset catalog and the native build already admitted
/// by this host. A wizard must not invent a second graph or imply a download.
async fn composition_catalog(
    headers: HeaderMap,
    State(ctx): State<ServerRuntimeContext>,
) -> Result<Json<serde_json::Value>> {
    use crate::modules::manifest::ManifestManager;
    require_setup_token(&headers)?;
    ensure_setup_not_completed(&ctx).await?;
    let manifest = ManifestManager::load()
        .map_err(|error| installer_storage_failure("load composition catalog", error))?;
    let registry = ctx
        .shared_get::<rustok_core::ModuleRegistry>()
        .ok_or_else(|| internal_error("admitted build registry is unavailable"))?;
    let admitted_modules = registry
        .modules()
        .map(|module| module.slug().to_owned())
        .collect::<std::collections::BTreeSet<_>>();
    let mut optional_modules = Vec::new();
    for slug in &admitted_modules {
        let spec = manifest.modules.get(slug).ok_or_else(|| {
            internal_error("admitted build module is missing from the composition catalog")
        })?;
        if !spec.required && !registry.is_core(slug) {
            optional_modules.push(slug.clone());
        }
    }
    Ok(Json(serde_json::json!({
        "catalog": rustok_modules::module_preset_catalog(),
        "distribution_profiles": installer_distribution_profiles()
            .map_err(|error| installer_storage_failure("load distribution profiles", error))?,
        "admitted_modules": admitted_modules,
        "optional_modules": optional_modules,
    })))
}

fn composition_preview_response(
    registry: &rustok_core::ModuleRegistry,
    preview: crate::modules::manifest::NativePresetPreview,
) -> InstallCompositionPreviewResponse {
    let selected = preview
        .modules
        .keys()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    let admitted = registry
        .modules()
        .map(|module| module.slug().to_owned())
        .collect::<std::collections::BTreeSet<_>>();
    let missing_from_admitted_build = selected.difference(&admitted).cloned().collect::<Vec<_>>();
    let additional_in_admitted_build = admitted.difference(&selected).cloned().collect::<Vec<_>>();
    let optional_modules = preview
        .modules
        .iter()
        .filter(|(slug, spec)| !spec.required && !registry.is_core(slug))
        .map(|(slug, _)| slug.clone())
        .collect();
    // Export only an independently valid build candidate; matching the running
    // artifact remains a separate, mandatory gate for Apply.
    let (candidate_manifest_toml, candidate_build_error) = match &preview.build_blocker {
        Some(error) => (None, Some(error.to_string())),
        None => match toml::to_string_pretty(&preview.candidate_manifest) {
            Ok(manifest) => (Some(manifest), None),
            Err(_) => (
                None,
                Some("Could not export reviewed build manifest".to_owned()),
            ),
        },
    };
    let candidate_manifest_sha256 = candidate_manifest_toml.as_ref().map(|manifest| {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(manifest.as_bytes()))
    });
    InstallCompositionPreviewResponse {
        modules: selected.into_iter().collect(),
        optional_modules,
        review_hash: preview.review_hash,
        build_blocked: preview.build_blocker.is_some()
            || !missing_from_admitted_build.is_empty()
            || !additional_in_admitted_build.is_empty(),
        missing_from_admitted_build,
        additional_in_admitted_build,
        candidate_manifest_toml,
        candidate_manifest_sha256,
        candidate_build_error,
    }
}

/// Calculate the target before building or binding an immutable release.
/// The install apply endpoint still requires an admitted host distribution.
async fn composition_preview(
    headers: HeaderMap,
    State(ctx): State<ServerRuntimeContext>,
    Json(selection): Json<rustok_modules::ModulePresetSelection>,
) -> Result<Json<InstallCompositionPreviewResponse>> {
    use crate::modules::manifest::{ManifestManager, NativePresetPreviewError};
    require_setup_token(&headers)?;
    ensure_setup_not_completed(&ctx).await?;
    let template = ManifestManager::load()
        .map_err(|error| installer_storage_failure("load composition template", error))?;
    let preview = ManifestManager::preview_initial_presets(&template, &selection).map_err(
        |error| match error {
            NativePresetPreviewError::Selection(error) => bad_request_error(error.to_string()),
            error => installer_storage_failure("preview composition", error),
        },
    )?;
    let registry = ctx
        .shared_get::<rustok_core::ModuleRegistry>()
        .ok_or_else(|| internal_error("admitted build registry is unavailable"))?;
    Ok(Json(composition_preview_response(&registry, preview)))
}

async fn preflight(
    headers: HeaderMap,
    State(ctx): State<ServerRuntimeContext>,
    Json(plan): Json<InstallPlan>,
) -> Result<Json<InstallPreflightResponse>> {
    tracing::debug!(environment = ?plan.environment, "Handling installer preflight request");
    require_setup_token(&headers)?;
    ensure_setup_not_completed(&ctx).await?;
    let plan = bind_host_install_plan(&ctx, plan).await?;
    let deployment = ctx.shared_get::<InstallerDeployment>().unwrap_or_default();
    let report = evaluate_preflight_with_host_capabilities(
        &plan,
        deployment.supports_distribution_deployment(),
        SeaOrmInstallerPorts::event_delivery_available(plan.topology.event_delivery),
    );
    Ok(Json(InstallPreflightResponse {
        passed: report.passed(),
        report,
        redacted_plan: redact_install_plan(&plan),
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActiveInstallerJobHandle(Uuid);

impl ActiveInstallerJobHandle {
    #[must_use]
    pub fn id(&self) -> Uuid {
        self.0
    }
}

struct InstallerJobRuntimeGuard {
    ctx: ServerRuntimeContext,
    job_id: Uuid,
}

impl Drop for InstallerJobRuntimeGuard {
    fn drop(&mut self) {
        if self
            .ctx
            .shared_get::<ActiveInstallerJobHandle>()
            .is_some_and(|active| active.id() == self.job_id)
        {
            self.ctx.shared_remove::<ActiveInstallerJobHandle>();
        }
    }
}

fn installer_http_job_retry_delay(attempt: u32) -> Duration {
    let exponent = attempt.saturating_sub(1).min(4);
    let multiplier = 1_u64 << exponent;
    Duration::from_millis(
        INSTALLER_HTTP_JOB_RETRY_BASE_DELAY_MS
            .saturating_mul(multiplier)
            .min(INSTALLER_HTTP_JOB_RETRY_MAX_DELAY_MS),
    )
}

/// A lost database response after INSERT is ambiguous. Retry the same job ID
/// and reconcile by reading the exact row before deciding the claim failed.
async fn create_http_job_with_retry(
    persistence: &InstallerPersistenceService,
    job_id: Uuid,
    submitted_at: DateTime<Utc>,
) -> std::result::Result<InstallHttpJobModel, sea_orm::DbErr> {
    let mut last_error = None;
    for attempt in 1..=INSTALLER_HTTP_JOB_CREATE_MAX_ATTEMPTS {
        match persistence
            .create_http_job(job_id, job_id, submitted_at)
            .await
        {
            Ok(job) => return Ok(job),
            Err(error) => match persistence.get_http_job(job_id).await {
                Ok(Some(existing))
                    if existing.status == "running"
                        && existing.session_id == Some(job_id)
                        && existing.submitted_at.timestamp_micros()
                            == submitted_at.timestamp_micros() =>
                {
                    return Ok(existing);
                }
                Ok(Some(_)) => return Err(error),
                Ok(None) => last_error = Some(error),
                Err(read_error) => last_error = Some(read_error),
            },
        }

        if attempt < INSTALLER_HTTP_JOB_CREATE_MAX_ATTEMPTS {
            tokio::time::sleep(installer_http_job_retry_delay(attempt)).await;
        }
    }

    Err(last_error.unwrap_or_else(|| {
        sea_orm::DbErr::Custom("installer HTTP job creation exhausted its retry budget".to_string())
    }))
}

/// Terminal state writes are idempotent at the HTTP-job boundary. If a commit
/// response is lost, a read-after-error recognizes the already committed state;
/// if the row remains running, the safe CAS is retried with bounded backoff.
async fn finish_http_job_succeeded_with_retry(
    persistence: &InstallerPersistenceService,
    job_id: Uuid,
    output: &InstallApplyOutput,
) -> std::result::Result<(), sea_orm::DbErr> {
    let mut last_error = None;
    for attempt in 1..=INSTALLER_HTTP_JOB_FINALIZE_MAX_ATTEMPTS {
        match persistence
            .finish_http_job_succeeded(job_id, output.session_id, output.tenant_id, output)
            .await
        {
            Ok(_) => return Ok(()),
            Err(error) => match persistence.get_http_job(job_id).await {
                Ok(Some(job))
                    if job.status == "succeeded"
                        && job.session_id == Some(output.session_id)
                        && job.tenant_id == output.tenant_id =>
                {
                    return Ok(());
                }
                Ok(Some(job)) if job.status == "running" => last_error = Some(error),
                Ok(Some(_)) | Ok(None) => return Err(error),
                Err(read_error) => last_error = Some(read_error),
            },
        }

        if attempt < INSTALLER_HTTP_JOB_FINALIZE_MAX_ATTEMPTS {
            tokio::time::sleep(installer_http_job_retry_delay(attempt)).await;
        }
    }

    Err(last_error.unwrap_or_else(|| {
        sea_orm::DbErr::Custom(
            "installer HTTP job success finalization exhausted its retry budget".to_string(),
        )
    }))
}

async fn finish_http_job_recovery_required_with_retry(
    persistence: &InstallerPersistenceService,
    job_id: Uuid,
) -> std::result::Result<(), sea_orm::DbErr> {
    let mut last_error = None;
    for attempt in 1..=INSTALLER_HTTP_JOB_FINALIZE_MAX_ATTEMPTS {
        match persistence.finish_http_job_recovery_required(job_id).await {
            Ok(_) => return Ok(()),
            Err(error) => match persistence.get_http_job(job_id).await {
                Ok(Some(job)) if job.status == "recovery_required" => return Ok(()),
                Ok(Some(job)) if job.status == "running" => last_error = Some(error),
                // A concurrent terminal success/failure is authoritative; never overwrite it.
                Ok(Some(job)) if job.status == "succeeded" => return Ok(()),
                Ok(Some(_)) | Ok(None) => return Err(error),
                Err(read_error) => last_error = Some(read_error),
            },
        }

        if attempt < INSTALLER_HTTP_JOB_FINALIZE_MAX_ATTEMPTS {
            tokio::time::sleep(installer_http_job_retry_delay(attempt)).await;
        }
    }

    Err(last_error.unwrap_or_else(|| {
        sea_orm::DbErr::Custom(
            "installer HTTP job recovery finalization exhausted its retry budget".to_string(),
        )
    }))
}

async fn finish_http_job_failed_with_retry(
    persistence: &InstallerPersistenceService,
    job_id: Uuid,
) -> std::result::Result<(), sea_orm::DbErr> {
    let mut last_error = None;
    for attempt in 1..=INSTALLER_HTTP_JOB_FINALIZE_MAX_ATTEMPTS {
        match persistence
            .finish_http_job_failed(job_id, INSTALLER_JOB_FAILURE_MESSAGE)
            .await
        {
            Ok(_) => return Ok(()),
            Err(error) => match persistence.get_http_job(job_id).await {
                Ok(Some(job)) if job.status == "failed" => return Ok(()),
                Ok(Some(job)) if job.status == "running" => last_error = Some(error),
                Ok(Some(_)) | Ok(None) => return Err(error),
                Err(read_error) => last_error = Some(read_error),
            },
        }

        if attempt < INSTALLER_HTTP_JOB_FINALIZE_MAX_ATTEMPTS {
            tokio::time::sleep(installer_http_job_retry_delay(attempt)).await;
        }
    }

    Err(last_error.unwrap_or_else(|| {
        sea_orm::DbErr::Custom(
            "installer HTTP job failure finalization exhausted its retry budget".to_string(),
        )
    }))
}

/// On a failed INSERT acknowledgement, the host has not entered any installer
/// side effects. A previously committed `running` row may still exist, so
/// settle only this exact HTTP submission before releasing the local slot.
/// A missing row is safe; a different identity or terminal state is not.
async fn settle_unstarted_http_job_after_creation_failure(
    persistence: &InstallerPersistenceService,
    job_id: Uuid,
    submitted_at: DateTime<Utc>,
) -> std::result::Result<(), sea_orm::DbErr> {
    let mut last_error = None;
    for attempt in 1..=INSTALLER_HTTP_JOB_FINALIZE_MAX_ATTEMPTS {
        let transition = persistence
            .finish_unstarted_http_job_failed(job_id, job_id, submitted_at)
            .await;
        if matches!(&transition, Ok(true)) {
            return Ok(());
        }

        match persistence.get_http_job(job_id).await {
            Ok(None) => return Ok(()),
            Ok(Some(job))
                if job.session_id == Some(job_id)
                    && job.submitted_at.timestamp_micros() == submitted_at.timestamp_micros() =>
            {
                match job.status.as_str() {
                    "failed" => return Ok(()),
                    "running" => {
                        last_error = Some(transition.err().unwrap_or_else(|| {
                            sea_orm::DbErr::Custom(
                                "unstarted installer HTTP job failed its conditional cleanup"
                                    .to_string(),
                            )
                        }));
                    }
                    _ => {
                        return Err(sea_orm::DbErr::Custom(
                            "unstarted installer HTTP job has an unexpected terminal state"
                                .to_string(),
                        ));
                    }
                }
            }
            Ok(Some(_)) => {
                return Err(sea_orm::DbErr::Custom(
                    "unstarted installer HTTP job identity changed before cleanup".to_string(),
                ));
            }
            Err(error) => last_error = Some(error),
        }

        if attempt < INSTALLER_HTTP_JOB_FINALIZE_MAX_ATTEMPTS {
            tokio::time::sleep(installer_http_job_retry_delay(attempt)).await;
        }
    }

    Err(last_error.unwrap_or_else(|| {
        sea_orm::DbErr::Custom(
            "unstarted installer HTTP job cleanup exhausted its retry budget".to_string(),
        )
    }))
}

/// Keep heartbeat and execution in the same runtime-owned task. Losing the
/// heartbeat must not cancel an admitted installer operation; completing or
/// aborting execution must drop any pending heartbeat.
async fn run_installer_execution_with_heartbeat<F, H>(execute: F, heartbeat: H)
where
    F: Future<Output = ()>,
    H: Future<Output = ()>,
{
    tokio::pin!(execute);
    tokio::select! {
        biased;
        _ = &mut execute => {}
        _ = heartbeat => execute.await,
    }
}

/// The request may be cancelled after admission. The runtime JoinSet owns the
/// claim-to-execution task and its heartbeat; shutdown drains both together.
async fn await_installer_job_with_heartbeat<F>(
    persistence: InstallerPersistenceService,
    job_id: Uuid,
    execute: F,
) where
    F: Future<Output = ()>,
{
    let heartbeat = async move {
        let result = AssertUnwindSafe(async {
            let mut interval = tokio::time::interval(INSTALLER_HTTP_JOB_HEARTBEAT_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval.tick().await;

            loop {
                interval.tick().await;
                match persistence.heartbeat_http_job(job_id).await {
                    Ok(true) => {}
                    Ok(false) => {
                        tracing::warn!(
                            %job_id,
                            "Installer HTTP job heartbeat lost its running-state fence; execution remains quarantined"
                        );
                        break;
                    }
                    Err(_error) => {
                        tracing::warn!(
                            %job_id,
                            "Installer HTTP job heartbeat failed; durable stale-job reconciliation remains fail-closed"
                        );
                    }
                }
            }
        })
        .catch_unwind()
        .await;
        if result.is_err() {
            tracing::error!(%job_id, "Installer HTTP job heartbeat panicked");
        }
    };

    run_installer_execution_with_heartbeat(execute, heartbeat).await;
}

fn spawn_persisted_installer_job<F>(
    ctx: ServerRuntimeContext,
    persistence: InstallerPersistenceService,
    job_id: Uuid,
    submitted_at: DateTime<Utc>,
    execute: F,
) -> Option<tokio::sync::oneshot::Receiver<std::result::Result<(), sea_orm::DbErr>>>
where
    F: Future<Output = ()> + Send + 'static,
{
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let stop = crate::services::app_lifecycle::StopHandle::ensure(&ctx);
    let guard = InstallerJobRuntimeGuard {
        ctx: ctx.clone(),
        job_id,
    };
    let executor_started = Arc::new(AtomicBool::new(false));
    let executor_started_in_task = Arc::clone(&executor_started);
    let persistence_for_recovery = persistence.clone();
    let submitted_at_for_recovery = submitted_at;

    let task = async move {
        let _guard = guard;
        let task_result = AssertUnwindSafe(async move {
            let creation = match create_http_job_with_retry(&persistence, job_id, submitted_at).await {
                Ok(_) => {
                    // The initial request check may have raced a previous installation
                    // finishing on another replica. The running claim now excludes other
                    // HTTP jobs; re-read permanent completion before executing anything.
                    match has_completed_setup(&persistence, false).await {
                        Ok(false) => Ok(()),
                        Ok(true) => Err(sea_orm::DbErr::Custom(INSTALLER_COMPLETION_CONFLICT.to_owned())),
                        Err(error) => Err(error),
                    }
                }
                Err(error) => Err(error),
            };
            let created = creation.is_ok();
            if let Err(_dropped) = ready_tx.send(creation) {
                tracing::warn!("installer HTTP job receiver was dropped before readiness signal");
            }
            if !created {
                // No executor work has begun. Reconcile any INSERT whose
                // acknowledgement was lost before dropping local admission.
                if let Err(_error) = settle_unstarted_http_job_after_creation_failure(
                    &persistence,
                    job_id,
                    submitted_at,
                )
                .await
                {
                    tracing::error!(
                        %job_id,
                        "Unstarted installer HTTP job may need operator reconciliation after claim failure"
                    );
                }
                return;
            }

            if stop.is_stopping() {
                // No installer side effects have started yet, so closing only
                // this exact durable claim is safe during shutdown.
                if let Err(_error) = settle_unstarted_http_job_after_creation_failure(
                    &persistence,
                    job_id,
                    submitted_at,
                )
                .await
                {
                    tracing::error!(
                        %job_id,
                        "Failed to mark unstarted installer job as failed during shutdown"
                    );
                }
                return;
            }

            executor_started_in_task.store(true, Ordering::Release);
            await_installer_job_with_heartbeat(persistence.clone(), job_id, execute).await;
        })
        .catch_unwind()
        .await;

        if task_result.is_err() {
            tracing::error!(%job_id, "Installer HTTP job task panicked outside the executor boundary");
            if !executor_started.load(Ordering::Acquire) {
                if let Err(_error) = settle_unstarted_http_job_after_creation_failure(
                    &persistence_for_recovery,
                    job_id,
                    submitted_at_for_recovery,
                )
                .await
                {
                    tracing::error!(
                        %job_id,
                        "Failed to persist the interrupted pre-execution installer job state"
                    );
                }
            } else if let Err(_error) =
                finish_http_job_recovery_required_with_retry(&persistence_for_recovery, job_id)
                    .await
            {
                tracing::error!(
                    %job_id,
                    "Failed to quarantine an installer job after an unexpected task panic"
                );
            }
        }
    };

    if crate::services::app_lifecycle::spawn_installer_job_task(&ctx, task) {
        Some(ready_rx)
    } else {
        None
    }
}

fn require_installer_not_stopping(ctx: &ServerRuntimeContext) -> Result<()> {
    if crate::services::app_lifecycle::StopHandle::ensure(ctx).is_stopping() {
        return Err(http_error(HttpError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "installer_stopping",
            "Installer is unavailable while the server is stopping",
        )));
    }
    Ok(())
}

fn validate_http_lock_ttl_secs(requested: Option<i64>) -> Result<i64> {
    let ttl_secs = requested.unwrap_or(DEFAULT_INSTALL_LOCK_TTL_SECS);
    if !is_valid_install_lock_ttl_secs(ttl_secs) {
        return Err(http_error(HttpError::new(
            StatusCode::BAD_REQUEST,
            "invalid_lock_ttl",
            format!("lock_ttl_secs must be between 1 and {MAX_INSTALL_LOCK_TTL_SECS} seconds"),
        )));
    }
    Ok(ttl_secs)
}

fn require_installer_deployment(available: bool) -> Result<()> {
    if !available {
        return Err(http_error(
            HttpError::service_unavailable(
                DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_CODE,
                DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_MESSAGE,
            )
            .with_retryable(false),
        ));
    }
    Ok(())
}

async fn apply(
    headers: HeaderMap,
    State(ctx): State<ServerRuntimeContext>,
    Json(request): Json<InstallApplyRequest>,
) -> Result<(StatusCode, Json<InstallApplyJobResponse>)> {
    tracing::debug!(environment = ?request.plan.environment, "Handling installer apply request");
    require_setup_token(&headers)?;
    ensure_setup_not_completed(&ctx).await?;
    require_installer_not_stopping(&ctx)?;
    let lock_ttl_secs = validate_http_lock_ttl_secs(request.lock_ttl_secs)?;

    if let Some(active) = ctx.shared_get::<ActiveInstallerJobHandle>() {
        tracing::warn!(active_job_id = %active.id(), "Installer job rejected: job already in progress");
        return Err(http_error(HttpError::new(
            StatusCode::CONFLICT,
            "installer_running",
            "An installation job is already running",
        )));
    }

    // Do not persist a job or bind a target release when the owner-controlled
    // rollout cannot run. The executor also enforces this as defense in depth.
    let deployment = ctx.shared_get::<InstallerDeployment>().unwrap_or_default();
    let deployment_available = deployment.supports_distribution_deployment();
    require_installer_deployment(deployment_available)?;
    if !SeaOrmInstallerPorts::event_delivery_available(request.plan.topology.event_delivery) {
        return Err(bad_request_error(
            rustok_installer::EVENT_DELIVERY_UNAVAILABLE_MESSAGE,
        ));
    }

    let persistence = InstallerPersistenceService::new(ctx.db_clone());
    reconcile_stale_installer_jobs(&persistence).await?;
    require_no_unresolved_http_install_job(persistence.has_unresolved_http_job().await)?;

    if let Some(review) = &request.preset_review {
        use crate::modules::manifest::{ManifestManager, NativePresetPreviewError};
        let template = ManifestManager::load()
            .map_err(|error| installer_storage_failure("load composition template", error))?;
        let preview = ManifestManager::recheck_initial_preset_review(
            &template,
            &review.selection,
            &review.review_hash,
        )
        .map_err(|error| match error {
            NativePresetPreviewError::Selection(error) => bad_request_error(error.to_string()),
            NativePresetPreviewError::StaleReview => {
                bad_request_error("Composition review is stale. Preview again.")
            }
            error => installer_storage_failure("recheck composition preview", error),
        })?;
        let registry = ctx
            .shared_get::<rustok_core::ModuleRegistry>()
            .ok_or_else(|| internal_error("admitted build registry is unavailable"))?;
        let reviewed = composition_preview_response(&registry, preview);
        let mut enable = request.plan.modules.enable.clone();
        enable.sort();
        if reviewed.build_blocked
            || enable != reviewed.optional_modules
            || !request.plan.modules.disable.is_empty()
        {
            return Err(bad_request_error(
                "Install plan does not match the reviewed admitted build; prepare the exact build and preview again.",
            ));
        }
    }
    let plan = bind_host_install_plan(&ctx, request.plan).await?;
    let job_id = rustok_core::generate_id();
    let submitted_at = Utc::now();
    let attempt_id = Uuid::new_v4();
    let lock_owner = build_install_lock_owner(
        request
            .lock_owner
            .as_deref()
            .filter(|label| !label.trim().is_empty())
            .or(Some("http")),
        Some(job_id),
        attempt_id,
    );
    let apply_options = InstallApplyOptions {
        session_id: Some(job_id),
        lock_owner,
        lock_ttl_secs,
        pg_admin_url: request.pg_admin_url,
        bootstrap_public_key_base64: configured_value(
            "RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY",
        )?,
    };
    let registry = ctx
        .shared_get::<rustok_core::ModuleRegistry>()
        .ok_or_else(|| {
            Error::Message(
                "static module registry is unavailable before installer execution".to_string(),
            )
        })?;
    let executor = ServerInstallExecutor::new(registry, deployment);

    // All fallible preparation ends before the local reservation. The durable
    // claim and its execution are then owned by the runtime task registry, never
    // by the cancelable HTTP request future.
    require_installer_not_stopping(&ctx)?;
    if !ctx.shared_insert_if_absent(ActiveInstallerJobHandle(job_id)) {
        return Err(http_error(HttpError::new(
            StatusCode::CONFLICT,
            "installer_running",
            "An installation job is already running",
        )));
    }

    let persisted_for_execution = persistence.clone();
    let execution_task = async move {
        let persistence = persisted_for_execution;
        let execution = AssertUnwindSafe(async { executor.apply(plan, apply_options).await })
            .catch_unwind()
            .await;

        match execution {
            Ok(Ok(output)) => {
                if let Err(_error) =
                    finish_http_job_succeeded_with_retry(&persistence, job_id, &output).await
                {
                    tracing::error!(job_id = %job_id, "Failed to finalize durable installer HTTP job after bounded retries");
                    if let Err(_recovery_error) =
                        finish_http_job_recovery_required_with_retry(&persistence, job_id).await
                    {
                        tracing::error!(%job_id, "Failed to quarantine installer job after ambiguous success finalization");
                    }
                }
            }
            Ok(Err(error)) => {
                tracing::error!(%job_id, "Installer apply job failed; error details redacted");
                let finalized = if error.requires_recovery() {
                    finish_http_job_recovery_required_with_retry(&persistence, job_id).await
                } else {
                    finish_http_job_failed_with_retry(&persistence, job_id).await
                };
                if let Err(_update_error) = finalized {
                    tracing::error!(
                        %job_id,
                        "Failed to persist installer HTTP job terminal state after bounded retries"
                    );
                }
            }
            Err(_panic) => {
                tracing::error!(%job_id, "Installer apply job panicked unexpectedly");
                if let Err(_update_error) =
                    finish_http_job_recovery_required_with_retry(&persistence, job_id).await
                {
                    tracing::error!(
                        %job_id,
                        "Failed to persist installer HTTP job recovery state after bounded retries"
                    );
                }
            }
        }
    };
    let ready = spawn_persisted_installer_job(
        ctx,
        persistence,
        job_id,
        submitted_at,
        execution_task,
    )
    .ok_or_else(|| {
        tracing::warn!(%job_id, "Installer job was rejected because shutdown closed task admission");
        http_error(HttpError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "installer_stopping",
            "Installer is unavailable while the server is stopping",
        ))
    })?;
    let created = ready.await.map_err(|_| {
        tracing::error!(%job_id, "Installer claim task exited before acknowledging durable job creation");
        internal_error("installer job creation did not complete")
    })?;
    if let Err(error) = created {
        if matches!(&error, sea_orm::DbErr::Custom(message) if message == INSTALLER_COMPLETION_CONFLICT)
        {
            return Err(installer_completed_error());
        }
        if matches!(
            error.sql_err(),
            Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
        ) {
            // The database arbitrates the single running claim across replicas.
            return Err(http_error(HttpError::new(
                StatusCode::CONFLICT,
                "installer_running",
                "An installation job is already running",
            )));
        }
        tracing::error!(%job_id, "Failed to create durable installer HTTP job");
        return Err(internal_error("failed to create installer job"));
    }

    Ok((
        StatusCode::ACCEPTED,
        Json(InstallApplyJobResponse {
            job_id,
            status: InstallJobState::Running,
            submitted_at,
            status_url: format!("/api/install/jobs/{job_id}"),
        }),
    ))
}

/// Setup is a destructive control-plane operation: an unavailable job ledger
/// cannot be interpreted as absence of an active installation.
fn require_no_unresolved_http_install_job(
    existing_job: std::result::Result<bool, sea_orm::DbErr>,
) -> Result<()> {
    match existing_job {
        Ok(false) => Ok(()),
        Ok(true) => Err(http_error(HttpError::new(
            StatusCode::CONFLICT,
            "installer_running",
            "An installation job is running or requires operator reconciliation",
        ))),
        Err(_error) => {
            tracing::error!(
                "Unable to inspect durable installer job admission; database details redacted"
            );
            Err(internal_error(
                "Unable to verify whether an installer job is unresolved",
            ))
        }
    }
}

async fn reconcile_stale_installer_jobs(persistence: &InstallerPersistenceService) -> Result<()> {
    let stale_before = Utc::now() - chrono::Duration::seconds(INSTALLER_HTTP_JOB_STALE_AFTER_SECS);
    match persistence.reconcile_stale_http_jobs(stale_before).await {
        Ok(quarantined) => {
            if quarantined > 0 {
                tracing::warn!(
                    quarantined_jobs = quarantined,
                    "Stale installer HTTP jobs were quarantined for operator reconciliation"
                );
            }
            Ok(())
        }
        Err(error) if installer_http_job_schema_missing(&error) => Ok(()),
        Err(error) => Err(installer_storage_failure("job.reconcile_stale", error)),
    }
}

fn installer_completed_error() -> Error {
    http_error(HttpError::new(
        StatusCode::CONFLICT,
        "installer_completed",
        "Installer setup is disabled after a completed installation",
    ))
}

async fn has_successful_host_install(
    persistence: &InstallerPersistenceService,
    allow_missing_job_schema: bool,
) -> std::result::Result<bool, sea_orm::DbErr> {
    match persistence.has_succeeded_http_job().await {
        Err(error) if allow_missing_job_schema && installer_http_job_schema_missing(&error) => {
            Ok(false)
        }
        result => result,
    }
}

async fn has_completed_setup(
    persistence: &InstallerPersistenceService,
    allow_missing_job_schema: bool,
) -> std::result::Result<bool, sea_orm::DbErr> {
    match persistence.has_completed_session().await {
        Ok(true) => return Ok(true),
        Ok(false) => {}
        Err(error) if installer_schema_missing(&error) => {}
        Err(error) => return Err(error),
    }
    has_successful_host_install(persistence, allow_missing_job_schema).await
}

async fn ensure_setup_not_completed(ctx: &ServerRuntimeContext) -> Result<()> {
    let persistence = InstallerPersistenceService::new(ctx.db_clone());
    match has_completed_setup(&persistence, true).await {
        Ok(true) => Err(installer_completed_error()),
        Ok(false) => Ok(()),
        Err(error) => Err(installer_storage_failure("setup.completion", error)),
    }
}

async fn bind_host_install_plan(
    ctx: &ServerRuntimeContext,
    mut plan: InstallPlan,
) -> Result<InstallPlan> {
    if plan.topology.event_delivery != rustok_installer::InstallEventDelivery::Outbox {
        return Err(bad_request_error(
            "Core setup uses Events and Outbox. Configure an Iggy broker after setup.",
        ));
    }

    let host_is_production = is_production_security_mode();
    if host_is_production && !plan.environment.is_production() {
        return Err(bad_request_error(
            "production installer hosts accept only production install plans",
        ));
    }

    let registry = ctx
        .shared_get::<rustok_core::ModuleRegistry>()
        .ok_or_else(|| internal_error("admitted build registry is unavailable"))?;
    plan.modules
        .validate_admitted(
            |slug| registry.contains(slug),
            |slug| registry.is_core(slug),
        )
        .map_err(bad_request_error)?;

    let composition = rustok_distribution::composition_identity();
    let host_composition = InstallComposition {
        revision: composition.revision,
        hash: composition.hash,
    };
    plan.topology = plan.topology.bind_composition(
        host_composition.revision.clone(),
        host_composition.hash.clone(),
    );
    // Bundle identity is release-owner authority, never wizard input.
    plan.topology.distribution = None;
    plan.topology.distribution =
        Some(resolve_host_distribution_binding(ctx, &host_composition).await?);
    let configured_root = configured_value("RUSTOK_INSTANCE_ROOT")?;
    if host_is_production && configured_root.is_none() {
        return Err(bad_request_error(
            "production installer HTTP requests require a host-selected RUSTOK_INSTANCE_ROOT",
        ));
    }
    let requested_root = configured_root.unwrap_or_else(|| plan.placement.root.clone());
    let invocation_dir = std::env::current_dir()
        .map_err(|error| installer_storage_failure("setup.invocation_directory", error))?;
    plan.placement = bind_instance_placement(requested_root, invocation_dir)
        .map_err(|error| bad_request_error(error.to_string()))?;
    Ok(plan)
}

async fn resolve_host_distribution_binding(
    ctx: &ServerRuntimeContext,
    host_composition: &InstallComposition,
) -> Result<InstallDistributionBinding> {
    let release_id = configured_value("RUSTOK_INSTALL_DISTRIBUTION_RELEASE_ID")?;
    let receipt_path = configured_value("RUSTOK_INSTALL_BASE_DISTRIBUTION_RECEIPT")?;
    let receipt_public_key = configured_value("RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY")?;

    match (release_id, receipt_path, receipt_public_key) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => Err(bad_request_error(
            "configure either an owner-ledger distribution release or a signed base-distribution receipt, not both",
        )),
        (Some(release_id), None, None) => {
            let release_id = release_id.parse::<Uuid>().map_err(|_| {
                bad_request_error("RUSTOK_INSTALL_DISTRIBUTION_RELEASE_ID must be a canonical UUID")
            })?;
            let binding = rustok_modules::resolve_static_distribution_install_binding(
                ctx.db(),
                release_id,
            )
            .await
            .map_err(|error| match error {
                rustok_modules::ModuleStaticDistributionReleaseError::InvalidCommand
                | rustok_modules::ModuleStaticDistributionReleaseError::ReleaseNotFound
                | rustok_modules::ModuleStaticDistributionReleaseError::InstallReleaseNotCurrent => {
                    bad_request_error(
                        "host-selected distribution release is not the current admitted release",
                    )
                }
                _ => internal_error("failed to resolve the host-selected distribution release"),
            })?;
            Ok(InstallDistributionBinding {
                preparation_id: binding.preparation_id,
                distribution_release_id: binding.distribution_release_id,
                bundle_reference: binding.bundle_reference,
                bundle_root_digest: binding.bundle_root_digest,
                role_set_digest: binding.role_set_digest,
                roles: binding.roles,
                bootstrap_receipt: None,
            })
        }
        (None, Some(receipt_path), Some(receipt_public_key)) => {
            let receipt =
                load_base_distribution_receipt(receipt_path, &receipt_public_key, Utc::now())
                    .map_err(|_| {
                        bad_request_error(
                            "configured base-distribution receipt could not be verified",
                        )
                    })?;
            if receipt.payload().host_composition_revision != host_composition.revision
                || receipt.payload().host_composition_hash != host_composition.hash
            {
                return Err(bad_request_error(
                    "signed base-distribution receipt is not compatible with this installer host",
                ));
            }
            receipt.into_binding().map_err(|_| {
                bad_request_error(
                    "configured base-distribution receipt could not be bound to the install plan",
                )
            })
        }
        (None, None, None) => Err(bad_request_error(
            "installation requires an owner-ledger release or a signed base-distribution receipt",
        )),
        (None, _, _) => Err(bad_request_error(
            "signed base-distribution installation requires both RUSTOK_INSTALL_BASE_DISTRIBUTION_RECEIPT and RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY",
        )),
    }
}

fn configured_value(name: &str) -> Result<Option<String>> {
    crate::common::settings::read_optional_environment_value(name)
        .map(|value| value.filter(|value| !value.trim().is_empty()))
        .map_err(|error| Error::Message(error.to_string()))
}

async fn job_status(
    headers: HeaderMap,
    State(ctx): State<ServerRuntimeContext>,
    Path(job_id): Path<Uuid>,
) -> Result<Json<InstallJobStatusResponse>> {
    tracing::debug!(%job_id, "Handling installer job status request");
    require_setup_token(&headers)?;
    let persistence = InstallerPersistenceService::new(ctx.db_clone());
    reconcile_stale_installer_jobs(&persistence).await?;
    let Some(job) = persistence.get_http_job(job_id).await.map_err(|_error| {
        tracing::error!(%job_id, "Failed to read durable installer HTTP job; database details redacted");
        internal_error("failed to read installer job")
    })?
    else {
        return Err(not_found_error("installer job not found"));
    };

    Ok(Json(install_job_status_response(job)?))
}

fn install_job_state(value: &str) -> Result<InstallJobState> {
    match value {
        "running" => Ok(InstallJobState::Running),
        "succeeded" => Ok(InstallJobState::Succeeded),
        "failed" => Ok(InstallJobState::Failed),
        "recovery_required" => Ok(InstallJobState::RecoveryRequired),
        _ => Err(internal_error(
            "installer job has an invalid persisted state",
        )),
    }
}

fn install_job_status_response(job: InstallHttpJobModel) -> Result<InstallJobStatusResponse> {
    let status = install_job_state(&job.status).inspect_err(|_| {
        tracing::error!(%job.id, status = %job.status, "Durable installer HTTP job has an unknown status");
    })?;

    let output = match job.output {
        Some(value) => match serde_json::from_value::<InstallApplyOutput>(value) {
            Ok(output) => Some(output),
            Err(_error) => {
                tracing::error!(%job.id, "Failed to decode persisted installer HTTP job output");
                return Err(internal_error("installer job output is invalid"));
            }
        },
        None => None,
    };

    Ok(InstallJobStatusResponse {
        job_id: job.id,
        status,
        submitted_at: job.submitted_at,
        started_at: Some(job.started_at),
        finished_at: job.finished_at,
        session_id: job.session_id,
        tenant_id: job.tenant_id,
        output,
        error: match job.status.as_str() {
            "failed" => Some(INSTALLER_JOB_FAILURE_MESSAGE.to_string()),
            "recovery_required" => Some(HTTP_INSTALL_JOB_RECOVERY_REQUIRED_MESSAGE.to_string()),
            _ => None,
        },
    })
}

async fn receipts(
    headers: HeaderMap,
    State(ctx): State<ServerRuntimeContext>,
    Path(session_id): Path<Uuid>,
) -> Result<Json<InstallReceiptsResponse>> {
    tracing::debug!(%session_id, "Handling installer receipts request");
    require_setup_token(&headers)?;
    let persistence = InstallerPersistenceService::new(ctx.db_clone());
    let session = match persistence.get_session(session_id).await {
        Ok(session) => session,
        Err(error) if installer_schema_missing(&error) => None,
        Err(error) => return Err(installer_storage_failure("session.lookup", error)),
    };
    if session.is_none() {
        let job = match persistence.get_http_job(session_id).await {
            Ok(job) => job,
            Err(error) if installer_http_job_schema_missing(&error) => None,
            Err(error) => return Err(installer_storage_failure("session.job_lookup", error)),
        };
        if job.is_some() {
            return Err(http_error(HttpError::new(
                StatusCode::CONFLICT,
                "installer_target_session_unavailable",
                "This install session belongs to the target database and is not available through the server runtime database; reconcile the target session and receipts directly before retrying",
            )));
        }
        return Err(not_found_error("installer session not found"));
    }

    let receipts = persistence
        .list_receipts(session_id)
        .await
        .map_err(|error| installer_storage_failure("session.receipts", error))?;

    Ok(Json(InstallReceiptsResponse {
        session_id,
        receipts,
    }))
}

fn extract_setup_token(headers: &HeaderMap) -> Result<Option<String>> {
    let custom_count = headers.get_all("x-rustok-setup-token").iter().count();
    if custom_count > 1 {
        return Err(forbidden_error("duplicate x-rustok-setup-token header"));
    }

    let auth_count = headers
        .get_all(axum::http::header::AUTHORIZATION)
        .iter()
        .count();
    if auth_count > 1 {
        return Err(forbidden_error("duplicate authorization header"));
    }
    // Installer authentication has exactly one credential authority per
    // request. Choosing the custom token while silently ignoring a competing
    // Authorization header creates an order-dependent identity boundary.
    if custom_count > 0 && auth_count > 0 {
        return Err(forbidden_error("conflicting installer setup credentials"));
    }

    if let Some(custom) = headers.get("x-rustok-setup-token") {
        let token_str = custom
            .to_str()
            .map_err(|_| forbidden_error("invalid setup token header encoding"))?;
        let token = token_str.trim().trim_matches('"');
        if !token.is_empty() {
            return Ok(Some(token.to_string()));
        }
    }

    if let Some(auth) = headers.get(axum::http::header::AUTHORIZATION) {
        let auth_str = auth
            .to_str()
            .map_err(|_| forbidden_error("invalid authorization header encoding"))?;
        let trimmed = auth_str.trim();
        if let Some((scheme, token)) = trimmed.split_once(' ')
            && scheme.eq_ignore_ascii_case("bearer")
        {
            let token = token.trim().trim_matches('"');
            if !token.is_empty() {
                return Ok(Some(token.to_string()));
            }
        }
    }

    Ok(None)
}

fn validate_setup_token_value(provided: Option<&str>, expected: &str) -> bool {
    let expected_trimmed = expected.trim();
    if expected_trimmed.is_empty() {
        return false;
    }
    provided.is_some_and(|value| bool::from(value.as_bytes().ct_eq(expected_trimmed.as_bytes())))
}

fn require_setup_token(headers: &HeaderMap) -> Result<()> {
    let production = is_production_security_mode();
    let expected = configured_value("RUSTOK_INSTALL_SETUP_TOKEN")?;
    let Some(expected) = expected else {
        if production {
            return Err(forbidden_error(
                "production installer HTTP requests require RUSTOK_INSTALL_SETUP_TOKEN",
            ));
        }
        return Ok(());
    };

    let provided = extract_setup_token(headers)?;
    if validate_setup_token_value(provided.as_deref(), &expected) {
        Ok(())
    } else {
        Err(forbidden_error("invalid installer setup token"))
    }
}

fn installer_schema_missing(error: &sea_orm::DbErr) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("install_sessions")
        && (message.contains("does not exist")
            || message.contains("no such table")
            || message.contains("not found")
            || message.contains("doesn't exist")
            || message.contains("unknown table"))
}

fn installer_http_job_schema_missing(error: &sea_orm::DbErr) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("install_http_jobs")
        && (message.contains("does not exist")
            || message.contains("no such table")
            || message.contains("not found")
            || message.contains("doesn't exist")
            || message.contains("unknown table"))
}

fn forbidden_error(description: impl Into<String>) -> Error {
    http_error(HttpError::forbidden("forbidden", description))
}

fn bad_request_error(description: impl Into<String>) -> Error {
    http_error(HttpError::new(
        StatusCode::BAD_REQUEST,
        "invalid_install_plan",
        description,
    ))
}

fn not_found_error(description: impl Into<String>) -> Error {
    http_error(HttpError::not_found("not_found", description))
}

/// Log operational diagnostics server-side without exposing backend connection
/// details, filesystem paths or SQL fragments in the public installer response.
fn installer_storage_failure(operation: &'static str, _error: impl std::fmt::Display) -> Error {
    tracing::error!(
        operation,
        "Installer storage/host operation failed; details redacted"
    );
    internal_error("Installer state is temporarily unavailable")
}

fn internal_error(description: impl Into<String>) -> Error {
    http_error(HttpError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "installer_error",
        description,
    ))
}

pub fn router() -> crate::routes::ServerRouter {
    axum::Router::new()
        .route("/api/install/status", get(status))
        .route("/api/install/jobs/{job_id}", get(job_status))
        .route("/api/install/sessions/{session_id}/receipts", get(receipts))
        .route("/api/install/plan", post(plan))
        .route("/api/install/composition/catalog", get(composition_catalog))
        .route(
            "/api/install/composition/preview",
            post(composition_preview),
        )
        .route("/api/install/preflight", post(preflight))
        .route("/api/install/apply", post(apply))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    #[test]
    fn named_install_profiles_follow_checked_in_build_inputs() {
        let profiles = installer_distribution_profiles().unwrap();
        assert_eq!(profiles.len(), 3);
        assert!(profiles[0].optional_roots.is_empty());
        assert_eq!(profiles[1].optional_roots.len(), 17);
        assert!(
            profiles[1]
                .optional_roots
                .iter()
                .any(|slug| slug == "page_builder")
        );
        assert!(profiles[1].optional_roots.iter().any(|slug| slug == "blog"));
        assert!(
            profiles[1]
                .optional_roots
                .iter()
                .any(|slug| slug == "forum")
        );
        assert_eq!(profiles[2].optional_roots.len(), 5);
        assert!(
            profiles[2]
                .optional_roots
                .iter()
                .any(|slug| slug == "digital_key")
        );
        assert!(!profiles[2].optional_roots.iter().any(|slug| slug == "blog"));
    }

    #[test]
    #[serial_test::serial]
    fn named_install_profiles_preview_exact_combined_membership() {
        use crate::modules::manifest::{ManifestManager, ModulesManifest};
        use rustok_modules::ModulePresetSelection;
        use std::collections::BTreeSet;

        let profiles = installer_distribution_profiles().unwrap();
        let template: ModulesManifest = toml::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../modules.content.toml"
        )))
        .unwrap();
        let required = template
            .modules
            .iter()
            .filter(|(_, spec)| spec.required)
            .map(|(slug, _)| slug.clone())
            .collect::<BTreeSet<_>>();
        assert!(
            required.contains("backup"),
            "Backup is a required Core owner"
        );
        for (indices, expected_count) in [
            (&[0][..], 14),
            (&[0, 1][..], 31),
            (&[0, 2][..], 19),
            (&[0, 1, 2][..], 34),
        ] {
            let include = indices
                .iter()
                .flat_map(|&index| profiles[index].optional_roots.iter().cloned())
                .collect::<BTreeSet<_>>();
            let expected = required.union(&include).cloned().collect::<BTreeSet<_>>();
            assert_eq!(expected.len(), expected_count);
            let selection = ModulePresetSelection {
                presets: BTreeSet::new(),
                include,
                exclude: BTreeSet::new(),
                version_pins: Default::default(),
            };
            let preview = ManifestManager::preview_initial_presets(&template, &selection).unwrap();
            assert_eq!(
                preview.modules.keys().cloned().collect::<BTreeSet<_>>(),
                expected
            );
            assert!(
                preview.build_blocker.is_none(),
                "named composition {indices:?} must be buildable: {:?}",
                preview.build_blocker
            );
            assert!(
                preview
                    .candidate_manifest
                    .settings
                    .default_enabled
                    .is_empty()
            );
            let exported = toml::to_string_pretty(&preview.candidate_manifest).unwrap();
            let exported: rustok_manifest::ModulesManifest = toml::from_str(&exported).unwrap();
            rustok_manifest::validate_modules_manifest(&exported).unwrap();
            assert!(exported.modules.keys().eq(expected.iter()));
            assert!(!preview.modules.contains_key("ai"));
            assert!(!preview.modules.contains_key("automation"));
            if indices.contains(&2) {
                assert_eq!(
                    preview.modules["digiseller_connector"].trust_level,
                    "private"
                );
                assert!(
                    preview.modules["digiseller_connector"]
                        .depends_on
                        .iter()
                        .any(|slug| slug == "digital_key")
                );
            }
        }
    }

    #[tokio::test]
    async fn unavailable_rollout_is_a_stable_http_service_unavailable_error() {
        use axum::response::IntoResponse;

        let deployment = InstallerDeployment::default();
        let available = deployment.supports_distribution_deployment();
        let error = require_installer_deployment(available).expect_err("rollout unavailable");
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["code"], DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_CODE);
        assert_eq!(body["message"], DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_MESSAGE);
        assert_eq!(body["retryable"], false);
        assert!(require_installer_deployment(true).is_ok());
    }

    async fn installer_job_test_db() -> sea_orm::DatabaseConnection {
        use sea_orm::{ConnectionTrait, Database};
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite database");
        db.execute_unprepared(
            r#"
            CREATE TABLE install_http_jobs (
                id TEXT PRIMARY KEY NOT NULL,
                status TEXT NOT NULL,
                submitted_at TEXT NOT NULL,
                started_at TEXT NOT NULL,
                finished_at TEXT NULL,
                session_id TEXT NULL,
                tenant_id TEXT NULL,
                output TEXT NULL,
                error_message TEXT NULL,
                updated_at TEXT NOT NULL
            )
            "#,
        )
        .await
        .expect("install_http_jobs table");
        db
    }

    #[tokio::test]
    async fn installer_remote_completion_fences_late_jobs_and_survives_later_failure() {
        use crate::common::settings::RustokSettings;
        use sea_orm::ConnectionTrait;

        let db = installer_job_test_db().await;
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let persistence = InstallerPersistenceService::new(db.clone());
        // This host has no install_sessions table; installation used a remote
        // target database. The host ledger is the only completion evidence.
        assert!(ensure_setup_not_completed(&ctx).await.is_ok());
        let completed_id = Uuid::new_v4();
        let now = Utc::now();
        persistence
            .create_http_job(completed_id, completed_id, now)
            .await
            .expect("prior job");
        db.execute_unprepared(
            "UPDATE install_http_jobs SET status = 'succeeded', finished_at = updated_at",
        )
        .await
        .expect("remote installation completed");

        let rejected = ensure_setup_not_completed(&ctx)
            .await
            .expect_err("completed setup is fenced");
        use axum::response::IntoResponse;
        assert_eq!(rejected.into_response().status(), StatusCode::CONFLICT);

        // Model another replica which passed initial admission before success.
        let late_id = Uuid::new_v4();
        assert!(ctx.shared_insert_if_absent(ActiveInstallerJobHandle(late_id)));
        let (ran_tx, mut ran_rx) = tokio::sync::mpsc::channel(1);
        let ready = spawn_persisted_installer_job(
            ctx.clone(),
            persistence.clone(),
            late_id,
            now + chrono::Duration::seconds(1),
            async move {
                ran_tx
                    .send(())
                    .await
                    .expect("late executor ran after claim rejection");
            },
        )
        .expect("runtime accepts claim task");
        let error = ready
            .await
            .expect("claim reply")
            .expect_err("late claim must be rejected");
        assert!(
            matches!(error, sea_orm::DbErr::Custom(message) if message == INSTALLER_COMPLETION_CONFLICT)
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            while ctx.shared_contains::<ActiveInstallerJobHandle>() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("rejected claim releases its reservation");
        assert!(ran_rx.try_recv().is_err(), "executor must never start");
        let late = persistence.get_http_job(late_id).await.unwrap().unwrap();
        assert_eq!(late.status, "failed");

        let Json(projection) = status(State(ctx.clone()))
            .await
            .expect("status after late failure");
        assert_eq!(projection.job_id, Some(late_id));
        assert_eq!(projection.job_status, Some(InstallJobState::Failed));
        assert!(
            projection.completed,
            "historical success remains authoritative"
        );
        assert!(ensure_setup_not_completed(&ctx).await.is_err());
    }

    #[tokio::test]
    async fn installer_heartbeat_is_dropped_on_completion_or_parent_abort() {
        struct NotifyDrop(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for NotifyDrop {
            fn drop(&mut self) {
                if let Some(sender) = self.0.take()
                    && sender.send(()).is_err()
                {}
            }
        }

        for abort in [false, true] {
            let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(run_installer_execution_with_heartbeat(
                async move {
                    release_rx.await.expect("release executor");
                },
                async move {
                    let _marker = NotifyDrop(Some(dropped_tx));
                    started_tx.send(()).expect("heartbeat polled");
                    std::future::pending::<()>().await;
                },
            ));
            tokio::time::timeout(Duration::from_secs(2), started_rx)
                .await
                .expect("heartbeat starts")
                .expect("heartbeat start signal");

            if abort {
                task.abort();
            } else {
                release_tx.send(()).expect("complete executor");
            }
            let result = tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .expect("installer exits without waiting for stalled heartbeat");
            if abort {
                assert!(result.expect_err("parent aborted").is_cancelled());
            } else {
                result.expect("executor completed");
            }
            tokio::time::timeout(Duration::from_secs(2), dropped_rx)
                .await
                .expect("heartbeat drops with parent")
                .expect("heartbeat drop signal");
        }
    }

    #[tokio::test]
    async fn installer_heartbeat_termination_does_not_cancel_admitted_execution() {
        let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(run_installer_execution_with_heartbeat(
            async move {
                release_rx.await.expect("finish admitted operation");
            },
            async move {
                finished_tx.send(()).expect("heartbeat ended");
            },
        ));
        tokio::time::timeout(Duration::from_secs(2), finished_rx)
            .await
            .expect("heartbeat terminates")
            .expect("heartbeat completion signal");
        assert!(
            !task.is_finished(),
            "heartbeat loss must not cancel the executor"
        );
        release_tx.send(()).expect("release admitted operation");
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("executor completes")
            .expect("installer task joins");
    }

    #[tokio::test]
    async fn installer_job_runs_after_http_admission_receiver_is_cancelled() {
        use crate::common::settings::RustokSettings;
        use std::time::Duration;

        let db = installer_job_test_db().await;
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let persistence = InstallerPersistenceService::new(db);
        let job_id = Uuid::new_v4();
        assert!(ctx.shared_insert_if_absent(ActiveInstallerJobHandle(job_id)));
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();

        let ready = spawn_persisted_installer_job(
            ctx.clone(),
            persistence.clone(),
            job_id,
            Utc::now(),
            async move {
                started_tx.send(()).expect("notify installer task started");
                release_rx.await.expect("release installer task");
            },
        )
        .expect("runtime accepts installer job task");
        // Simulate HTTP client disconnecting before the claim was acknowledged.
        drop(ready);
        tokio::time::timeout(Duration::from_secs(2), started_rx)
            .await
            .expect("installer work starts despite disconnect")
            .expect("background execution started");
        assert!(ctx.shared_contains::<ActiveInstallerJobHandle>());
        let job = persistence
            .get_http_job(job_id)
            .await
            .expect("persisted status readable")
            .expect("durable job exists");
        assert_eq!(job.status, "running");

        release_tx.send(()).expect("release executing installer");
        tokio::time::timeout(Duration::from_secs(2), async {
            while ctx.shared_contains::<ActiveInstallerJobHandle>() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("background task releases the reservation");
    }

    #[tokio::test]
    async fn installer_shutdown_after_admission_marks_unstarted_job_failed() {
        use crate::common::settings::RustokSettings;
        use std::time::Duration;

        let db = installer_job_test_db().await;
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let persistence = InstallerPersistenceService::new(db);
        let job_id = Uuid::new_v4();
        assert!(ctx.shared_insert_if_absent(ActiveInstallerJobHandle(job_id)));
        let (ran_tx, mut ran_rx) = tokio::sync::mpsc::channel(1);
        let ready = spawn_persisted_installer_job(
            ctx.clone(),
            persistence.clone(),
            job_id,
            Utc::now(),
            async move { if ran_tx.send(()).await.is_err() {} },
        )
        .expect("runtime accepts installer job task");
        // On this current-thread test runtime, spawn has not polled the
        // admitted task yet. stop() publishes true before its first yield.
        crate::services::app_lifecycle::StopHandle::ensure(&ctx)
            .stop()
            .await;
        ready.await.expect("claim reply").expect("claim persisted");
        tokio::time::timeout(Duration::from_secs(2), async {
            while ctx.shared_contains::<ActiveInstallerJobHandle>() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("shutdown path releases reservation");
        let job = persistence
            .get_http_job(job_id)
            .await
            .expect("lookup")
            .expect("job");
        assert_eq!(job.status, "failed");
        assert!(ran_rx.try_recv().is_err(), "installer work must not start");
    }

    #[tokio::test]
    async fn installer_admission_rejects_stopped_host_before_creating_durable_claim() {
        use crate::common::settings::RustokSettings;

        for initialize_registry in [false, true] {
            let db = installer_job_test_db().await;
            let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
            let persistence = InstallerPersistenceService::new(db);
            if initialize_registry {
                assert!(crate::services::app_lifecycle::spawn_installer_job_task(
                    &ctx,
                    async {},
                ));
            }
            let job_id = Uuid::new_v4();
            assert!(ctx.shared_insert_if_absent(ActiveInstallerJobHandle(job_id)));
            crate::services::app_lifecycle::StopHandle::ensure(&ctx)
                .stop()
                .await;

            let ready = spawn_persisted_installer_job(
                ctx.clone(),
                persistence.clone(),
                job_id,
                Utc::now(),
                async { panic!("rejected installer must not execute") },
            );
            assert!(
                ready.is_none(),
                "stop must fence admission before the drain"
            );
            assert!(!ctx.shared_contains::<ActiveInstallerJobHandle>());
            assert!(
                persistence
                    .get_http_job(job_id)
                    .await
                    .expect("lookup")
                    .is_none(),
                "rejected installer must not create a durable claim"
            );
            assert!(crate::services::app_lifecycle::drain_installer_job_tasks(&ctx).await);
        }
    }

    #[tokio::test]
    async fn installer_claim_failure_clears_local_admission_without_running_job() {
        use crate::common::settings::RustokSettings;
        use std::time::Duration;
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let job_id = Uuid::new_v4();
        assert!(ctx.shared_insert_if_absent(ActiveInstallerJobHandle(job_id)));
        let (ran_tx, mut ran_rx) = tokio::sync::mpsc::channel(1);
        let ready = spawn_persisted_installer_job(
            ctx.clone(),
            InstallerPersistenceService::new(ctx.db_clone()),
            job_id,
            Utc::now(),
            async move { if ran_tx.send(()).await.is_err() {} },
        )
        .expect("runtime accepts installer job task");
        assert!(ready.await.expect("claim task replies").is_err());
        tokio::time::timeout(Duration::from_secs(2), async {
            while ctx.shared_contains::<ActiveInstallerJobHandle>() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("failed claim releases local owner");
        assert!(ran_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn ambiguous_unstarted_http_job_is_settled_before_releasing_admission() {
        let db = installer_job_test_db().await;
        let persistence = InstallerPersistenceService::new(db);
        let job_id = Uuid::new_v4();
        let submitted_at = Utc::now();
        // Simulate a committed INSERT whose reply was lost after the final
        // creation retry. The executor has not entered any side-effect path.
        persistence
            .create_http_job(job_id, job_id, submitted_at)
            .await
            .expect("persist ambiguous claim");
        settle_unstarted_http_job_after_creation_failure(&persistence, job_id, submitted_at)
            .await
            .expect("settle the committed but unstarted claim");

        let job = persistence
            .get_http_job(job_id)
            .await
            .expect("read job")
            .expect("job persists for operator history");
        assert_eq!(job.status, "failed");
        assert!(job.finished_at.is_some());
    }

    #[tokio::test]
    async fn ambiguous_unstarted_cleanup_refuses_another_submission() {
        let db = installer_job_test_db().await;
        let persistence = InstallerPersistenceService::new(db);
        let job_id = Uuid::new_v4();
        let submitted_at = Utc::now();
        persistence
            .create_http_job(job_id, job_id, submitted_at)
            .await
            .expect("persist a different submission");
        let error = settle_unstarted_http_job_after_creation_failure(
            &persistence,
            job_id,
            submitted_at + chrono::Duration::seconds(1),
        )
        .await
        .expect_err("a mismatched claim cannot be closed");
        assert!(error.to_string().contains("identity changed"));
        assert_eq!(
            persistence
                .get_http_job(job_id)
                .await
                .expect("lookup")
                .expect("existing job")
                .status,
            "running"
        );
    }

    #[tokio::test]
    async fn installer_does_not_accept_new_jobs_during_shutdown() {
        use crate::common::settings::RustokSettings;
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        assert!(require_installer_not_stopping(&ctx).is_ok());
        crate::services::app_lifecycle::StopHandle::ensure(&ctx)
            .stop()
            .await;
        let error = require_installer_not_stopping(&ctx)
            .expect_err("a stopping host cannot admit another installer task");
        assert!(matches!(
            error,
            Error::Http(ref response) if response.status == StatusCode::SERVICE_UNAVAILABLE
        ));
    }

    #[test]
    fn installer_lock_owner_is_unique_per_attempt_and_bounded() {
        let job_id = Uuid::from_u128(1);
        let first_attempt = Uuid::from_u128(2);
        let second_attempt = Uuid::from_u128(3);

        let first =
            build_install_lock_owner(Some("operator/worker 1"), Some(job_id), first_attempt);
        let second =
            build_install_lock_owner(Some("operator/worker 1"), Some(job_id), second_attempt);

        assert_ne!(
            first, second,
            "each execution attempt needs a unique lease owner"
        );
        assert!(first.starts_with("operatorworker1:"));
        assert!(!first.contains('/'));
        assert!(!first.contains(' '));
        assert!(
            first.len() <= 128,
            "owner must fit install_sessions.lock_owner"
        );
        assert_eq!(
            build_install_lock_owner(Some("///"), Some(job_id), first_attempt)
                .split(':')
                .next(),
            Some("installer")
        );
    }

    #[test]
    fn installer_http_lock_ttl_rejects_zero_negative_and_overflowing_values() {
        assert_eq!(
            validate_http_lock_ttl_secs(None).expect("default TTL is valid"),
            DEFAULT_INSTALL_LOCK_TTL_SECS
        );
        assert_eq!(
            validate_http_lock_ttl_secs(Some(1)).expect("minimum TTL is valid"),
            1
        );
        assert_eq!(
            validate_http_lock_ttl_secs(Some(MAX_INSTALL_LOCK_TTL_SECS))
                .expect("maximum TTL is valid"),
            MAX_INSTALL_LOCK_TTL_SECS
        );
        assert!(validate_http_lock_ttl_secs(Some(0)).is_err());
        assert!(validate_http_lock_ttl_secs(Some(-1)).is_err());
        assert!(validate_http_lock_ttl_secs(Some(MAX_INSTALL_LOCK_TTL_SECS + 1)).is_err());
    }

    #[test]
    fn installer_storage_errors_do_not_leak_backend_secrets_in_http_responses() {
        let error = installer_storage_failure(
            "status.latest_session",
            "postgres://root:sensitive-password@database/private?sslmode=disable",
        );
        match error {
            Error::Http(response) => {
                assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR);
                assert_eq!(response.code, "installer_error");
                assert!(!response.message.contains("sensitive-password"));
                assert!(!response.message.contains("database/private"));
            }
            other => panic!("unexpected installer error: {other}"),
        }
    }

    #[test]
    fn installer_job_admission_fails_closed_on_database_error() {
        assert!(require_no_unresolved_http_install_job(Ok(false)).is_ok());

        let unresolved = require_no_unresolved_http_install_job(Ok(true)).unwrap_err();
        assert!(matches!(
            unresolved,
            Error::Http(ref response) if response.status == StatusCode::CONFLICT
        ));

        let db_error = sea_orm::DbErr::Custom(
            "connection failed: postgres://root:secret@database/internal".to_string(),
        );
        let unavailable = require_no_unresolved_http_install_job(Err(db_error)).unwrap_err();
        match unavailable {
            Error::Http(response) => {
                assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR);
                assert!(!response.message.contains("secret"));
                assert!(!response.message.contains("postgres://"));
            }
            other => panic!("unexpected installer admission failure: {other}"),
        }
    }

    #[test]
    fn installer_schema_missing_detects_common_relational_errors() {
        let postgres_missing =
            sea_orm::DbErr::Custom("relation \"install_sessions\" does not exist".to_string());
        assert!(installer_schema_missing(&postgres_missing));

        let sqlite_missing = sea_orm::DbErr::Custom("no such table: install_sessions".to_string());
        assert!(installer_schema_missing(&sqlite_missing));

        let mysql_missing =
            sea_orm::DbErr::Custom("Table 'rustok.install_sessions' doesn't exist".to_string());
        assert!(installer_schema_missing(&mysql_missing));

        let other_error = sea_orm::DbErr::Custom("connection refused".to_string());
        assert!(!installer_schema_missing(&other_error));

        let postgres_job_missing =
            sea_orm::DbErr::Custom("relation \"install_http_jobs\" does not exist".to_string());
        assert!(installer_http_job_schema_missing(&postgres_job_missing));
        assert!(!installer_http_job_schema_missing(&other_error));
    }

    fn sample_http_job_model(
        status: &str,
        finished_at: Option<DateTime<Utc>>,
        session_id: Option<Uuid>,
        tenant_id: Option<Uuid>,
        output: Option<serde_json::Value>,
        error_message: Option<String>,
    ) -> InstallHttpJobModel {
        let now = Utc::now();
        InstallHttpJobModel {
            id: Uuid::new_v4(),
            status: status.to_string(),
            submitted_at: now,
            started_at: now,
            finished_at,
            session_id,
            tenant_id,
            output,
            error_message,
            updated_at: now,
        }
    }

    #[test]
    fn install_job_status_response_maps_model_states() {
        let session_id = Some(Uuid::new_v4());
        let tenant_id = Some(Uuid::new_v4());
        let now = Utc::now();
        let model =
            sample_http_job_model("succeeded", Some(now), session_id, tenant_id, None, None);
        let job_id = model.id;

        let response = install_job_status_response(model).expect("maps succeeded status");
        assert_eq!(response.job_id, job_id);
        assert!(matches!(response.status, InstallJobState::Succeeded));
        assert_eq!(response.session_id, session_id);
        assert_eq!(response.tenant_id, tenant_id);
        assert!(response.error.is_none());
    }

    #[test]
    fn install_job_status_response_maps_failed_model_with_error_message() {
        let model = sample_http_job_model(
            "failed",
            Some(Utc::now()),
            None,
            None,
            None,
            Some(
                "installer apply failed: postgres://root:sensitive-password@database/private"
                    .to_string(),
            ),
        );
        let job_id = model.id;

        let response = install_job_status_response(model).expect("maps failed status");
        assert_eq!(response.job_id, job_id);
        assert!(matches!(response.status, InstallJobState::Failed));
        assert_eq!(
            response.error.as_deref(),
            Some(INSTALLER_JOB_FAILURE_MESSAGE)
        );
        assert!(
            !response
                .error
                .as_deref()
                .unwrap()
                .contains("sensitive-password")
        );
    }

    #[test]
    fn install_job_status_response_maps_recovery_required_without_exposing_executor_details() {
        let model = sample_http_job_model(
            "recovery_required",
            None,
            Some(Uuid::new_v4()),
            None,
            None,
            Some("private target connection and executor details".to_string()),
        );
        let response = install_job_status_response(model).expect("maps recovery-required status");
        assert_eq!(response.status, InstallJobState::RecoveryRequired);
        assert_eq!(
            response.error.as_deref(),
            Some(HTTP_INSTALL_JOB_RECOVERY_REQUIRED_MESSAGE)
        );
        assert!(
            !response
                .error
                .as_deref()
                .unwrap()
                .contains("private target")
        );
        assert!(response.finished_at.is_none());
    }

    #[test]
    fn install_status_projection_uses_the_host_job_when_target_session_is_remote() {
        let model = sample_http_job_model(
            "recovery_required",
            None,
            Some(Uuid::new_v4()),
            Some(Uuid::new_v4()),
            None,
            Some("private executor details".to_string()),
        );
        let response = install_status_from_job(&model, false, false)
            .expect("host job is visible without a runtime-database session");
        assert_eq!(response.status, "recovery_required");
        assert_eq!(response.job_status, Some(InstallJobState::RecoveryRequired));
        assert!(!response.initialized);
        assert!(!response.completed);
        assert_eq!(response.job_id, Some(model.id));
    }

    #[test]
    fn install_job_status_response_rejects_unknown_status() {
        let model = sample_http_job_model("corrupted_state", None, None, None, None, None);
        let result = install_job_status_response(model);
        assert!(result.is_err());
    }

    #[test]
    fn install_job_status_response_rejects_invalid_output_json() {
        let model = sample_http_job_model(
            "succeeded",
            Some(Utc::now()),
            None,
            None,
            Some(serde_json::json!({ "unexpected": "shape" })),
            None,
        );
        let result = install_job_status_response(model);
        assert!(result.is_err());
    }

    #[test]
    fn extract_setup_token_from_custom_header_handles_quotes() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::HeaderName::from_static("x-rustok-setup-token"),
            axum::http::HeaderValue::from_static("\"my-secret-token\""),
        );
        let token = extract_setup_token(&headers).expect("should succeed");
        assert_eq!(token.as_deref(), Some("my-secret-token"));
    }

    #[test]
    fn extract_setup_token_from_bearer_handles_case_and_quotes() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer \"bearer-secret-token\""),
        );
        let token = extract_setup_token(&headers).expect("should succeed");
        assert_eq!(token.as_deref(), Some("bearer-secret-token"));

        let mut headers2 = HeaderMap::new();
        headers2.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("bearer token-without-quotes"),
        );
        let token2 = extract_setup_token(&headers2).expect("should succeed");
        assert_eq!(token2.as_deref(), Some("token-without-quotes"));

        let mut mixed_case_headers = HeaderMap::new();
        mixed_case_headers.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("bEaReR mixed-case-token"),
        );
        let mixed_case_token = extract_setup_token(&mixed_case_headers).expect("should succeed");
        assert_eq!(mixed_case_token.as_deref(), Some("mixed-case-token"));
    }

    #[test]
    fn extract_setup_token_rejects_duplicate_headers() {
        let mut headers = HeaderMap::new();
        headers.append(
            axum::http::HeaderName::from_static("x-rustok-setup-token"),
            axum::http::HeaderValue::from_static("token-1"),
        );
        headers.append(
            axum::http::HeaderName::from_static("x-rustok-setup-token"),
            axum::http::HeaderValue::from_static("token-2"),
        );
        let err = extract_setup_token(&headers).unwrap_err();
        assert!(matches!(err, Error::Http(ref e) if e.status == StatusCode::FORBIDDEN));

        let mut auth_headers = HeaderMap::new();
        auth_headers.append(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer token-1"),
        );
        auth_headers.append(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer token-2"),
        );
        let auth_err = extract_setup_token(&auth_headers).unwrap_err();
        assert!(matches!(auth_err, Error::Http(ref e) if e.status == StatusCode::FORBIDDEN));
    }

    #[test]
    fn extract_setup_token_rejects_conflicting_credential_sources() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-rustok-setup-token",
            axum::http::HeaderValue::from_static("custom-token"),
        );
        headers.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer other-token"),
        );

        let error = extract_setup_token(&headers)
            .expect_err("two installer credential sources must fail closed");
        assert!(matches!(error, Error::Http(ref err) if err.status == StatusCode::FORBIDDEN));

        // A malformed Authorization header cannot be ignored in favor of
        // an otherwise valid custom setup credential either.
        headers.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Basic unrelated"),
        );
        assert!(extract_setup_token(&headers).is_err());
    }

    #[test]
    fn validate_setup_token_value_compares_constant_time() {
        assert!(validate_setup_token_value(Some("secret123"), "secret123"));
        assert!(validate_setup_token_value(
            Some("secret123"),
            "  secret123  "
        ));
        assert!(!validate_setup_token_value(Some("wrong"), "secret123"));
        assert!(!validate_setup_token_value(None, "secret123"));
        assert!(!validate_setup_token_value(Some("secret123"), "   "));
    }

    #[tokio::test]
    async fn installer_http_job_creation_reconciles_an_ambiguous_duplicate_insert() {
        let db = installer_job_test_db().await;
        let persistence = InstallerPersistenceService::new(db);
        let job_id = Uuid::new_v4();
        let submitted_at = Utc::now();

        persistence
            .create_http_job(job_id, job_id, submitted_at)
            .await
            .expect("initial durable claim");

        let recovered = create_http_job_with_retry(&persistence, job_id, submitted_at)
            .await
            .expect("an already committed claim is an idempotent success");
        assert_eq!(recovered.id, job_id);
        assert_eq!(recovered.session_id, Some(job_id));
        assert_eq!(recovered.status, "running");
        assert_eq!(
            recovered.submitted_at.timestamp_micros(),
            submitted_at.timestamp_micros()
        );
    }

    #[tokio::test]
    async fn installer_http_job_recovery_finalization_accepts_an_already_committed_state() {
        let db = installer_job_test_db().await;
        let persistence = InstallerPersistenceService::new(db);
        let job_id = Uuid::new_v4();
        let submitted_at = Utc::now();

        persistence
            .create_http_job(job_id, job_id, submitted_at)
            .await
            .expect("durable claim");
        persistence
            .finish_http_job_recovery_required(job_id)
            .await
            .expect("first recovery transition");

        finish_http_job_recovery_required_with_retry(&persistence, job_id)
            .await
            .expect("already committed recovery state is idempotent");

        let stored = persistence
            .get_http_job(job_id)
            .await
            .expect("read recovery job")
            .expect("job exists");
        assert_eq!(stored.status, "recovery_required");
        assert!(
            persistence
                .has_unresolved_http_job()
                .await
                .expect("admission state"),
            "recovery-required jobs must keep HTTP admission closed"
        );
    }

    #[tokio::test]
    async fn installer_http_job_failure_finalization_accepts_an_already_committed_state() {
        let db = installer_job_test_db().await;
        let persistence = InstallerPersistenceService::new(db);
        let job_id = Uuid::new_v4();
        let submitted_at = Utc::now();

        persistence
            .create_http_job(job_id, job_id, submitted_at)
            .await
            .expect("durable claim");

        persistence
            .finish_http_job_failed(job_id, "first terminal write")
            .await
            .expect("first terminal write");

        finish_http_job_failed_with_retry(&persistence, job_id)
            .await
            .expect("already committed failed state is idempotent");

        let stored = persistence
            .get_http_job(job_id)
            .await
            .expect("read terminal job")
            .expect("job exists");
        assert_eq!(stored.status, "failed");
    }
}
