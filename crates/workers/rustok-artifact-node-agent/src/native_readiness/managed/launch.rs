//! Bounded successor dispatch and verified local image. The dedicated host
//! startup, worker and traffic protocols must independently consume authority.
use std::{collections::BTreeMap, path::Path, process::Stdio, time::Duration};

use rustok_artifact_node_transport::proto::{
    ClaimSuccessorIngressRequest, ClaimSuccessorLaunchRequest, ReadSuccessorServingRequest,
    RecordSuccessorIngressRequest, RenewSuccessorServingRequest, SuccessorServingResponse,
    claim_successor_ingress_response, claim_successor_launch_response,
};
use rustok_modules::{
    ModuleStaticDistributionExecutorMode, ModuleStaticDistributionRolloutStatus,
    ModuleStaticNativeIngressObservation, ModuleStaticNativeIngressObservationReceipt,
    ModuleStaticNativeIngressWorkItem, ModuleStaticNativeLaunchBootReceipt,
    ModuleStaticNativeLaunchWorkItem, ModuleStaticNativePredecessorDrainReceipt,
    ModuleStaticNativeReadinessObservation, ModuleStaticNativeReadinessStatus,
    ModuleStaticNativeServingLease, ModuleStaticNativeTrafficAuthorizationCommand,
    ModuleStaticNativeTrafficCommand, ModuleStaticNativeTrafficHandoff,
    ModuleStaticNativeWorkerConsumeCommand,
};
use rustok_runtime::{
    InstanceLayout, MANAGED_CORE_RECOVERY_COMMAND, MANAGED_CORE_UPDATE_COMMAND,
    MANAGED_CORE_UPDATE_DISPATCH_ENV, MANAGED_CORE_UPDATE_EVIDENCE_ENV,
    MANAGED_CORE_UPDATE_LAUNCH_FILE_ENV, MANAGED_CORE_UPDATE_OPS_ENV,
    MANAGED_CORE_UPDATE_ROLLOUT_ENV, MANAGED_CORE_UPDATE_SIGNER_ENV,
    MANAGED_UPDATE_WORKER_FRAME_MAX, ManagedUpdateServingAdmission, ManagedUpdateTrafficAdmission,
    ManagedUpdateWorkerAdmission, NativeRoleProbeSnapshot, NativeUpdateLaunchHandoff,
    RoleMaterializationRequest, snapshot_native_role_for_probe,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::ChildStdout,
    time::{Instant, timeout, timeout_at},
};
use uuid::Uuid;

use super::super::{
    ListeningSocket, NativeReadinessObserver, NativeServingStatus, decode_aggregate_readiness,
    exact_owned_listener, loopback_reply,
};
use super::{control_pipe::ControlPipe, first_install::FirstInstallFence, ingress::LocalIngress};
use crate::native_lease::{REVISION, RPC_TIMEOUT, rpc_error, validate_protocol};
use crate::native_process::{NATIVE_DRAIN_GRACE, OwnedNativeChild};
use sha2::{Digest, Sha256};

const INGRESS_RECHECK: Duration = Duration::from_millis(200);
const INGRESS_IO_BUDGET: Duration = Duration::from_millis(750);
const INGRESS_DEADLINE_MARGIN: Duration = Duration::from_millis(500);
mod recovery_ingress;
pub use recovery_ingress::NativeRecoveryIngress;

const SERVING_RENEW_BEFORE: Duration = Duration::from_secs(2);
const SUCCESSOR_HOLD_LIMIT: Duration = Duration::from_secs(300);

/// Node-local exchange with the independent signer. Returned files are
/// delivery hints until the executor has claimed the exact owner publication.
#[async_trait::async_trait]
pub trait NativeIngressExchange: Send + Sync {
    async fn await_publication(
        &self,
        request: rustok_modules::ModuleStaticNativeIngressRequest,
    ) -> Result<rustok_modules::ModuleStaticNativeIngressHandoff, String>;

    async fn record_receipt(
        &self,
        receipt: ModuleStaticNativeIngressObservationReceipt,
    ) -> Result<(), String>;

    /// The node operator must provision a local, one-use exit record.
    fn recovery_stop_enabled(&self) -> bool {
        false
    }

    async fn record_recovery_exit(&self, _exit: NativeRecoveryExit) -> Result<(), String> {
        Err("no local recovery exit recorder is configured".into())
    }

    /// Optional independent serving offer. With no configured delivery,
    /// remain on the original grant until it expires without trying Q.
    async fn await_serving(
        &self,
    ) -> Result<rustok_modules::ModuleStaticNativeServingHandoff, String> {
        std::future::pending().await
    }
}

pub use rustok_modules::ModuleStaticNativeRecoveryExit as NativeRecoveryExit;

enum IngressExit {
    Ordinary,
    Recovery(Result<NativeRecoveryExit, String>),
}

struct ServingOffer {
    key: Uuid,
    initial_expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

struct ServingBridge<'a> {
    work: &'a ModuleStaticNativeIngressWorkItem,
    ingress: &'a LocalIngress,
    original: ListeningSocket,
    recovery: bool,
}

pub struct NativeSuccessorIngress<'a> {
    pub observer: &'a mut NativeReadinessObserver,
    pub port: u16,
    pub exchange: &'a dyn NativeIngressExchange,
}

/// Exact launch preparation held by the executor that accepted the owner's
/// dispatch. It cannot be constructed out of a stop receipt or initial install.
#[must_use]
pub struct NativeSuccessorLaunch {
    work: ModuleStaticNativeLaunchWorkItem,
    deadline: Instant,
    recovery: bool,
}

impl NativeSuccessorLaunch {
    pub fn work(&self) -> &ModuleStaticNativeLaunchWorkItem {
        &self.work
    }

    pub fn is_live(&self) -> bool {
        Instant::now() < self.deadline
    }

    /// Rehash the exact materialized candidate within the owner budget.
    /// This returns a private verified snapshot; it does not spawn the process,
    /// release any predecessor fence, or admit workers or ingress.
    pub async fn verify_staged_image(
        &self,
        layout: &InstanceLayout,
    ) -> Result<NativeRoleProbeSnapshot, String> {
        if !self.is_live() {
            return Err("native successor dispatch expired before verifying the image".into());
        }
        let request = RoleMaterializationRequest {
            operation_id: self.work.candidate.rollout_id,
            role: "monolith".into(),
            bundle_digest: self.work.candidate.bundle_root_digest.clone(),
            artifact_digest: self.work.candidate_artifact_digest.clone(),
        };
        let layout = layout.clone();
        let snapshot = timeout_at(
            self.deadline,
            tokio::task::spawn_blocking(move || snapshot_native_role_for_probe(&layout, &request)),
        )
        .await
        .map_err(|_| "native successor dispatch expired while verifying the image")?
        .map_err(|_| "native successor image verification did not finish")?
        .map_err(|_| "native successor image does not match its materialized assignment")?;
        if !self.is_live() {
            return Err("native successor dispatch expired after verifying the image".into());
        }
        Ok(snapshot)
    }
}

pub struct NativeSuccessorBootConfig<'a> {
    pub signed_evidence_file: &'a Path,
    pub supervisor_public_key: &'a str,
    pub operations_release_id: Uuid,
    /// Explicit runtime inputs; do not inherit the agent environment.
    pub runtime_environment: &'a BTreeMap<String, String>,
    pub loopback_port: u16,
}

impl NativeSuccessorBootConfig<'_> {
    pub fn validate_settings(&self) -> Result<(), String> {
        if !self.signed_evidence_file.is_absolute()
            || self.supervisor_public_key.is_empty()
            || self.operations_release_id.is_nil()
            || self.loopback_port == 0
        {
            return Err("managed successor boot requires explicit signed deployment inputs".into());
        }
        validate_successor_environment(self.runtime_environment)
    }

    /// Check an operator-provisioned file against the confirmed stop before
    /// asking the owner for any dispatch. The owner and child independently
    /// verify the signed evidence; this local handoff alone is not authority.
    pub fn validate_handoff(
        &self,
        stopped: &ModuleStaticNativePredecessorDrainReceipt,
        handoff: &NativeUpdateLaunchHandoff,
    ) -> Result<(), String> {
        self.validate_settings()?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
            .ok_or("cannot read the successor handoff clock")?;
        if handoff.rollout_id != stopped.rollout_id
            || handoff.predecessor_rollout_id != stopped.predecessor_rollout_id
            || handoff.node_id.to_string() != stopped.node_id
            || handoff.drain_evidence_digest != stopped.evidence_digest
            || handoff.operations_release_id != self.operations_release_id
            || handoff.expires_unix_ms <= now
            || !valid_digest(&handoff.signed_evidence_digest)
            || !valid_digest(&handoff.launch_file_digest)
        {
            return Err(
                "successor handoff does not match the exact clean exit or has expired".into(),
            );
        }
        if !std::fs::symlink_metadata(self.signed_evidence_file)
            .is_ok_and(|meta| meta.is_file() && meta.len() <= 64 * 1024)
            || rustok_runtime::verify_native_artifact_digest(
                self.signed_evidence_file,
                &handoff.launch_file_digest,
            )
            .is_err()
        {
            return Err("successor launch file does not match the authorized handoff".into());
        }
        Ok(())
    }
}

/// Paused real server process holding the same exclusive local launch fence
/// as first install. Acknowledging worker admission does not admit traffic.
#[must_use = "retain or cleanly stop the managed successor"]
pub struct ManagedSuccessorBoot {
    control: ControlPipe,
    child: OwnedNativeChild,
    snapshot: NativeRoleProbeSnapshot,
    fence: FirstInstallFence,
    receipt: ModuleStaticNativeLaunchBootReceipt,
    output: BufReader<ChildStdout>,
    recovery: bool,
    admission_attempted: bool,
    admitted_worker_key: Option<Uuid>,
    traffic_attempted: bool,
    admitted_traffic_key: Option<Uuid>,
    ingress_attempted: bool,
    ingress_cleanup_uncertain: bool,
    serving_attempted: bool,
    loopback_port: u16,
    http: reqwest::Client,
}

impl ManagedSuccessorBoot {
    pub fn receipt(&self) -> &ModuleStaticNativeLaunchBootReceipt {
        &self.receipt
    }

    /// Obtain the exact owner's Recovery plan without changing ingress or
    /// sending process control. Journal verification is a separate gate.
    pub async fn claim_recovery_stop_plan(
        &mut self,
        client: &mut super::NativeRecoveryDrainClient,
        dispatch_key: Uuid,
    ) -> Result<Option<super::NativeRecoveryDrainPlan>, String> {
        let before = self.recovery_listener().await?;
        let plan = client.claim(&self.receipt, dispatch_key).await?;
        if let Some(plan) = &plan
            && (before != self.recovery_listener().await? || !plan.is_live())
        {
            return Err("recovery process, listener, or dispatch is no longer current".into());
        }
        Ok(plan)
    }

