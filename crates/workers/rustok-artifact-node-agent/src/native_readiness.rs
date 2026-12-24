//! Readiness evidence for a supervisor-owned, verified native child on Linux and Windows.
//! Serving observation is separate from supervised, non-serving diagnostics.

use std::time::Duration;

use reqwest::{Client, StatusCode, redirect::Policy};
use rustok_artifact_node_transport::proto::ReportAssignmentRequest;
use rustok_modules::{
    ModuleReconciliationEvidence, ModuleReconciliationPhase,
    ModuleStaticDistributionAssignmentReport, ModuleStaticDistributionAssignmentReportReceipt,
    ModuleStaticDistributionAssignmentWorkItem, ModuleStaticDistributionExecutorMode,
    ModuleStaticDistributionRole, ModuleStaticDistributionRolloutStatus,
};
use rustok_runtime::NativeRoleProbeSnapshot;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    process::Child,
    time::{Instant, timeout_at},
};
use tonic::transport::{ClientTlsConfig, Endpoint};
use uuid::Uuid;

use crate::native_lease::{
    self, NativeAssignmentLease, NativeClient, REVISION, RPC_TIMEOUT, rpc_error, validate_protocol,
};

mod candidate;
mod managed;
#[cfg_attr(target_os = "linux", path = "native_readiness/linux.rs")]
#[cfg_attr(windows, path = "native_readiness/windows.rs")]
mod platform;

pub use candidate::{NativeCandidatePreflight, NativeCandidateStatus};
pub use managed::{
    ManagedFirstInstall, ManagedFirstInstallTermination, ManagedNativeDrain, ManagedNativeExit,
    ManagedSuccessorBoot, NativeDrainRecordContext, NativeDrainReporter, NativeIngressExchange,
    NativePlannedDrain, NativeRecoveryDrainClient, NativeRecoveryDrainPlan, NativeRecoveryExit,
    NativeRecoveryIngress, NativeSuccessorBootConfig, NativeSuccessorIngress,
    NativeSuccessorLaunch, PlannedDrainOutcome,
};

const MAX_REPLY_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeServingStatus {
    Ok,
    Degraded,
    Unhealthy,
}

#[derive(Clone, Debug, Serialize)]
pub struct NativeServingObservation {
    pub claim_id: Uuid,
    pub rollout_id: Uuid,
    pub node_id: Uuid,
    pub expected_observation_revision: u64,
    pub artifact_digest: String,
    pub status: NativeServingStatus,
}

/// Neither outcome authorizes traffic or worker admission.
#[derive(Debug)]
pub enum NativeServingHandoff {
    NotReady(NativeServingObservation),
    Recorded(ModuleStaticDistributionAssignmentReportReceipt),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AggregateReadiness {
    status: NativeServingStatus,
    // Development without a monitoring token forwards the already-redacted
    // host response. Permit its named empty arrays, never diagnostics.
    #[serde(default, rename = "checks")]
    _checks: [(); 0],
    #[serde(default, rename = "modules")]
    _modules: [(); 0],
    #[serde(default, rename = "degraded_reasons")]
    _degraded_reasons: [(); 0],
}

/// Outside-supervisor operations on an owner-issued Prepared assignment.
/// Observes a retained serving child or starts a separate diagnostic child;
/// neither path can activate traffic or admit workers.
pub struct NativeReadinessObserver {
    controller: NativeClient,
    http: Client,
    node_id: Uuid,
}

impl NativeReadinessObserver {
    pub async fn connect(
        endpoint: Endpoint,
        tls: ClientTlsConfig,
        node_id: Uuid,
    ) -> Result<Self, String> {
        if node_id.is_nil() {
            return Err("native readiness requires a non-nil node ID".into());
        }
        let http = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .http1_only()
            .pool_max_idle_per_host(0)
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| "could not initialize loopback readiness client".to_string())?;
        Ok(Self {
            controller: native_lease::connect(endpoint, tls).await?,
            http,
            node_id,
        })
    }

    /// Preserve the status; a degraded HTTP 200 is not silently promoted to Ok.
    /// The owner still fences any later report independently.
    pub async fn observe(
        &mut self,
        work: &ModuleStaticDistributionAssignmentWorkItem,
        snapshot: &NativeRoleProbeSnapshot,
        child: &mut Child,
        port: u16,
    ) -> Result<NativeServingObservation, String> {
        self.observe_under_lease(work, snapshot, child, port)
            .await
            .map(|(observation, _)| observation)
    }

    /// Make a fresh observation and submit only an explicit `ok` as Healthy
    /// over the same mTLS channel. A timeout is not proof of rejection: the
    /// caller must consult the owner before deciding how to proceed.
    pub async fn observe_and_report_healthy(
        &mut self,
        work: &ModuleStaticDistributionAssignmentWorkItem,
        snapshot: &NativeRoleProbeSnapshot,
        child: &mut Child,
        port: u16,
    ) -> Result<NativeServingHandoff, String> {
        let mut lease = NativeAssignmentLease::new(work);
        self.observe_and_report_healthy_under_lease(work, snapshot, child, port, &mut lease, |_| {
            Ok(())
        })
        .await
    }

    /// Stock managed supervision retains the already accepted lease rather
    /// than rebuilding its budget from the stale original assignment.
    async fn observe_and_report_healthy_under_lease(
        &mut self,
        work: &ModuleStaticDistributionAssignmentWorkItem,
        snapshot: &NativeRoleProbeSnapshot,
        child: &mut (impl ProbeChild + Send),
        port: u16,
        lease: &mut NativeAssignmentLease,
        publish: impl FnMut(Instant) -> Result<(), String>,
    ) -> Result<NativeServingHandoff, String> {
        let observation = self
            .observe_under_current_lease(work, snapshot, child, port, lease, publish)
            .await?;
        if observation.status != NativeServingStatus::Ok {
            return Ok(NativeServingHandoff::NotReady(observation));
        }
        let report = serving_report(work, observation, ModuleReconciliationPhase::Healthy, None)?;
        let receipt = self.submit_serving_report(work, lease, report).await?;
        Ok(NativeServingHandoff::Recorded(receipt))
    }

    async fn submit_serving_report(
        &mut self,
        work: &ModuleStaticDistributionAssignmentWorkItem,
        lease: &NativeAssignmentLease,
        report: ModuleStaticDistributionAssignmentReport,
    ) -> Result<ModuleStaticDistributionAssignmentReportReceipt, String> {
        let report_json = serde_json::to_vec(&report)
            .map_err(|_| "could not encode native readiness report".to_string())?;
        let now = Instant::now();
        let deadline = lease
            .deadline
            .ok_or("native lease was not renewed")?
            .min(now + RPC_TIMEOUT);
        if deadline <= now {
            return Err("native observation lease expired before report".into());
        }
        // Do not heartbeat concurrently: a successful owner report consumes
        // the claim. The owner transaction rechecks the live claim and phase.
        let response = timeout_at(
            deadline,
            self.controller.report_assignment(ReportAssignmentRequest {
                protocol_revision: REVISION,
                report_json,
            }),
        )
        .await
        .map_err(|_| {
            "native readiness report timed out; consult the owner for its outcome".to_string()
        })?
        .map_err(rpc_error)?
        .into_inner();
        validate_protocol(response.protocol_revision)?;
        let receipt: ModuleStaticDistributionAssignmentReportReceipt =
            serde_json::from_slice(&response.receipt_json)
                .map_err(|_| "invalid native readiness receipt".to_string())?;
        if receipt.rollout_id != report.rollout_id
            || receipt.rollout_revision != work.rollout.rollout_revision
            || receipt.node_id != report.node_id
            || receipt.role != report.role
            || receipt.phase != report.phase
            || Some(receipt.observation_revision)
                != report.expected_observation_revision.checked_add(1)
        {
            return Err("native readiness receipt does not match the reported assignment".into());
        }
        Ok(receipt)
    }

    async fn observe_under_lease(
        &mut self,
        work: &ModuleStaticDistributionAssignmentWorkItem,
        snapshot: &NativeRoleProbeSnapshot,
        child: &mut Child,
        port: u16,
    ) -> Result<(NativeServingObservation, NativeAssignmentLease), String> {
        let mut lease = NativeAssignmentLease::new(work);
        let observation = self
            .observe_under_current_lease(work, snapshot, child, port, &mut lease, |_| Ok(()))
            .await?;
        Ok((observation, lease))
    }

    async fn observe_under_current_lease(
        &mut self,
        work: &ModuleStaticDistributionAssignmentWorkItem,
        snapshot: &NativeRoleProbeSnapshot,
        child: &mut (impl ProbeChild + Send),
        port: u16,
        lease: &mut NativeAssignmentLease,
        mut publish: impl FnMut(Instant) -> Result<(), String>,
    ) -> Result<NativeServingObservation, String> {
        self.validate_prepared_monolith(work, snapshot, port)?;
        lease.renew(&mut self.controller).await?;
        publish(lease.live_deadline()?)?;
        let (before, status) = lease
            .watch_with_deadline(
                &mut self.controller,
                async {
                    let before = exact_listener(child, snapshot, port).await?;
                    let status = probe(&self.http, port).await?;
                    if exact_listener(child, snapshot, port).await? != before {
                        return Err(
                            "native listener changed during readiness observation".to_string()
                        );
                    }
                    Ok((before, status))
                },
                &mut publish,
            )
            .await??;
        lease.renew(&mut self.controller).await?;
        publish(lease.live_deadline()?)?;
        if lease
            .watch_with_deadline(
                &mut self.controller,
                exact_listener(child, snapshot, port),
                publish,
            )
            .await??
            != before
        {
            return Err("native listener changed while renewing readiness observation".into());
        }
        Ok(NativeServingObservation {
            claim_id: work.claim_id,
            rollout_id: work.rollout.rollout_id,
            node_id: self.node_id,
            expected_observation_revision: work.expected_observation_revision,
            artifact_digest: snapshot.artifact_digest().to_owned(),
            status,
        })
    }