    /// Check the exact child on both sides of the owner round trip.
    pub async fn revalidate_recovery_stop_plan(
        &mut self,
        client: &mut super::NativeRecoveryDrainClient,
        plan: &mut super::NativeRecoveryDrainPlan,
    ) -> Result<(), String> {
        let before = self.recovery_listener().await?;
        plan.revalidate(client, &self.receipt).await?;
        if before != self.recovery_listener().await? || !plan.is_live() {
            return Err("recovery process, listener, or dispatch is no longer current".into());
        }
        Ok(())
    }

    async fn recovery_listener(&mut self) -> Result<ListeningSocket, String> {
        if self.child.id() != Some(self.receipt.process_id)
            || !self
                .child
                .is_running()
                .map_err(|_| "could not check owned recovery process")?
        {
            return Err("native recovery drain requires the live owned process".into());
        }
        exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await
    }

    /// Submit one already-authorized request over the owned process pipe.
    /// Once any write may have happened, do not retry an uncertain outcome.
    pub async fn confirm_worker_admission(
        &mut self,
        command: ModuleStaticNativeWorkerConsumeCommand,
    ) -> Result<(), String> {
        if self.admission_attempted
            || command.boot != self.receipt
            || command.worker_evidence_digest == self.receipt.signed_evidence_digest
            || self.child.id() != Some(self.receipt.process_id)
            || !self
                .child
                .is_running()
                .map_err(|_| "could not check successor process")?
        {
            return Err(
                "worker admission does not match a fresh request for the owned process".into(),
            );
        }
        let request = ManagedUpdateWorkerAdmission {
            launch_dispatch: command.boot.dispatch_key,
            process_id: command.boot.process_id,
            admission_key: command.admission_key,
            worker_evidence_digest: command.worker_evidence_digest,
        };
        let admission_key = request.admission_key;
        let recovery = self.recovery;
        let frame = if recovery {
            request.encode_recovery()
        } else {
            request.encode()
        }
        .map_err(|_| "invalid successor worker admission frame")?;
        self.admission_attempted = true;
        self.confirm_control_frame(frame, Duration::from_secs(5))
            .await?;
        self.admitted_worker_key = Some(admission_key);
        Ok(())
    }

    async fn confirm_control_frame(
        &mut self,
        frame: Vec<u8>,
        limit: Duration,
    ) -> Result<(), String> {
        let until = self.control.live_deadline()?.min(Instant::now() + limit);
        let pending = self.control.pending_exchange();
        timeout_at(until, async {
            self.control.send_frame(frame.clone()).await?;
            let mut reply = Vec::new();
            (&mut self.output)
                .take((MANAGED_UPDATE_WORKER_FRAME_MAX + 1) as u64)
                .read_until(b'\n', &mut reply)
                .await
                .map_err(|_| "could not read successor control acknowledgement")?;
            if reply != frame {
                return Err("successor control acknowledgement differs".into());
            }
            if self.child.id() != Some(self.receipt.process_id)
                || !self.child.is_running().map_err(
                    |_| "could not confirm the exact successor process after its control reply",
                )?
            {
                return Err("successor exited during its control exchange".into());
            }
            self.control.live_deadline()?;
            if Instant::now() >= until {
                return Err(
                    "successor control acknowledgement arrived after its exchange deadline".into(),
                );
            }
            Ok::<_, String>(())
        })
        .await
        .map_err(|_| "successor control outcome is unknown after timeout")??;
        pending.confirm();
        Ok(())
    }

    fn bound_hold(&self, deadline: Instant) -> Result<Instant, String> {
        let until = deadline.min(self.control.live_deadline()?);
        self.control.replace_live_deadline(until)?;
        Ok(until)
    }

    /// Measure the redacted ready endpoint only on this process's exact
    /// listener. This is evidence for a separate approver, not permission to
    /// expose the listener or to report a serving assignment.
    pub async fn observe_readiness(
        &mut self,
    ) -> Result<ModuleStaticNativeReadinessObservation, String> {
        self.control.live_deadline()?;
        let worker_admission_key = self
            .admitted_worker_key
            .ok_or("successor worker admission has not been confirmed")?;
        let listener =
            exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await?;
        let (code, body) = loopback_reply(&self.http, self.loopback_port, "/health/ready").await?;
        let readiness = decode_aggregate_readiness(code, &body)?;
        if exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await?
            != listener
        {
            return Err("successor changed its exact listener during measurement".into());
        }
        let status = match readiness {
            NativeServingStatus::Ok => ModuleStaticNativeReadinessStatus::Ok,
            NativeServingStatus::Degraded => ModuleStaticNativeReadinessStatus::Degraded,
            NativeServingStatus::Unhealthy => return Err("successor is not ready".into()),
        };
        self.control.live_deadline()?;
        Ok(ModuleStaticNativeReadinessObservation {
            boot: self.receipt.clone(),
            worker_admission_key,
            loopback_port: self.loopback_port,
            checked_at: chrono::Utc::now(),
            status,
            response_digest: format!("sha256:{}", hex::encode(Sha256::digest(body))),
        })
    }