    fn validate_prepared_monolith(
        &self,
        work: &ModuleStaticDistributionAssignmentWorkItem,
        snapshot: &NativeRoleProbeSnapshot,
        port: u16,
    ) -> Result<(), String> {
        if port == 0
            || work.claim_id.is_nil()
            || work.rollout.rollout_id.is_nil()
            || work.rollout.distribution_release_id.is_nil()
            || work.rollout.executor_mode != ModuleStaticDistributionExecutorMode::StaticNative
            || !matches!(
                work.rollout.status,
                ModuleStaticDistributionRolloutStatus::Preparing
                    | ModuleStaticDistributionRolloutStatus::Degraded
            )
            || work.assignment.phase != ModuleReconciliationPhase::Prepared
            || work.assignment.role != ModuleStaticDistributionRole::Monolith
            || work.assignment.node_id != self.node_id.to_string()
            || work.assignment.active_claim_id != Some(work.claim_id)
            || work.assignment.claim_expires_at != Some(work.lease_expires_at)
            || work
                .assignment
                .claimed_by_agent
                .as_ref()
                .is_none_or(String::is_empty)
            || work.assignment.observation_revision != work.expected_observation_revision
            || work.expected_observation_revision.checked_add(1).is_none()
            || work.assignment.candidate_artifact_digest != snapshot.artifact_digest()
        {
            return Err("native readiness does not match the prepared monolith assignment".into());
        }

        Ok(())
    }
}

fn serving_report(
    work: &ModuleStaticDistributionAssignmentWorkItem,
    observation: NativeServingObservation,
    phase: ModuleReconciliationPhase,
    ingress: Option<u16>,
) -> Result<ModuleStaticDistributionAssignmentReport, String> {
    let namespace: &[u8] = match (phase, ingress) {
        (ModuleReconciliationPhase::Healthy, None) => b"rustok.native.serving.readiness.v1",
        (ModuleReconciliationPhase::Active, Some(_)) => b"rustok.native.loopback.activation.v1",
        (ModuleReconciliationPhase::Failed, None) => b"rustok.native.serving.stopped.v1",
        _ => return Err("native serving evidence does not match the report phase".into()),
    };
    let rollout = &work.rollout;
    let assignment = &work.assignment;
    let agent_id = assignment
        .claimed_by_agent
        .clone()
        .ok_or_else(|| "native readiness claim is missing its agent identity".to_string())?;
    let evidence = match ingress {
        Some(port) => serde_json::to_vec(&(observation, port)),
        None => serde_json::to_vec(&observation),
    }
    .map_err(|_| "could not encode native readiness evidence".to_string())?;
    Ok(ModuleStaticDistributionAssignmentReport {
        claim_id: work.claim_id,
        rollout_id: rollout.rollout_id,
        node_id: assignment.node_id.clone(),
        role: assignment.role,
        candidate_artifact_digest: assignment.candidate_artifact_digest.clone(),
        expected_observation_revision: work.expected_observation_revision,
        phase,
        distribution_release_id: rollout.distribution_release_id,
        distribution_release_revision: rollout.distribution_release_revision,
        composition_revision: rollout.composition_revision,
        composition_digest: rollout.composition_digest.clone(),
        bundle_root_digest: rollout.bundle_root_digest.clone(),
        role_set_digest: rollout.role_set_digest.clone(),
        policy_revision: rollout.policy_revision.clone(),
        executor_mode: rollout.executor_mode,
        health_evidence: (phase != ModuleReconciliationPhase::Failed).then(|| {
            ModuleReconciliationEvidence {
                reference: match ingress {
                    Some(port) => format!("native-loopback-ingress:v1:{port}:{}", work.claim_id),
                    None => format!("native-serving-readiness:v1:{}", work.claim_id),
                },
                digest: format!("sha256:{}", hex::encode(Sha256::digest(evidence))),
            }
        }),
        failure: (phase == ModuleReconciliationPhase::Failed).then(|| {
            rustok_modules::ModuleReconciliationFailure {
                code: "native_serving_stopped".into(),
                detail: "Managed first-install ingress is closed and the tracked child has exited"
                    .into(),
            }
        }),
        agent_id,
        idempotency_key: Uuid::new_v5(&work.claim_id, namespace),
    })
}