    async fn wait_for_diagnostics(
        &mut self,
    ) -> Result<ModuleStaticNativeReadinessObservation, String> {
        loop {
            match self.observe_readiness().await {
                Ok(observation) => return Ok(observation),
                Err(error) if !matches!(self.child.is_running(), Ok(true)) => {
                    return Err(crate::native_process::terminate_after_failure(
                        &mut self.child,
                        error,
                    )
                    .await);
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }

    async fn probe_local_traffic(&mut self, requires_ok: bool) -> Result<(), String> {
        let socket =
            exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await?;
        let probe = observe_ingress_http(&self.http, self.loopback_port).await?;
        if exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await?
            != socket
        {
            return Err(
                "successor changed its exact socket during the loopback traffic probes".into(),
            );
        }
        if requires_ok && probe.2 == ModuleStaticNativeReadinessStatus::Degraded {
            return Err("successor became degraded after its loopback approval".into());
        }
        Ok(())
    }

    /// Delivers a pre-authorized one-use decision to the exact child. The
    /// acknowledgement is local only, not evidence of published ingress.
    pub async fn confirm_local_traffic(
        &mut self,
        command: ModuleStaticNativeTrafficCommand,
    ) -> Result<(), String> {
        self.confirm_local_traffic_for(command, false).await
    }

    async fn confirm_local_traffic_for(
        &mut self,
        command: ModuleStaticNativeTrafficCommand,
        recovery: bool,
    ) -> Result<(), String> {
        if self.recovery != recovery
            || self.traffic_attempted
            || command.boot != self.receipt
            || Some(command.worker_admission_key) != self.admitted_worker_key
            || command.loopback_port != self.loopback_port
        {
            return Err("traffic decision does not match the owned successor".into());
        }
        exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await?;
        let frame = ManagedUpdateTrafficAdmission {
            launch_dispatch: command.boot.dispatch_key,
            process_id: command.boot.process_id,
            worker_admission_key: command.worker_admission_key,
            decision_key: command.decision_key,
            attestation_digest: command.attestation_digest,
            loopback_port: command.loopback_port,
        };
        let frame = if recovery {
            frame.encode_recovery()
        } else {
            frame.encode()
        }
        .map_err(|_| "invalid successor traffic frame")?;
        self.traffic_attempted = true;
        self.confirm_control_frame(frame, Duration::from_secs(3))
            .await?;
        self.admitted_traffic_key = Some(command.decision_key);
        Ok(())
    }

    /// Ask the exact application to adopt an independently granted lease
    /// while its temporary app gate is still live. This acknowledgement
    /// does not itself extend the separate ingress bridge or set Active.
    pub async fn confirm_serving_handoff(
        &mut self,
        lease: &ModuleStaticNativeServingLease,
    ) -> Result<(), String> {
        self.confirm_serving_handoff_for(lease, false).await
    }

    async fn confirm_serving_handoff_for(
        &mut self,
        lease: &ModuleStaticNativeServingLease,
        recovery: bool,
    ) -> Result<(), String> {
        if self.recovery != recovery
            || self.serving_attempted
            || self.admitted_traffic_key != Some(lease.bridge.traffic_decision_key)
            || self.admitted_worker_key != Some(lease.bridge.worker_admission_key)
            || lease.bridge.boot != self.receipt
            || lease.bridge.backend_port != self.loopback_port
            || lease.remaining_window().is_none()
        {
            return Err("serving handoff does not match the owned successor".into());
        }
        exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await?;
        let frame = ManagedUpdateServingAdmission {
            launch_dispatch: self.receipt.dispatch_key,
            process_id: self.receipt.process_id,
            traffic_decision_key: lease.bridge.traffic_decision_key,
            lease_key: lease.lease_key,
            loopback_port: self.loopback_port,
        };
        let frame = if recovery {
            frame.encode_recovery()
        } else {
            frame.encode()
        }
        .map_err(|_| "invalid successor serving frame")?;
        self.serving_attempted = true;
        self.confirm_control_frame(frame, Duration::from_secs(2))
            .await?;
        Ok(())
    }

    /// Serve an independently authorized single-host ingress bridge. Only
    /// a distinct IPv4 loopback listener is supported in this topology.
    /// This never reports Active or binds directly to a public interface.
    pub async fn supervise_ingress_bridge(
        &mut self,
        observer: &mut NativeReadinessObserver,
        listener: tokio::net::TcpListener,
        publication_key: Uuid,
        shutdown: impl std::future::Future<Output = ()>,
    ) -> Result<(), String> {
        self.supervise_renewable_ingress_bridge(
            observer,
            listener,
            publication_key,
            |_| std::future::pending(),
            shutdown,
        )
        .await
    }

    /// Retain one loopback listener across the independent serving handoff.
    /// The trusted caller may supply the key of an already owner-authorized
    /// lease after seeing the exact live ingress receipt. A receipt alone
    /// cannot open a serving lease. This never reports Active.
    pub async fn supervise_renewable_ingress_bridge<F, Offer>(
        &mut self,
        observer: &mut NativeReadinessObserver,
        listener: tokio::net::TcpListener,
        publication_key: Uuid,
        offer_serving_key: F,
        shutdown: impl std::future::Future<Output = ()>,
    ) -> Result<(), String>
    where
        F: FnOnce(ModuleStaticNativeIngressObservationReceipt) -> Offer,
        Offer: std::future::Future<Output = Result<Uuid, String>>,
    {
        let address = listener
            .local_addr()
            .map_err(|_| "successor ingress has no local address")?;
        let result = self
            .supervise_ingress_publication(
                observer,
                address,
                publication_key,
                None,
                || std::future::ready(Ok(listener)),
                |receipt| async move {
                    let key = offer_serving_key(receipt).await?;
                    Ok(ServingOffer {
                        key,
                        initial_expires_at: None,
                    })
                },
                None,
                shutdown,
            )
            .await;
        if result.is_err() {
            self.control.withdraw();
        }
        result.map(|_| ())
    }

    /// Run the shared bridge while its exact owner publication is live.
    /// The stock path supplies a lazy bind so the port does not open even
    /// briefly before owner approval. Retain the old budget until Q succeeds.
    #[allow(clippy::too_many_arguments)]
    async fn supervise_ingress_publication<F, Offer, B, Bind>(
        &mut self,
        observer: &mut NativeReadinessObserver,
        address: std::net::SocketAddr,
        publication_key: Uuid,
        bound: Option<(Instant, chrono::DateTime<chrono::Utc>)>,
        bind: B,
        offer_serving_key: F,
        recovery: Option<&dyn NativeIngressExchange>,
        shutdown: impl std::future::Future<Output = ()>,
    ) -> Result<IngressExit, String>
    where
        F: FnOnce(ModuleStaticNativeIngressObservationReceipt) -> Offer,
        Offer: std::future::Future<Output = Result<ServingOffer, String>>,
        B: FnOnce() -> Bind,
        Bind: std::future::Future<Output = Result<tokio::net::TcpListener, String>>,
    {
        use std::net::{IpAddr, Ipv4Addr};
        use tokio::time::{sleep, sleep_until};
        let worker_key = self
            .admitted_worker_key
            .ok_or("successor workers were not acknowledged")?;
        let traffic_key = self
            .admitted_traffic_key
            .ok_or("successor local traffic was not acknowledged")?;
        if self.recovery
            || self.ingress_attempted
            || publication_key.is_nil()
            || address.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST)
            || address.port() == self.loopback_port
            || observer.node_id.to_string() != self.receipt.node_id
        {
            return Err("successor ingress requires a fresh exact single-host publication".into());
        }
        self.ingress_attempted = true;
        let dispatch_key = Uuid::new_v4();
        let original_socket =
            exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await?;
        let sent = Instant::now();
        tokio::pin!(shutdown);
        let work = tokio::select! {
            biased;
            _ = &mut shutdown => return Ok(IngressExit::Ordinary),
            result = observer.claim_successor_ingress(self.receipt.rollout_id, publication_key, dispatch_key) => result?,
        }.ok_or("owner denied successor ingress")?;
        if work.publication_key != publication_key
            || work.boot != self.receipt
            || work.worker_admission_key != worker_key
            || work.traffic_decision_key != traffic_key
            || work.ingress_port != address.port()
            || work.backend_port != self.loopback_port
        {
            return Err("successor ingress targets a different process or port".into());
        }
        let mut deadline = self
            .control
            .live_deadline()?
            .min(ingress_deadline(sent, work.remaining_window())?);
        if let Some((local_cap, handoff_expires_at)) = bound {
            if work.expires_at > handoff_expires_at {
                return Err("owner ingress window exceeds its exact delivered approval".into());
            }
            deadline = deadline.min(local_cap);
        }
        if exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await?
            != original_socket
            || Instant::now() >= deadline
        {
            return Err("successor listener or ingress window changed before forwarding".into());
        }
        self.control.replace_live_deadline(deadline)?;
        let listener = tokio::select! {
            biased;
            _ = &mut shutdown => return Ok(IngressExit::Ordinary),
            result = timeout_at(deadline, bind()) => result.map_err(|_| "successor ingress expired before binding")??,
        };
        if listener.local_addr().ok() != Some(address) || Instant::now() >= deadline {
            return Err(
                "bound successor ingress does not match the admitted address or deadline".into(),
            );
        }
        self.ingress_cleanup_uncertain = true;
        let mut ingress = LocalIngress::start(
            listener,
            original_socket,
            self.snapshot.executable().to_owned(),
            self.loopback_port,
            deadline,
        );
        let running = async {
            let observation = tokio::select! {
                biased;
                _ = &mut shutdown => return Ok(IngressExit::Ordinary),
                measurement = timeout_at(
                    deadline.min(Instant::now() + INGRESS_IO_BUDGET),
                    self.measure_ingress(&work, &ingress, original_socket),
                ) => measurement.map_err(|_| "successor ingress expired before observation")??,
            };
            let receipt = tokio::select! {
                biased;
                _ = &mut shutdown => return Ok(IngressExit::Ordinary),
                receipt = timeout_at(
                    deadline.min(Instant::now() + INGRESS_IO_BUDGET),
                    observer.record_successor_ingress(&work, observation),
                ) => receipt.map_err(|_| "successor ingress expired before evidence acknowledgement")??,
            };
            if Instant::now() >= deadline || ingress.is_finished() {
                return Err("successor ingress expired before its serving offer".into());
            }
            let offer = offer_serving_key(receipt);
            tokio::pin!(offer);
            let mut lease: Option<ModuleStaticNativeServingLease> = None;
            let mut recovery_client = recovery
                .filter(|exchange| exchange.recovery_stop_enabled())
                .map(|_| (super::NativeRecoveryDrainClient::from_authenticated(observer.controller.clone()), Uuid::new_v4()));

            loop {
                let offered = tokio::select! {
                    biased;
                    _ = &mut shutdown => return Ok(IngressExit::Ordinary),
                    _ = sleep_until(deadline) => return Err("successor ingress or serving lease expired".into()),
                    key = &mut offer, if lease.is_none() => Some(key?),
                    _ = sleep(INGRESS_RECHECK) => None,
                };
                if ingress.is_finished() {
                    return Err("successor ingress forwarder stopped".into());
                }

                if let Some(offered) = offered {
                    let adopted = tokio::select! {
                        biased;
                        _ = &mut shutdown => return Ok(IngressExit::Ordinary),
                        result = timeout_at(deadline, self.adopt_serving_offer(observer, &work, &ingress, original_socket, offered, false)) => result.map_err(|_| "temporary bridge expired during serving handoff")??,
                    };
                    // Only an exact application acknowledgement can transfer the
                    // still-live bridge to an independently confirmed owner lease.
                    super::publish_local_deadline(&ingress, &self.control, adopted.1)?;
                    deadline = adopted.1;
                    lease = Some(adopted.0);
                    tracing::info!(
                        rollout_id = %work.boot.rollout_id,
                        pid = work.boot.process_id,
                        port = work.ingress_port,
                        "same loopback proxy adopted the renewable serving lease; rollout phase unchanged"
                    );
                    continue;
                }

                if lease.is_some()
                    && let Some((client, key)) = &mut recovery_client
                {
                    // A denied, unreachable, or expired owner decision is
                    // not a shutdown signal. Keep serving under the old lease.
                    let checked = timeout_at(deadline.min(Instant::now() + INGRESS_IO_BUDGET), async {
                        let Some(mut plan) = self.claim_recovery_stop_plan(client, *key).await? else {
                            return Ok::<_, String>(None);
                        };
                        self.revalidate_recovery_stop_plan(client, &mut plan).await?;
                        self.check_ingress_listener(&ingress, original_socket).await?;
                        Ok(Some(plan))
                    }).await;
                    if let Ok(Ok(Some(plan))) = checked
                        && plan.is_live()
                        && Instant::now() < deadline
                    {
                        // Stop accepting and join every forwarded connection
                        // before delivering EOF to the retained child. The
                        // owner stop budget may expire during that await.
                        ingress.close().await?;
                        self.ingress_cleanup_uncertain = false;
                        if !plan.is_live() || Instant::now() >= deadline {
                            return Err("Recovery stop authorization expired while withdrawing ingress".into());
                        }
                        if self.recovery_listener().await? != original_socket {
                            return Err("Recovery backend listener changed while withdrawing ingress".into());
                        }
                        if !plan.is_live() || Instant::now() >= deadline {
                            return Err("Recovery stop authorization expired before EOF".into());
                        }
                        // The sole writer checks the stop and serving windows
                        // again before dropping the pipe and confirming EOF.
                        self.control.request_eof(Some(plan.deadline())).await?;
                        let result = self.observe_recovery_exit(plan).await;
                        return Ok(IngressExit::Recovery(result));
                    }
                }

                let update = tokio::select! {
                    biased;
                    _ = &mut shutdown => return Ok(IngressExit::Ordinary),
                    result = timeout_at(deadline.min(Instant::now() + INGRESS_IO_BUDGET), async {
                        self.check_ingress_listener(&ingress, original_socket).await?;
                        let sent = Instant::now();
                        if let Some(current) = lease.as_ref() {
                            Ok::<_, String>(self.refresh_serving_lease(observer, ServingBridge { work: &work, ingress: &ingress, original: original_socket, recovery: false }, current, &mut deadline).await?.map(|(next, until)| (Some(next), until)))
                        } else {
                            let current = observer.claim_successor_ingress(self.receipt.rollout_id, publication_key, dispatch_key)
                                .await?.ok_or("owner withdrew successor ingress")?;
                            let mut expected = work.clone();
                            expected.issued_at = current.issued_at;
                            if current != expected {
                                return Err("successor ingress scope or deadline changed".into());
                            }
                            self.check_ingress_listener(&ingress, original_socket).await?;
                            let until = ingress_deadline(sent, current.remaining_window())?;
                            if until < deadline {
                                Ok(Some((None, until)))
                            } else {
                                Ok(None)
                            }
                        }
                    }) => result.map_err(|_| "successor ingress revalidation timed out")??,
                };
                if let Some((updated_lease, until)) = update {
                    super::publish_local_deadline(&ingress, &self.control, until)?;
                    deadline = until;
                    lease = updated_lease;
                }
            }
        }.await;
        if running.is_err() {
            self.control.withdraw();
        }
        let closed = ingress.close().await;
        if closed.is_ok() {
            self.ingress_cleanup_uncertain = false;
        }
        if closed.is_err() {
            self.control.withdraw();
        }
        closed?;
        running
    }

    /// A serving offer never opens a new listener. Both Update and Recovery
    /// preserve their distinct owner channel and exact child control frame.
    async fn adopt_serving_offer(
        &mut self,
        observer: &mut NativeReadinessObserver,
        work: &ModuleStaticNativeIngressWorkItem,
        ingress: &LocalIngress,
        original: ListeningSocket,
        offered: ServingOffer,
        recovery: bool,
    ) -> Result<(ModuleStaticNativeServingLease, Instant), String> {
        let sent = Instant::now();
        let granted = timeout(
            INGRESS_IO_BUDGET,
            observer.read_serving_for(work, offered.key, recovery),
        )
        .await
        .map_err(|_| "serving offer could not be confirmed in time")??;
        if granted.generation != 1
            || offered
                .initial_expires_at
                .is_some_and(|expiry| expiry != granted.expires_at)
        {
            return Err(
                "serving handoff requires the exact original lease generation and expiry".into(),
            );
        }
        let until = ingress_deadline(sent, granted.remaining_window())?;
        timeout_at(until, async {
            self.confirm_serving_handoff_for(&granted, recovery).await?;
            self.check_ingress_listener(ingress, original).await
        })
        .await
        .map_err(|_| "serving lease expired during the application handoff")??;
        Ok((granted, until))
    }

    async fn refresh_serving_lease(
        &mut self,
        observer: &mut NativeReadinessObserver,
        bridge: ServingBridge<'_>,
        current: &ModuleStaticNativeServingLease,
        deadline: &mut Instant,
    ) -> Result<Option<(ModuleStaticNativeServingLease, Instant)>, String> {
        let ServingBridge {
            work,
            ingress,
            original,
            recovery,
        } = bridge;
        self.check_ingress_listener(ingress, original).await?;
        let sent = Instant::now();
        let observed = observer
            .read_serving_for(work, current.lease_key, recovery)
            .await?;
        let bounded = checked_serving_deadline(current, &observed, sent, Some(*deadline))?;
        if bounded < *deadline {
            super::publish_local_deadline(ingress, &self.control, bounded)?;
            *deadline = bounded;
        }
        if bounded.saturating_duration_since(Instant::now()) > SERVING_RENEW_BEFORE {
            return Ok(None);
        }
        let (renewed, until) = timeout_at(bounded, async {
            let proof = self.measure_ingress(work, ingress, original).await?;
            let sent = Instant::now();
            let next = observer
                .renew_serving_for(work, &observed, proof, recovery)
                .await?;
            self.check_ingress_listener(ingress, original).await?;
            let until = checked_serving_deadline(&observed, &next, sent, None)?;
            Ok::<_, String>((next, until))
        })
        .await
        .map_err(|_| "serving lease expired before renewal")??;
        Ok(Some((renewed, until)))
    }

    async fn check_ingress_listener(
        &mut self,
        ingress: &LocalIngress,
        original_socket: ListeningSocket,
    ) -> Result<(), String> {
        if ingress.is_finished()
            || exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await?
                != original_socket
        {
            return Err("successor ingress or its exact backend listener stopped".into());
        }
        Ok(())
    }

    async fn measure_ingress(
        &mut self,
        work: &ModuleStaticNativeIngressWorkItem,
        ingress: &LocalIngress,
        original_socket: ListeningSocket,
    ) -> Result<ModuleStaticNativeIngressObservation, String> {
        self.check_ingress_listener(ingress, original_socket)
            .await?;
        let (serving_body_digest, readiness_body_digest, readiness_status) =
            observe_ingress_http(&self.http, work.ingress_port).await?;
        self.check_ingress_listener(ingress, original_socket)
            .await?;
        Ok(ModuleStaticNativeIngressObservation {
            rollout_id: work.boot.rollout_id,
            publication_key: work.publication_key,
            dispatch_key: work.dispatch_key,
            process_id: work.boot.process_id,
            ingress_port: work.ingress_port,
            backend_port: work.backend_port,
            checked_at: chrono::Utc::now(),
            serving_body_digest,
            readiness_body_digest,
            readiness_status,
        })
    }

    /// Wait for local delivery of one owner decision, then retain only the
    /// diagnostic listener. Never publish ingress or report the rollout Active.
    pub async fn supervise_workers(
        self,
        delivery: impl std::future::Future<
            Output = Result<rustok_runtime::NativeUpdateWorkerHandoff, String>,
        >,
        shutdown: impl std::future::Future<Output = ()>,
        max_wait: Duration,
    ) -> Result<(), String> {
        self.supervise_worker_traffic(delivery, |_| async { Ok(None) }, shutdown, max_wait)
            .await
    }

    /// Optional separately authorized loopback exercise after diagnostic
    /// readiness. Never binds ingress or reports an assignment phase.
    pub async fn supervise_worker_traffic<F, G>(
        self,
        delivery: impl std::future::Future<
            Output = Result<rustok_runtime::NativeUpdateWorkerHandoff, String>,
        >,
        traffic: F,
        shutdown: impl std::future::Future<Output = ()>,
        max_wait: Duration,
    ) -> Result<(), String>
    where
        F: FnOnce(ModuleStaticNativeReadinessObservation) -> G,
        G: std::future::Future<Output = Result<Option<ModuleStaticNativeTrafficHandoff>, String>>,
    {
        self.supervise_worker_traffic_with_ingress(delivery, traffic, None, shutdown, max_wait)
            .await
    }

    /// Stock paused successor sequence, with an optional independently
    /// granted publication and independently approved renewable serving.
    /// Neither is an Active report.
    pub async fn supervise_worker_traffic_with_ingress<F, G>(
        mut self,
        delivery: impl std::future::Future<
            Output = Result<rustok_runtime::NativeUpdateWorkerHandoff, String>,
        >,
        traffic: F,
        ingress: Option<NativeSuccessorIngress<'_>>,
        shutdown: impl std::future::Future<Output = ()>,
        max_wait: Duration,
    ) -> Result<(), String>
    where
        F: FnOnce(ModuleStaticNativeReadinessObservation) -> G,
        G: std::future::Future<Output = Result<Option<ModuleStaticNativeTrafficHandoff>, String>>,
    {
        if self.recovery {
            return self
                .drain_after_successor_failure(
                    "Recovery cannot enter the Update traffic supervisor".into(),
                )
                .await;
        }
        let deadline = match self.bound_hold(Instant::now() + max_wait.min(SUCCESSOR_HOLD_LIMIT)) {
            Ok(deadline) => deadline,
            Err(error) => return self.drain_after_successor_failure(error).await,
        };
        tokio::pin!(shutdown);
        let handoff = tokio::select! {
            biased;
            _ = &mut shutdown => return self.drain().await,
            reason = watch_successor_exit(&mut self.child) => return Err(format!("before worker admission: {reason}")),
            result = tokio::time::timeout_at(deadline, delivery) => match result {
                Ok(Ok(handoff)) => handoff,
                Ok(Err(error)) => return self.drain_after_successor_failure(error).await,
                Err(_) => return self.drain_after_successor_failure("worker handoff timed out".into()).await,
            }
        };
        let command = match worker_handoff_command(
            &self.receipt,
            handoff,
            chrono::Utc::now().timestamp_millis(),
        ) {
            Ok(command) => command,
            Err(error) => return self.drain_after_successor_failure(error).await,
        };
        let confirmed = tokio::select! {
            biased;
            _ = &mut shutdown => return self.drain().await,
            result = tokio::time::timeout_at(deadline, self.confirm_worker_admission(command)) => result,
        };
        match confirmed {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return self.drain_after_successor_failure(error).await,
            Err(_) => {
                return self
                    .drain_after_successor_failure("worker admission outcome timed out".into())
                    .await;
            }
        }

        // Readiness may lag the U acknowledgement while the listener starts.
        // Reserve at most 30 seconds for measurement, never outside this hold.
        let ready_until = deadline.min(Instant::now() + Duration::from_secs(30));
        let observation = tokio::select! {
            biased;
            _ = &mut shutdown => return self.drain().await,
            result = tokio::time::timeout_at(ready_until, self.wait_for_diagnostics()) => match result {
                Ok(Ok(observation)) => observation,
                Ok(Err(error)) => return Err(format!("successor exited before diagnostic readiness; fence retained: {error}")),
                Err(_) => return self.drain_after_successor_failure("successor did not reach diagnostic readiness".into()).await,
            }
        };
        tracing::info!(
            rollout_id = %observation.boot.rollout_id,
            pid = observation.boot.process_id,
            status = ?observation.status,
            response_digest = %observation.response_digest,
            "successor reached diagnostic readiness; business traffic remains closed"
        );

        // Receipt freshness is enforced again by the owner. Keep the
        // same sample locally, so a handoff cannot substitute another probe.
        let handoff = tokio::select! {
            biased;
            _ = &mut shutdown => return self.drain().await,
            reason = watch_successor_exit(&mut self.child) => return Err(format!("before traffic admission: {reason}")),
            result = timeout_at(deadline.min(Instant::now() + Duration::from_secs(ModuleStaticNativeReadinessObservation::MAX_AGE_SECONDS as u64)), traffic(observation.clone())) => match result {
                Ok(Ok(handoff)) => handoff,
                Ok(Err(error)) => return self.drain_after_successor_failure(error).await,
                Err(_) => return self.drain_after_successor_failure("no separate loopback traffic approval before readiness expired".into()).await,
            }
        };

        let deadline = if let Some(handoff) = handoff {
            let traffic_expires_at = handoff.expires_at;
            let sent = Instant::now();
            let (command, budget) =
                match traffic_handoff_command(&observation, handoff, chrono::Utc::now()) {
                    Ok(value) => value,
                    Err(error) => return self.drain_after_successor_failure(error).await,
                };
            let end = match self.bound_hold(deadline.min(sent + budget)) {
                Ok(end) => end,
                Err(error) => return self.drain_after_successor_failure(error).await,
            };
            let result = tokio::select! {
                biased;
                _ = &mut shutdown => return self.drain().await,
                result = timeout_at(end, async {
                    self.confirm_local_traffic(command.clone()).await?;
                    self.probe_local_traffic(observation.status == ModuleStaticNativeReadinessStatus::Ok).await
                }) => result,
            };
            match result {
                Ok(Ok(())) => {
                    tracing::info!(rollout_id = %self.receipt.rollout_id, pid = self.receipt.process_id,
                    "temporary loopback traffic passed both health probes; ingress remains closed")
                }
                Ok(Err(error)) => return self.drain_after_successor_failure(error).await,
                Err(_) => {
                    return self
                        .drain_after_successor_failure(
                            "loopback traffic window elapsed before both health probes".into(),
                        )
                        .await;
                }
            }
            if let Some(ingress) = ingress {
                let request = rustok_modules::ModuleStaticNativeIngressRequest {
                    traffic: command,
                    ingress_port: ingress.port,
                    traffic_expires_at,
                };
                let handoff = tokio::select! {
                    biased;
                    _ = &mut shutdown => return self.drain().await,
                    reason = watch_successor_exit(&mut self.child) => return Err(format!("before ingress publication: {reason}")),
                    result = timeout_at(end, ingress.exchange.await_publication(request.clone())) => match result {
                        Ok(Ok(handoff)) => handoff,
                        Ok(Err(error)) => return self.drain_after_successor_failure(error).await,
                        Err(_) => return self.drain_after_successor_failure("no separate ingress publication before loopback expired".into()).await,
                    },
                };
                let now = chrono::Utc::now();
                if handoff.request != request
                    || [
                        request.traffic.boot.dispatch_key,
                        request.traffic.worker_admission_key,
                        request.traffic.decision_key,
                        Uuid::nil(),
                    ]
                    .contains(&handoff.publication_key)
                    || handoff.expires_at <= now
                    || handoff.expires_at > traffic_expires_at
                {
                    return self
                        .drain_after_successor_failure(
                            "ingress handoff differs from the exact live loopback request".into(),
                        )
                        .await;
                }
                let address =
                    std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, ingress.port));
                let exchange = ingress.exchange;
                let mut recovery_reporter = super::NativeRecoveryDrainClient::from_authenticated(
                    ingress.observer.controller.clone(),
                );
                let result = self
                    .supervise_ingress_publication(
                        ingress.observer,
                        address,
                        handoff.publication_key,
                        Some((end, handoff.expires_at)),
                        || async {
                            tokio::net::TcpListener::bind(address).await.map_err(|_| {
                                "cannot bind the admitted successor loopback ingress".into()
                            })
                        },
                        |receipt| async move {
                            exchange.record_receipt(receipt.clone()).await?;
                            let handoff = exchange.await_serving().await?;
                            if handoff.receipt != receipt
                                || [Uuid::nil(), receipt.publication_key, receipt.dispatch_key]
                                    .contains(&handoff.lease_key)
                                || handoff.initial_expires_at <= chrono::Utc::now()
                            {
                                return Err(
                                    "serving handoff does not match the exact live ingress receipt"
                                        .into(),
                                );
                            }
                            Ok(ServingOffer {
                                key: handoff.lease_key,
                                initial_expires_at: Some(handoff.initial_expires_at),
                            })
                        },
                        Some(exchange),
                        &mut shutdown,
                    )
                    .await;
                return match result {
                    Ok(IngressExit::Ordinary) => self.drain().await,
                    Ok(IngressExit::Recovery(result)) => {
                        let exit = result?;
                        exchange.record_recovery_exit(exit.clone()).await?;
                        recovery_reporter.record_exit(&exit).await?;
                        self.fence.release()
                    }
                    Err(error) => self.drain_after_successor_failure(error).await,
                };
            }
            end
        } else {
            deadline
        };

        let hold_expired = if self.admitted_traffic_key.is_some() {
            "successor loopback window expired without a serving transition"
        } else {
            "successor diagnostic hold expired without a serving transition"
        };
        tokio::select! {
            biased;
            _ = &mut shutdown => self.drain().await,
            reason = watch_successor_exit(&mut self.child) => Err(format!("after successor readiness: {reason}")),
            _ = tokio::time::sleep_until(deadline) => self.drain_after_successor_failure(
                hold_expired.into()
            ).await,
        }
    }

    async fn observe_recovery_exit(
        &mut self,
        plan: super::NativeRecoveryDrainPlan,
    ) -> Result<NativeRecoveryExit, String> {
        crate::native_process::confirm_clean_exit(
            &mut self.child,
            NATIVE_DRAIN_GRACE,
            "Recovery process",
        )
        .await?;
        Ok(plan.into_exit(self.receipt.clone()))
    }

    async fn drain_after_successor_failure(mut self, error: String) -> Result<(), String> {
        if !self.admission_attempted && self.control.live_deadline().is_ok() {
            // Nothing has been sent to the paused worker gate.
            return match self.drain().await {
                Ok(()) => Err(error),
                Err(drain) => Err(format!("{error}; {drain}")),
            };
        }
        Err(self.cleanup_after_control_loss(error).await)
    }

    async fn cleanup_after_control_loss(&mut self, reason: String) -> String {
        self.control.withdraw();
        let joined = timeout(Duration::from_secs(1), self.control.withdraw_and_join()).await;
        if matches!(joined, Ok(Ok(()))) {
            match crate::native_process::confirm_clean_exit(
                &mut self.child,
                NATIVE_DRAIN_GRACE,
                "managed successor after control withdrawal",
            )
            .await
            {
                Ok(()) => format!(
                    "{reason}; ordinary host exit confirmed after withdrawal; local fence retained"
                ),
                Err(error) => format!("{reason}; {error}"),
            }
        } else {
            crate::native_process::terminate_after_failure(&mut self.child, reason).await
        }
    }