async fn probe(http: &Client, port: u16) -> Result<NativeServingStatus, String> {
    let (code, body) = loopback_reply(http, port, "/health/ready").await?;
    decode_aggregate_readiness(code, &body)
}

fn decode_aggregate_readiness(
    code: StatusCode,
    body: &[u8],
) -> Result<NativeServingStatus, String> {
    let AggregateReadiness { status, .. } = serde_json::from_slice(body)
        .map_err(|_| "invalid public native readiness response".to_string())?;
    if (status == NativeServingStatus::Unhealthy) != (code == StatusCode::SERVICE_UNAVAILABLE) {
        return Err("native readiness HTTP status disagrees with its response".into());
    }
    Ok(status)
}

async fn loopback_reply(
    http: &Client,
    port: u16,
    path: &'static str,
) -> Result<(StatusCode, Vec<u8>), String> {
    let mut reply = http
        .get(format!("http://127.0.0.1:{port}{path}"))
        .send()
        .await
        .map_err(|_| "native readiness request failed".to_string())?;
    let code = reply.status();
    if !matches!(code, StatusCode::OK | StatusCode::SERVICE_UNAVAILABLE)
        || reply
            .content_length()
            .is_some_and(|length| length > MAX_REPLY_BYTES as u64)
    {
        return Err("native readiness returned an unexpected HTTP status or length".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = reply
        .chunk()
        .await
        .map_err(|_| "native readiness body failed".to_string())?
    {
        if chunk.len() > MAX_REPLY_BYTES - body.len() {
            return Err("native readiness response exceeded its limit".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok((code, body))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ListeningSocket {
    pid: u32,
    identity: platform::ListenerIdentity,
}

trait ProbeChild {
    fn live_pid(&mut self) -> Result<u32, String>;
}

impl ProbeChild for Child {
    fn live_pid(&mut self) -> Result<u32, String> {
        if !matches!(crate::native_process::child_running(self), Ok(true)) {
            return Err("native candidate is no longer running".into());
        }
        self.id()
            .ok_or_else(|| "native candidate has no live process ID".into())
    }
}

impl ProbeChild for crate::native_process::OwnedNativeChild {
    fn live_pid(&mut self) -> Result<u32, String> {
        if !matches!(self.is_running(), Ok(true)) {
            return Err("native process or its original group is no longer live".into());
        }
        self.id()
            .ok_or_else(|| "native candidate has no live process ID".into())
    }
}

async fn exact_listener(
    child: &mut (impl ProbeChild + Send),
    snapshot: &NativeRoleProbeSnapshot,
    port: u16,
) -> Result<ListeningSocket, String> {
    let pid = child.live_pid()?;
    let executable = snapshot.executable().to_owned();
    let identity = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || platform::listener_identity(pid, &executable, port)),
    )
    .await
    .map_err(|_| "native listener verification timed out".to_string())?
    .map_err(|_| "native listener verification did not finish".to_string())?
    .map_err(|_| "native candidate does not own the unique loopback listener".to_string())?;
    if child.live_pid()? != pid {
        return Err("native process changed while verifying its listener".into());
    }
    Ok(ListeningSocket { pid, identity })
}

/// Stock role processes must remain inside their owned Linux group before
/// and after every listener observation. The public raw observer remains
/// read-only and does not establish process-group drain evidence.
async fn exact_owned_listener(
    child: &mut crate::native_process::OwnedNativeChild,
    snapshot: &NativeRoleProbeSnapshot,
    port: u16,
) -> Result<ListeningSocket, String> {
    exact_listener(child, snapshot, port).await
}

#[cfg(test)]
mod aggregate_tests {
    use super::*;

    #[test]
    fn accepts_only_the_aggregate_and_explicitly_empty_diagnostics() {
        let redacted = br#"{"status":"ok","checks":[],"modules":[],"degraded_reasons":[]}"#;
        assert_eq!(
            serde_json::from_slice::<AggregateReadiness>(redacted)
                .unwrap()
                .status,
            NativeServingStatus::Ok
        );
        for invalid in [
            r#"{"status":"ok","checks":[{"name":"test"}]}"#,
            r#"{"status":"ok","modules":[null]}"#,
            r#"{"status":"ok","degraded_reasons":["test"]}"#,
            r#"{"status":"ok","detail":null}"#,
            r#"{"status":"ok","status":"degraded"}"#,
        ] {
            assert!(serde_json::from_str::<AggregateReadiness>(invalid).is_err());
        }
    }
}