    /// Consume a separately signed worker decision and measure diagnostics
    /// with no ingress or renewable serving. An optional independent local
    /// traffic decision applies only to the exact healthy retained child.
    pub async fn supervise_recovery_workers<F, G>(
        mut self,
        delivery: impl std::future::Future<
            Output = Result<rustok_runtime::NativeUpdateWorkerHandoff, String>,
        >,
        record: F,
        traffic_delivery: impl std::future::Future<
            Output = Result<Option<ModuleStaticNativeTrafficHandoff>, String>,
        >,
        ingress: Option<NativeRecoveryIngress<'_>>,
        shutdown: impl std::future::Future<Output = ()>,
        deadline: Instant,
    ) -> Result<(), String>
    where
        F: FnOnce(ModuleStaticNativeReadinessObservation) -> G,
        G: std::future::Future<Output = Result<(), String>>,
    {
        if !self.recovery {
            return self
                .drain_after_successor_failure(
                    "Recovery worker supervision requires a Recovery child".into(),
                )
                .await;
        }
        let deadline = match self.bound_hold(deadline) {
            Ok(deadline) => deadline,
            Err(error) => return self.drain_after_successor_failure(error).await,
        };
        tokio::pin!(shutdown);
        let handoff = tokio::select! {
            biased;
            _ = &mut shutdown => return self.drain().await,
            reason = watch_successor_exit(&mut self.child) => return Err(reason),
            result = timeout_at(deadline, delivery) => match result {
                Ok(Ok(handoff)) => handoff,
                Ok(Err(error)) => return self.drain_after_successor_failure(error).await,
                Err(_) => return self.drain_after_successor_failure("Recovery worker handoff timed out".into()).await,
            }
        };
        let command = match worker_handoff_command(
            &self.receipt,
            handoff,
            chrono::Utc::now().timestamp_millis(),
        ) {
            Ok(command) => command,
            Err(error) => return self.drain_after_successor_failure(error).await,
        };
        let confirmed = tokio::select! {
            biased;
            _ = &mut shutdown => return self.drain().await,
            result = timeout_at(deadline, self.confirm_worker_admission(command)) => result,
        };
        match confirmed {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return self.drain_after_successor_failure(error).await,
            Err(_) => {
                return self
                    .drain_after_successor_failure(
                        "Recovery worker admission outcome timed out".into(),
                    )
                    .await;
            }
        }
        let ready_until = deadline.min(Instant::now() + Duration::from_secs(30));
        let observation = tokio::select! {
            biased;
            _ = &mut shutdown => return self.drain().await,
            result = timeout_at(ready_until, self.wait_for_diagnostics()) => match result {
                Ok(Ok(observation)) => observation,
                Ok(Err(error)) => return Err(format!("Recovery child exited before diagnostics; fence retained: {error}")),
                Err(_) => return self.drain_after_successor_failure("Recovery diagnostics did not become available".into()).await,
            }
        };
        let recorded = tokio::select! {
            biased;
            _ = &mut shutdown => return self.drain().await,
            reason = watch_successor_exit(&mut self.child) => return Err(reason),
            result = timeout_at(ready_until, record(observation.clone())) => result,
        };
        match recorded {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return self.drain_after_successor_failure(error).await,
            Err(_) => {
                return self
                    .drain_after_successor_failure("Recovery diagnostic record timed out".into())
                    .await;
            }
        }
        let sample_window = deadline.min(
            Instant::now()
                + Duration::from_secs(
                    ModuleStaticNativeReadinessObservation::MAX_AGE_SECONDS as u64,
                ),
        );
        let traffic = tokio::select! {
            biased;
            _ = &mut shutdown => return self.drain().await,
            reason = watch_successor_exit(&mut self.child) => return Err(reason),
            result = timeout_at(sample_window, traffic_delivery) => match result {
                Ok(Ok(handoff)) => handoff,
                Ok(Err(error)) => return self.drain_after_successor_failure(error).await,
                Err(_) => return self.drain_after_successor_failure("Recovery loopback handoff timed out".into()).await,
            }
        };
        if let Some(handoff) = traffic {
            if observation.status != ModuleStaticNativeReadinessStatus::Ok {
                return self
                    .drain_after_successor_failure(
                        "Recovery traffic needs healthy diagnostics".into(),
                    )
                    .await;
            }
            let traffic_expires_at = handoff.expires_at;
            let sent = Instant::now();
            let (command, budget) =
                match traffic_handoff_command(&observation, handoff, chrono::Utc::now()) {
                    Ok(value) => value,
                    Err(error) => return self.drain_after_successor_failure(error).await,
                };
            let end = deadline.min(sent + budget);
            let admitted = tokio::select! {
                biased;
                _ = &mut shutdown => return self.drain().await,
                result = timeout_at(end, async {
                    self.confirm_local_traffic_for(command.clone(), true).await?;
                    self.probe_local_traffic(true).await
                }) => result,
            };
            match admitted {
                Ok(Ok(())) => {
                    tracing::info!(rollout_id = %self.receipt.rollout_id, pid = self.receipt.process_id,
                    "temporary Recovery loopback traffic verified; ingress remains closed")
                }
                Ok(Err(error)) => return self.drain_after_successor_failure(error).await,
                Err(_) => {
                    return self
                        .drain_after_successor_failure(
                            "Recovery loopback window elapsed before verification".into(),
                        )
                        .await;
                }
            }
            if let Some(ingress) = ingress {
                let result = self
                    .supervise_recovery_ingress(
                        ingress,
                        command,
                        traffic_expires_at,
                        end,
                        &mut shutdown,
                    )
                    .await;
                match result {
                    Ok(true) => return self.drain().await,
                    Ok(false) => {}
                    Err(error) => return self.drain_after_successor_failure(error).await,
                }
            }
        }
        tokio::select! {
            biased;
            _ = &mut shutdown => {},
            _ = tokio::time::sleep_until(deadline) => return self.drain_after_successor_failure("Recovery diagnostic hold expired".into()).await,
            reason = watch_successor_exit(&mut self.child) => return Err(reason),
        }
        self.drain().await
    }

    /// Own the paused PID until deliberate shutdown, without emitting a
    /// worker, traffic or serving admission. A surprise exit is fenced; a
    /// supervised shutdown can release the local fence only after clean EOF.
    pub async fn supervise_paused(
        mut self,
        shutdown: impl std::future::Future<Output = ()>,
        max_wait: Duration,
    ) -> Result<(), String> {
        let deadline = match self.bound_hold(Instant::now() + max_wait.min(SUCCESSOR_HOLD_LIMIT)) {
            Ok(deadline) => deadline,
            Err(error) => return self.drain_after_successor_failure(error).await,
        };
        tokio::select! {
            biased;
            _ = shutdown => self.drain().await,
            reason = watch_successor_exit(&mut self.child) => Err(reason),
            _ = tokio::time::sleep_until(deadline) => self.drain_after_successor_failure(
                "paused successor hold expired before worker admission".into()
            ).await,
        }
    }

    pub async fn drain(mut self) -> Result<(), String> {
        if self.ingress_cleanup_uncertain
            || self.child.id() != Some(self.receipt.process_id)
            || !matches!(self.child.is_running(), Ok(true))
        {
            let reason = "managed successor has no proven live process or ingress cleanup";
            return Err(self.cleanup_after_control_loss(reason.into()).await);
        }
        if let Err(error) = self.control.request_eof(None).await {
            return Err(self.cleanup_after_control_loss(error).await);
        }
        crate::native_process::confirm_clean_exit(
            &mut self.child,
            NATIVE_DRAIN_GRACE,
            "managed successor",
        )
        .await?;
        self.fence.release()
    }
}

// Observe the retained process without reaping the Linux group leader.
// The independently owned writer, not a Child::wait poll, decides EOF.
async fn watch_successor_exit(child: &mut OwnedNativeChild) -> String {
    loop {
        match child.is_running() {
            Ok(false) => {
                return crate::native_process::terminate_after_failure(
                    child,
                    "successor exited without a supervised drain".into(),
                )
                .await;
            }
            Err(_) => {
                return crate::native_process::terminate_after_failure(
                    child,
                    "could not confirm the successor status".into(),
                )
                .await;
            }
            Ok(true) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

fn traffic_handoff_command(
    observation: &ModuleStaticNativeReadinessObservation,
    handoff: ModuleStaticNativeTrafficHandoff,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(ModuleStaticNativeTrafficCommand, Duration), String> {
    let budget = (handoff.expires_at - now).to_std().ok().filter(|value| {
        !value.is_zero()
            && *value
                <= Duration::from_secs(
                    ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS as u64,
                )
    });
    if &handoff.observation != observation
        || handoff.decision_key.is_nil()
        || [
            observation.boot.dispatch_key,
            observation.worker_admission_key,
        ]
        .contains(&handoff.decision_key)
        || !valid_digest(&handoff.attestation_digest)
        || handoff.attestation_digest == observation.response_digest
        || handoff.attestation_digest == observation.boot.signed_evidence_digest
    {
        return Err("traffic handoff does not match the exact local readiness observation".into());
    }
    let budget = budget.ok_or("traffic handoff has no bounded live window")?;
    Ok((
        ModuleStaticNativeTrafficCommand {
            boot: observation.boot.clone(),
            worker_admission_key: observation.worker_admission_key,
            loopback_port: observation.loopback_port,
            decision_key: handoff.decision_key,
            attestation_digest: handoff.attestation_digest,
        },
        budget,
    ))
}

fn worker_handoff_command(
    boot: &ModuleStaticNativeLaunchBootReceipt,
    handoff: rustok_runtime::NativeUpdateWorkerHandoff,
    now_unix_ms: i64,
) -> Result<ModuleStaticNativeWorkerConsumeCommand, String> {
    let admission = handoff.admission;
    if handoff.rollout_id != boot.rollout_id
        || admission.launch_dispatch != boot.dispatch_key
        || admission.process_id != boot.process_id
        || handoff.expires_unix_ms <= now_unix_ms
        || admission.worker_evidence_digest == boot.signed_evidence_digest
        || admission.encode().is_err()
    {
        return Err("worker handoff is stale or differs from the exact paused successor".into());
    }
    Ok(ModuleStaticNativeWorkerConsumeCommand {
        boot: boot.clone(),
        admission_key: admission.admission_key,
        worker_evidence_digest: admission.worker_evidence_digest,
    })
}

/// The business-gated /health route and the diagnostic /health/ready route
/// are deliberately distinct. The latter alone can succeed with traffic off.
/// The owner replies with a clock sample and an expiry, not a duration
/// starting on receipt. Subtract time in flight and a scheduling margin.
fn ingress_deadline(sent: Instant, window: Option<Duration>) -> Result<Instant, String> {
    window
        .and_then(|budget| budget.checked_sub(INGRESS_DEADLINE_MARGIN))
        .and_then(|budget| sent.checked_add(budget))
        .filter(|deadline| *deadline > Instant::now())
        .ok_or_else(|| "successor ingress has no live window".into())
}

fn checked_serving_deadline(
    prior: &ModuleStaticNativeServingLease,
    reply: &ModuleStaticNativeServingLease,
    sent: Instant,
    read_bound: Option<Instant>,
) -> Result<Instant, String> {
    let until = ingress_deadline(sent, reply.remaining_window())?;
    match read_bound {
        Some(bound)
            if reply.generation == prior.generation && reply.expires_at == prior.expires_at =>
        {
            Ok(until.min(bound))
        }
        None if prior.generation.checked_add(1) == Some(reply.generation)
            && reply.expires_at > prior.expires_at =>
        {
            Ok(until)
        }
        _ => Err("successor serving generation or expiry changed without an exact renewal".into()),
    }
}

async fn observe_ingress_http(
    http: &reqwest::Client,
    port: u16,
) -> Result<(String, String, ModuleStaticNativeReadinessStatus), String> {
    let ((serving_code, serving_body), (ready_code, ready_body)) = tokio::try_join!(
        loopback_reply(http, port, "/health"),
        loopback_reply(http, port, "/health/ready"),
    )?;
    let readiness = validate_ingress_http(serving_code, &serving_body, ready_code, &ready_body)?;
    Ok((
        format!("sha256:{}", hex::encode(Sha256::digest(serving_body))),
        format!("sha256:{}", hex::encode(Sha256::digest(ready_body))),
        readiness,
    ))
}

fn validate_ingress_http(
    serving_code: reqwest::StatusCode,
    serving_body: &[u8],
    ready_code: reqwest::StatusCode,
    ready_body: &[u8],
) -> Result<ModuleStaticNativeReadinessStatus, String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Serving {
        status: String,
        app: String,
        version: String,
    }
    if serving_code != reqwest::StatusCode::OK {
        return Err("business traffic is not admitted through successor ingress".into());
    }
    let basic: Serving = serde_json::from_slice(serving_body)
        .map_err(|_| "invalid successor ingress serving response")?;
    if basic.status != "ok" || basic.app != "rustok" || basic.version.trim().is_empty() {
        return Err("successor ingress did not reach the application health route".into());
    }
    match decode_aggregate_readiness(ready_code, ready_body)? {
        NativeServingStatus::Ok => Ok(ModuleStaticNativeReadinessStatus::Ok),
        NativeServingStatus::Degraded => Ok(ModuleStaticNativeReadinessStatus::Degraded),
        NativeServingStatus::Unhealthy => Err("successor is not ready through ingress".into()),
    }
}

fn exact_serving_reply(
    response: SuccessorServingResponse,
    work: &ModuleStaticNativeIngressWorkItem,
    key: Uuid,
) -> Result<ModuleStaticNativeServingLease, String> {
    validate_protocol(response.protocol_revision)?;
    let lease: ModuleStaticNativeServingLease = serde_json::from_slice(&response.lease_json)
        .map_err(|_| "invalid native successor serving lease")?;
    let mut expected = work.clone();
    // This is a clock sample taken when the original bridge was loaded,
    // not a field in the immutable bridge identity.
    expected.issued_at = lease.bridge.issued_at;
    if lease.lease_key != key || lease.bridge != expected || lease.generation == 0 {
        return Err("successor serving lease does not match the exact observed bridge".into());
    }
    Ok(lease)
}

impl NativeReadinessObserver {
    async fn read_serving_for(
        &mut self,
        work: &ModuleStaticNativeIngressWorkItem,
        key: Uuid,
        recovery: bool,
    ) -> Result<ModuleStaticNativeServingLease, String> {
        if key.is_nil() {
            return Err("successor serving offer has no valid lease key".into());
        }
        let request = ReadSuccessorServingRequest {
            protocol_revision: REVISION,
            rollout_id: work.boot.rollout_id.to_string(),
            lease_key: key.to_string(),
        };
        let response = if recovery {
            self.controller.read_recovery_serving(request).await
        } else {
            self.controller.read_successor_serving(request).await
        }
        .map_err(rpc_error)?
        .into_inner();
        exact_serving_reply(response, work, key)
    }

    async fn renew_serving_for(
        &mut self,
        work: &ModuleStaticNativeIngressWorkItem,
        lease: &ModuleStaticNativeServingLease,
        observation: ModuleStaticNativeIngressObservation,
        recovery: bool,
    ) -> Result<ModuleStaticNativeServingLease, String> {
        let request = RenewSuccessorServingRequest {
            protocol_revision: REVISION,
            lease_key: lease.lease_key.to_string(),
            expected_generation: lease.generation,
            observation_json: serde_json::to_vec(&observation)
                .map_err(|_| "could not encode renewed successor ingress evidence")?,
        };
        let response = if recovery {
            self.controller.renew_recovery_serving(request).await
        } else {
            self.controller.renew_successor_serving(request).await
        }
        .map_err(rpc_error)?
        .into_inner();
        exact_serving_reply(response, work, lease.lease_key)
    }

    async fn record_successor_ingress(
        &mut self,
        work: &ModuleStaticNativeIngressWorkItem,
        observation: ModuleStaticNativeIngressObservation,
    ) -> Result<ModuleStaticNativeIngressObservationReceipt, String> {
        self.record_ingress_for(work, observation, false).await
    }

    async fn record_ingress_for(
        &mut self,
        work: &ModuleStaticNativeIngressWorkItem,
        observation: ModuleStaticNativeIngressObservation,
        recovery: bool,
    ) -> Result<ModuleStaticNativeIngressObservationReceipt, String> {
        let checked_at = observation.checked_at;
        let request = RecordSuccessorIngressRequest {
            protocol_revision: REVISION,
            observation_json: serde_json::to_vec(&observation)
                .map_err(|_| "could not encode native ingress evidence")?,
        };
        let response = if recovery {
            self.controller.record_recovery_ingress(request).await
        } else {
            self.controller.record_successor_ingress(request).await
        }
        .map_err(rpc_error)?
        .into_inner();
        validate_protocol(response.protocol_revision)?;
        let receipt: ModuleStaticNativeIngressObservationReceipt =
            serde_json::from_slice(&response.receipt_json)
                .map_err(|_| "invalid successor ingress observation receipt")?;
        if receipt.rollout_id != work.boot.rollout_id
            || receipt.publication_key != work.publication_key
            || receipt.dispatch_key != work.dispatch_key
            || receipt.valid_until != work.expires_at
            || receipt.recorded_at < checked_at
            || receipt.recorded_at >= work.expires_at
            || !valid_digest(&receipt.evidence_digest)
        {
            return Err("successor ingress receipt does not match the observed bridge".into());
        }
        Ok(receipt)
    }

    async fn claim_successor_ingress(
        &mut self,
        rollout: Uuid,
        publication: Uuid,
        dispatch: Uuid,
    ) -> Result<Option<ModuleStaticNativeIngressWorkItem>, String> {
        self.claim_ingress_for(rollout, publication, dispatch, false)
            .await
    }

    async fn claim_ingress_for(
        &mut self,
        rollout: Uuid,
        publication: Uuid,
        dispatch: Uuid,
        recovery: bool,
    ) -> Result<Option<ModuleStaticNativeIngressWorkItem>, String> {
        let request = ClaimSuccessorIngressRequest {
            protocol_revision: REVISION,
            rollout_id: rollout.to_string(),
            publication_key: publication.to_string(),
            dispatch_key: dispatch.to_string(),
        };
        let response = timeout(RPC_TIMEOUT, async {
            if recovery {
                self.controller.claim_recovery_ingress(request).await
            } else {
                self.controller.claim_successor_ingress(request).await
            }
        })
        .await
        .map_err(|_| "native ingress claim timed out")?
        .map_err(rpc_error)?
        .into_inner();
        validate_protocol(response.protocol_revision)?;
        match response.result {
            Some(claim_successor_ingress_response::Result::NoAssignment(_)) => Ok(None),
            Some(claim_successor_ingress_response::Result::WorkItemJson(bytes)) => {
                let item: ModuleStaticNativeIngressWorkItem =
                    serde_json::from_slice(&bytes).map_err(|_| "invalid native ingress work")?;
                if item.boot.rollout_id != rollout
                    || item.publication_key != publication
                    || item.dispatch_key != dispatch
                {
                    return Err("native ingress work did not match the request".into());
                }
                Ok(Some(item))
            }
            None => Err("native ingress claim omitted its result".into()),
        }
    }

    /// Start the verified successor in its dedicated paused host mode.
    /// A failed or unacknowledged start quarantines the existing fence;
    /// it is never a reason to launch again.
    pub async fn start_managed_successor(
        &mut self,
        mut grant: NativeSuccessorLaunch,
        layout: &InstanceLayout,
        config: NativeSuccessorBootConfig<'_>,
        hold_deadline: Instant,
    ) -> Result<ManagedSuccessorBoot, String> {
        config.validate_settings()?;
        if hold_deadline <= Instant::now() || hold_deadline > Instant::now() + SUCCESSOR_HOLD_LIMIT
        {
            return Err("managed successor requires a bounded local hold deadline".into());
        }
        if !std::fs::symlink_metadata(config.signed_evidence_file)
            .is_ok_and(|meta| meta.is_file() && meta.len() <= 64 * 1024)
        {
            return Err("managed successor boot requires bounded signed launch evidence".into());
        }
        let mut fence = FirstInstallFence::acquire(&layout.run())?;
        let snapshot = grant.verify_staged_image(layout).await?;
        self.revalidate_successor_launch(&mut grant).await?;
        if !grant.is_live() || Instant::now() >= hold_deadline {
            return Err("successor dispatch or local hold expired before process creation".into());
        }
        let work = &grant.work;
        let mut command = crate::native_process::command(&snapshot)
            .map_err(|_| "could not initialize the managed successor command")?;
        command
            .arg(if grant.recovery {
                MANAGED_CORE_RECOVERY_COMMAND
            } else {
                MANAGED_CORE_UPDATE_COMMAND
            })
            .env(
                MANAGED_CORE_UPDATE_LAUNCH_FILE_ENV,
                config.signed_evidence_file,
            )
            .env(MANAGED_CORE_UPDATE_SIGNER_ENV, config.supervisor_public_key)
            .env(
                MANAGED_CORE_UPDATE_OPS_ENV,
                config.operations_release_id.to_string(),
            )
            .env(
                MANAGED_CORE_UPDATE_ROLLOUT_ENV,
                work.candidate.rollout_id.to_string(),
            )
            .env(
                MANAGED_CORE_UPDATE_DISPATCH_ENV,
                work.dispatch_key.to_string(),
            )
            .env(
                MANAGED_CORE_UPDATE_EVIDENCE_ENV,
                &work.signed_evidence_digest,
            )
            .env("RUSTOK_INSTANCE_ROOT", layout.root())
            .env("RUSTOK_ARTIFACT_NODE_ID", self.node_id.to_string())
            .envs(config.runtime_environment)
            .env("DATABASE_AUTO_MIGRATE", "false")
            .env("RUSTOK_BINDING", "127.0.0.1")
            .env("RUSTOK_PORT", config.loopback_port.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = fence.spawn(&mut command).await.map_err(|error| {
            format!("managed successor launch failed; local fence retained: {error}")
        })?;
        let control = match child
            .take_stdin()
            .ok_or_else(|| "managed successor has no private control pipe".to_string())
            .and_then(|writer| {
                ControlPipe::start_owned(
                    writer,
                    grant.deadline.min(hold_deadline),
                    child.stop_handle(),
                )
            }) {
            Ok(control) => control,
            Err(error) => {
                return Err(
                    crate::native_process::terminate_after_failure(&mut child, error).await,
                );
            }
        };
        let boot = async {
            let id = child
                .id()
                .ok_or("managed successor process has no live handle")?;
            let stdout = child
                .take_stdout()
                .ok_or("managed successor boot acknowledgement pipe is missing")?;
            let mut reader = BufReader::new(stdout);
            let mut reply = Vec::new();
            timeout_at(
                grant.deadline.min(hold_deadline),
                (&mut reader).take(4097).read_until(b'\n', &mut reply),
            )
            .await
            .map_err(|_| "managed successor did not confirm boot within its dispatch")?
            .map_err(|_| "could not read managed successor boot acknowledgement")?;
            if reply.len() > 4096
                || reply.last() != Some(&b'\n')
                || !grant.is_live()
                || control.live_deadline().is_err()
            {
                return Err("managed successor did not confirm a bounded live boot".into());
            }
            let receipt: ModuleStaticNativeLaunchBootReceipt = serde_json::from_slice(&reply)
                .map_err(|_| "managed successor returned an invalid boot receipt")?;
            if receipt.rollout_id != work.candidate.rollout_id
                || receipt.dispatch_key != work.dispatch_key
                || receipt.node_id != self.node_id.to_string()
                || receipt.signed_evidence_digest != work.signed_evidence_digest
                || receipt.artifact_digest != work.candidate_artifact_digest
                || receipt.process_id != id
                || !child
                    .is_running()
                    .map_err(|_| "could not check managed successor handle")?
            {
                return Err(
                    "managed successor boot receipt does not match its exact live process".into(),
                );
            }
            Ok::<_, String>((receipt, reader))
        }
        .await;
        let (receipt, reader) = match boot {
            Ok(boot) => boot,
            Err(error) => {
                control.withdraw();
                return Err(
                    crate::native_process::terminate_after_failure(&mut child, error).await,
                );
            }
        };
        // Only the exact live boot receipt transfers the launch window
        // to the original bounded local hold, never to a new owner grant.
        if let Err(error) = control.replace_live_deadline(hold_deadline) {
            control.withdraw();
            return Err(crate::native_process::terminate_after_failure(&mut child, error).await);
        }
        Ok(ManagedSuccessorBoot {
            control,
            child,
            snapshot,
            fence,
            receipt,
            output: reader,
            recovery: grant.recovery,
            admission_attempted: false,
            admitted_worker_key: None,
            traffic_attempted: false,
            admitted_traffic_key: None,
            ingress_attempted: false,
            ingress_cleanup_uncertain: false,
            serving_attempted: false,
            loopback_port: config.loopback_port,
            http: self.http.clone(),
        })
    }

    /// Obtain an exact launch-only dispatch using this node's execution
    /// credential. The trusted supervisor must retain the same key across RPC
    /// retries. Absence of work or a stop receipt alone does not permit launch.
    pub async fn claim_successor_launch(
        &mut self,
        predecessor: &ModuleStaticNativePredecessorDrainReceipt,
        signed_evidence_digest: &str,
        dispatch_key: Uuid,
    ) -> Result<Option<NativeSuccessorLaunch>, String> {
        self.claim_launch_for(predecessor, signed_evidence_digest, dispatch_key, false)
            .await
    }

    pub async fn claim_recovery_launch(
        &mut self,
        predecessor: &ModuleStaticNativePredecessorDrainReceipt,
        signed_evidence_digest: &str,
        dispatch_key: Uuid,
    ) -> Result<Option<NativeSuccessorLaunch>, String> {
        self.claim_launch_for(predecessor, signed_evidence_digest, dispatch_key, true)
            .await
    }

    async fn claim_launch_for(
        &mut self,
        predecessor: &ModuleStaticNativePredecessorDrainReceipt,
        signed_evidence_digest: &str,
        dispatch_key: Uuid,
        recovery: bool,
    ) -> Result<Option<NativeSuccessorLaunch>, String> {
        if predecessor.rollout_id.is_nil()
            || predecessor.predecessor_rollout_id.is_nil()
            || predecessor.idempotency_key.is_nil()
            || predecessor.node_id != self.node_id.to_string()
            || dispatch_key.is_nil()
            || !valid_digest(signed_evidence_digest)
            || !valid_digest(&predecessor.evidence_digest)
        {
            return Err(
                "successor launch requires exact local stop and signed evidence identities".into(),
            );
        }
        let sent = Instant::now();
        let request = ClaimSuccessorLaunchRequest {
            protocol_revision: REVISION,
            rollout_id: predecessor.rollout_id.to_string(),
            signed_evidence_digest: signed_evidence_digest.to_owned(),
            dispatch_key: dispatch_key.to_string(),
        };
        let response = timeout_at(sent + RPC_TIMEOUT, async {
            if recovery {
                self.controller.claim_recovery_launch(request).await
            } else {
                self.controller.claim_successor_launch(request).await
            }
        })
        .await
        .map_err(|_| "native successor launch claim timed out")?
        .map_err(rpc_error)?
        .into_inner();
        validate_protocol(response.protocol_revision)?;
        let work = match response.result {
            Some(claim_successor_launch_response::Result::WorkItemJson(bytes)) => {
                serde_json::from_slice::<ModuleStaticNativeLaunchWorkItem>(&bytes)
                    .map_err(|_| "invalid native successor launch work")?
            }
            Some(claim_successor_launch_response::Result::NoAssignment(_)) => return Ok(None),
            None => return Err("native successor claim omitted its result".into()),
        };
        validate_successor_work(&work, predecessor, signed_evidence_digest, dispatch_key)?;
        let deadline = successor_deadline(&work, sent, Instant::now())
            .ok_or("native successor dispatch has no usable time remaining")?;
        Ok(Some(NativeSuccessorLaunch {
            work,
            deadline,
            recovery,
        }))
    }

    /// Revalidate only the originally dispatched work after local rehashing
    /// and before process startup. Neither replay nor network delay may
    /// extend the original local deadline.
    pub async fn revalidate_successor_launch(
        &mut self,
        grant: &mut NativeSuccessorLaunch,
    ) -> Result<(), String> {
        if !grant.is_live() {
            return Err("native successor dispatch expired".into());
        }
        let replacement = self
            .claim_launch_for(
                &grant.work.drain_receipt,
                &grant.work.signed_evidence_digest,
                grant.work.dispatch_key,
                grant.recovery,
            )
            .await?
            .ok_or("owner no longer authorizes the native successor dispatch")?;
        let mut original = grant.work.clone();
        original.issued_at = replacement.work.issued_at;
        if replacement.work != original {
            return Err("native successor dispatch changed during revalidation".into());
        }
        grant.deadline = grant.deadline.min(replacement.deadline);
        if !grant.is_live() {
            return Err("native successor dispatch expired during revalidation".into());
        }
        Ok(())
    }
}

fn validate_successor_environment(environment: &BTreeMap<String, String>) -> Result<(), String> {
    const AUTHORITY: [&str; 3] = [
        "RUSTOK_JWT_AUTHORITY_DATABASE_URL",
        "RUSTOK_JWT_AUTHORITY_ID",
        "RUSTOK_JWT_WITNESS_DATABASE_URL",
    ];
    let authority_configured = AUTHORITY
        .iter()
        .filter(|name| {
            environment
                .get(**name)
                .is_some_and(|value| !value.trim().is_empty())
        })
        .count();
    if AUTHORITY.iter().any(|name| environment.contains_key(*name))
        && authority_configured != AUTHORITY.len()
    {
        return Err("successor JWT authority and witness settings must be complete".into());
    }
    let mut shared = environment.clone();
    let manifest = shared.remove("RUSTOK_MODULES_MANIFEST").filter(|path| {
        Path::new(path).is_absolute()
            && std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
    });
    if manifest.is_none() {
        return Err("managed successor requires its explicit absolute module manifest".into());
    }
    for name in AUTHORITY.into_iter().chain(["RUSTOK_HTTPS"]) {
        shared.remove(name);
    }
    super::super::candidate::validate_managed_environment(&shared)
}

fn valid_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn successor_deadline(
    work: &ModuleStaticNativeLaunchWorkItem,
    sent: Instant,
    received: Instant,
) -> Option<Instant> {
    // Subtract all time spent in flight and a conservative local margin.
    work.remaining_window()
        .and_then(|window| window.checked_sub(Duration::from_millis(500)))
        .and_then(|window| sent.checked_add(window))
        .filter(|deadline| *deadline > received)
}

fn validate_successor_work(
    work: &ModuleStaticNativeLaunchWorkItem,
    predecessor: &ModuleStaticNativePredecessorDrainReceipt,
    signed_evidence_digest: &str,
    dispatch_key: Uuid,
) -> Result<(), String> {
    if work.dispatch_key != dispatch_key
        || work.signed_evidence_digest != signed_evidence_digest
        || &work.drain_receipt != predecessor
        || work.candidate.rollout_id != predecessor.rollout_id
        || work.candidate.predecessor_rollout_id != Some(predecessor.predecessor_rollout_id)
        || work.candidate.rollout_id == predecessor.predecessor_rollout_id
        || work.candidate.rollout_revision <= 1
        || work.candidate.distribution_release_id.is_nil()
        || work.candidate.executor_mode != ModuleStaticDistributionExecutorMode::StaticNative
        || work.candidate.status != ModuleStaticDistributionRolloutStatus::Preparing
        || !valid_digest(&work.candidate.bundle_root_digest)
        || !valid_digest(&work.launch_plan_digest)
        || !valid_digest(&work.candidate_artifact_digest)
    {
        return Err(
            "native successor dispatch differs from the expected stop or signed evidence".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn loopback_handoff_accepts_only_the_exact_fresh_observation() {
        let digest = |c: &str| format!("sha256:{}", c.repeat(64));
        let now = chrono::Utc::now();
        let observation = ModuleStaticNativeReadinessObservation {
            boot: ModuleStaticNativeLaunchBootReceipt {
                rollout_id: Uuid::new_v4(),
                node_id: Uuid::new_v4().to_string(),
                dispatch_key: Uuid::new_v4(),
                signed_evidence_digest: digest("a"),
                artifact_digest: digest("b"),
                process_id: 41,
            },
            worker_admission_key: Uuid::new_v4(),
            loopback_port: 5100,
            checked_at: now,
            status: ModuleStaticNativeReadinessStatus::Ok,
            response_digest: digest("c"),
        };
        let handoff = ModuleStaticNativeTrafficHandoff {
            observation: observation.clone(),
            decision_key: Uuid::new_v4(),
            attestation_digest: digest("d"),
            expires_at: now + chrono::Duration::seconds(8),
        };
        let (command, budget) =
            traffic_handoff_command(&observation, handoff.clone(), now).unwrap();
        assert_eq!(budget, Duration::from_secs(8));
        assert_eq!(command.boot, observation.boot);
        assert_eq!(
            command.worker_admission_key,
            observation.worker_admission_key
        );
        let mut mismatch = handoff.clone();
        mismatch.observation.boot.process_id += 1;
        assert!(traffic_handoff_command(&observation, mismatch, now).is_err());
        let mut mismatch = handoff.clone();
        mismatch.observation.response_digest = digest("e");
        assert!(traffic_handoff_command(&observation, mismatch, now).is_err());
        let mut long = handoff.clone();
        long.expires_at += chrono::Duration::seconds(3);
        assert!(traffic_handoff_command(&observation, long, now).is_err());
        assert!(
            traffic_handoff_command(&observation, handoff.clone(), handoff.expires_at).is_err()
        );
    }

    #[test]
    fn diagnostic_success_alone_does_not_prove_ingress() {
        use reqwest::StatusCode;
        let good = br#"{"status":"ok","app":"rustok","version":"0.1.0"}"#;
        let ready = br#"{"status":"ok","checks":[],"modules":[],"degraded_reasons":[]}"#;
        let degraded = br#"{"status":"degraded","checks":[],"modules":[],"degraded_reasons":[]}"#;
        let unhealthy = br#"{"status":"unhealthy","checks":[],"modules":[],"degraded_reasons":[]}"#;
        assert!(
            validate_ingress_http(StatusCode::SERVICE_UNAVAILABLE, b"", StatusCode::OK, ready)
                .is_err()
        );
        assert!(validate_ingress_http(StatusCode::OK, ready, StatusCode::OK, ready).is_err());
        assert!(
            validate_ingress_http(
                StatusCode::OK,
                good,
                StatusCode::SERVICE_UNAVAILABLE,
                unhealthy
            )
            .is_err()
        );
        assert_eq!(
            validate_ingress_http(StatusCode::OK, good, StatusCode::OK, ready).unwrap(),
            ModuleStaticNativeReadinessStatus::Ok
        );
        assert_eq!(
            validate_ingress_http(StatusCode::OK, good, StatusCode::OK, degraded).unwrap(),
            ModuleStaticNativeReadinessStatus::Degraded
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn http_probe_proves_business_route_through_owned_bridge() {
        use crate::native_readiness::{ListeningSocket, platform};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        use tokio::{net::TcpListener, task::JoinSet};
        const BASIC: &str = r#"{"status":"ok","app":"rustok","version":"test"}"#;
        const READY: &str = r#"{"status":"ok","checks":[],"modules":[],"degraded_reasons":[]}"#;

        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = target.local_addr().unwrap().port();
        let executable = std::env::current_exe().unwrap().canonicalize().unwrap();
        let pid = std::process::id();
        let identity = platform::listener_identity(pid, &executable, backend).unwrap();
        let gate = Arc::new(AtomicBool::new(false));
        let service = tokio::spawn({
            let gate = gate.clone();
            async move {
                let mut tasks = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = tasks.join_next(), if !tasks.is_empty() => {}
                        accepted = target.accept() => {
                            let (socket, _) = accepted.unwrap();
                            let gate = gate.clone();
                            tasks.spawn(async move {
                                let mut socket = BufReader::new(socket);
                                let mut line = String::new();
                                socket.read_line(&mut line).await.unwrap();
                                let (code, payload) = if line.starts_with("GET /health/ready ") {
                                    ("200 OK", READY)
                                } else if line.starts_with("GET /health ") && gate.load(Ordering::Acquire) {
                                    ("200 OK", BASIC)
                                } else { ("503 Service Unavailable", "") };
                                while line != "\r\n" && !line.is_empty() {
                                    line.clear();
                                    socket.read_line(&mut line).await.unwrap();
                                }
                                socket.get_mut().write_all(format!(
                                    "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}", payload.len()
                                ).as_bytes()).await.unwrap();
                            });
                        }
                    }
                }
            }
        });
        let ingress = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = ingress.local_addr().unwrap().port();
        let mut bridge = LocalIngress::start(
            ingress,
            ListeningSocket { pid, identity },
            executable,
            backend,
            Instant::now() + Duration::from_secs(5),
        );
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        assert!(observe_ingress_http(&http, port).await.is_err());
        gate.store(true, Ordering::Release);
        let (serving, ready, status) = observe_ingress_http(&http, port).await.unwrap();
        assert_eq!(status, ModuleStaticNativeReadinessStatus::Ok);
        assert_eq!(
            serving,
            format!("sha256:{}", hex::encode(Sha256::digest(BASIC)))
        );
        assert_eq!(
            ready,
            format!("sha256:{}", hex::encode(Sha256::digest(READY)))
        );
        bridge.close().await.unwrap();
        service.abort();
    }

    fn fixture() -> ModuleStaticNativeLaunchWorkItem {
        let node = Uuid::new_v4();
        let mut work = crate::native_preparer::test_work(node, b"replacement image");
        let previous = Uuid::new_v4();
        work.rollout.predecessor_rollout_id = Some(previous);
        work.rollout.rollout_revision = 2;
        let now = chrono::Utc::now();
        ModuleStaticNativeLaunchWorkItem {
            dispatch_key: Uuid::new_v4(),
            candidate_artifact_digest: work.assignment.candidate_artifact_digest,
            launch_plan_digest: format!("sha256:{}", "a".repeat(64)),
            signed_evidence_digest: format!("sha256:{}", "b".repeat(64)),
            drain_receipt: ModuleStaticNativePredecessorDrainReceipt {
                rollout_id: work.rollout.rollout_id,
                predecessor_rollout_id: previous,
                node_id: node.to_string(),
                idempotency_key: Uuid::new_v4(),
                evidence_digest: format!("sha256:{}", "c".repeat(64)),
            },
            candidate: work.rollout,
            issued_at: now,
            expires_at: now + chrono::Duration::seconds(15),
        }
    }

    #[test]
    fn successor_offer_binds_own_stop_signed_digest_and_monotonic_deadline() {
        let mut work = fixture();
        let old_exit = work.drain_receipt.clone();
        let signed_evidence = work.signed_evidence_digest.clone();
        assert!(
            validate_successor_work(&work, &old_exit, &signed_evidence, work.dispatch_key).is_ok()
        );
        assert!(
            validate_successor_work(&work, &old_exit, "other-proof", work.dispatch_key).is_err()
        );
        assert!(
            validate_successor_work(&work, &old_exit, &signed_evidence, Uuid::new_v4()).is_err()
        );
        let sent = Instant::now();
        assert!(successor_deadline(&work, sent, sent + Duration::from_secs(1)).is_some());
        assert!(successor_deadline(&work, sent, sent + Duration::from_secs(15)).is_none());
        work.expires_at += chrono::Duration::seconds(1);
        assert!(successor_deadline(&work, sent, sent).is_none());
        work.candidate.predecessor_rollout_id = None;
        assert!(
            validate_successor_work(&work, &old_exit, &signed_evidence, work.dispatch_key).is_err()
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn successor_offer_rehashes_the_exact_candidate_without_starting_it() {
        let work = fixture();
        let request = RoleMaterializationRequest {
            operation_id: work.candidate.rollout_id,
            role: "monolith".into(),
            bundle_digest: work.candidate.bundle_root_digest.clone(),
            artifact_digest: work.candidate_artifact_digest.clone(),
        };
        let root = std::env::temp_dir().join(format!("rustok-launch-image-{}", Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let layout = InstanceLayout::resolve(
            rustok_runtime::InstancePlacement::new(root.join("instance").display().to_string()),
            &root,
        )
        .unwrap();
        rustok_runtime::prepare_instance_layout(&layout).unwrap();
        let cache = layout
            .deployment_cache_entry(&request.artifact_digest)
            .unwrap();
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(cache, b"replacement image").unwrap();
        rustok_runtime::materialize_role(&layout, request).unwrap();
        let mut dispatch = NativeSuccessorLaunch {
            work,
            recovery: false,
            deadline: Instant::now() + Duration::from_secs(10),
        };
        let image = dispatch.verify_staged_image(&layout).await.unwrap();
        assert_eq!(
            image.artifact_digest(),
            dispatch.work.candidate_artifact_digest
        );
        drop(image);
        dispatch.work.candidate.rollout_id = Uuid::new_v4();
        assert!(dispatch.verify_staged_image(&layout).await.is_err());
        dispatch.deadline = Instant::now();
        assert!(dispatch.verify_staged_image(&layout).await.is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod serving_tests;
