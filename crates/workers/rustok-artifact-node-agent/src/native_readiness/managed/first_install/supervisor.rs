//! Independently owned first-install ingress for single-host loopback installs.

use super::super::NativePlannedDrain;
use super::super::ingress::LocalIngress;
use super::*;
use crate::native_readiness::serving_report;
use rustok_modules::ModuleStaticNativePredecessorDrainReceipt;
#[cfg(test)]
use std::path::PathBuf;
use std::{future::Future, net::Ipv4Addr};
use tokio::{net::TcpListener, time::timeout_at};
#[cfg(test)]
use tokio::{net::TcpStream, time::timeout};
const HEALTH_INTERVAL: Duration = Duration::from_secs(2);

/// Exact clean exit of the supervised predecessor. Keep the OS evidence
/// separate from controller connectivity: lease loss during a handoff must
/// not erase a successfully observed drain.
#[must_use]
pub struct ManagedFirstInstallTermination {
    pub exit: ManagedNativeExit,
    pub supervision_error: Option<String>,
    pub owner_report_error: Option<String>,
    pub local_fence_error: Option<String>,
    /// A confirmed planned stop has a durable owner receipt. If publication
    /// was not acknowledged, keep the same plan for an exact retry.
    pub planned_drain: Option<PlannedDrainOutcome>,
}

/// Result of publishing a clean planned exit, not of activating a successor.
pub enum PlannedDrainOutcome {
    Recorded(ModuleStaticNativePredecessorDrainReceipt),
    Unacknowledged {
        plan: Box<NativePlannedDrain>,
        error: String,
    },
}

impl ManagedFirstInstallTermination {
    pub fn into_service_result(self) -> Result<(), String> {
        let drain_error = match self.planned_drain {
            Some(PlannedDrainOutcome::Unacknowledged { error, .. }) => Some(error),
            _ => None,
        };
        match self
            .supervision_error
            .or(self.owner_report_error)
            .or(drain_error)
            .or(self.local_fence_error)
        {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl ManagedFirstInstall {
    /// Run the serving process independently of the installer for an explicit
    /// single-host loopback deployment. The supplied listener must be newly
    /// bound and remain exclusively owned by this supervisor. The planned
    /// input is separate from shutdown and is only for a trusted maintenance
    /// caller that already owns the exact owner-authorized cutover.
    pub async fn supervise_local_ingress(
        mut self,
        observer: &mut NativeReadinessObserver,
        listener: TcpListener,
        shutdown: impl Future<Output = ()>,
        planned: impl Future<Output = NativePlannedDrain>,
    ) -> Result<ManagedFirstInstallTermination, String> {
        let result = self
            .supervise_ingress(observer, listener, shutdown, planned)
            .await;
        match result {
            Err(error) if self.child.id().is_some() => Err(self.cleanup_after_failure(error).await),
            result => result,
        }
    }

    async fn supervise_ingress(
        &mut self,
        observer: &mut NativeReadinessObserver,
        listener: TcpListener,
        shutdown: impl Future<Output = ()>,
        planned: impl Future<Output = NativePlannedDrain>,
    ) -> Result<ManagedFirstInstallTermination, String> {
        tokio::pin!(shutdown, planned);
        let address = listener
            .local_addr()
            .map_err(|_| "local Core ingress has no bound address")?;
        if address.ip() != Ipv4Addr::LOCALHOST || address.port() == self.port {
            return Err("local first install requires distinct IPv4 loopback ingress".into());
        }
        let port = address.port();
        let (work, mut lease) = self.claim_healthy_lease(observer).await?;
        let mut ingress = LocalIngress::start(
            listener,
            self.listener,
            self.snapshot.executable().to_owned(),
            self.port,
            lease.live_deadline()?,
        );
        let observation = self.work_observation(&work, NativeServingStatus::Ok);
        let observed = lease
            .watch_with_deadline(
                &mut observer.controller,
                async {
                    if loopback_reply(&observer.http, port, "/health").await?.0
                        != reqwest::StatusCode::SERVICE_UNAVAILABLE
                    {
                        return Err("local Core ingress responded before admission".into());
                    }
                    if ingress.is_finished() {
                        return Err("local Core ingress expired before traffic admission".into());
                    }
                    self.control
                        .send_byte(rustok_runtime::MANAGED_CORE_ADMIT_TRAFFIC)
                        .await?;
                    let deadline = Instant::now() + Duration::from_secs(5);
                    loop {
                        if loopback_reply(&observer.http, port, "/health").await?.0
                            == reqwest::StatusCode::OK
                        {
                            break;
                        }
                        if Instant::now() >= deadline {
                            return Err("local Core did not admit application traffic".into());
                        }
                        sleep(Duration::from_millis(50)).await;
                    }
                    if probe(&observer.http, port).await? != NativeServingStatus::Ok
                        || exact_owned_listener(&mut self.child, &self.snapshot, self.port).await?
                            != self.listener
                    {
                        return Err("local Core did not prove ready through its ingress".into());
                    }
                    Ok::<_, String>(observation)
                },
                |deadline| publish_local_deadline(&ingress, &self.control, deadline),
            )
            .await??;
        lease.renew(&mut observer.controller).await?;
        publish_local_deadline(&ingress, &self.control, lease.live_deadline()?)?;
        let report = serving_report(
            &work,
            observed,
            ModuleReconciliationPhase::Active,
            Some(port),
        )?;
        let receipt = observer
            .submit_serving_report(&work, &lease, report)
            .await?;

        // Reporting Active consumes the Healthy claim. The entire new
        // claim/heartbeat handoff must finish inside the original local
        // window. A new owner claim cannot resurrect a closed ingress.
        let handoff_deadline = lease.live_deadline()?;
        let (active, mut lease) = timeout_at(handoff_deadline, async {
            let active = observer.claim_managed_assignment().await?;
            validate_active_handoff(&work, &active, receipt.observation_revision)?;
            let mut active_lease = NativeAssignmentLease::new(&active);
            active_lease.renew(&mut observer.controller).await?;
            Ok::<_, String>((active, active_lease))
        })
        .await
        .map_err(|_| "local Core Active claim handoff exceeded the Healthy lease")??;
        if Instant::now() >= handoff_deadline {
            return Err("local Core Active claim handoff exceeded the Healthy lease".into());
        }
        publish_local_deadline(&ingress, &self.control, lease.live_deadline()?)?;
        let mut accept_plan = true;
        let running = loop {
            let result = lease.watch_with_deadline(&mut observer.controller, async {
                loop {
                    let handoff = tokio::select! {
                        biased;
                        _ = &mut shutdown => return Ok::<_, String>(None),
                        plan = &mut planned, if accept_plan => {
                            accept_plan = false;
                            match plan.validate_against(&active) {
                                Ok(()) => Some(plan),
                                Err(error) => {
                                    tracing::warn!(%error, "ignored mismatched native drain plan");
                                    None
                                }
                            }
                        }
                        _ = sleep(HEALTH_INTERVAL) => None,
                    };
                    if ingress.is_finished()
                        || exact_owned_listener(&mut self.child, &self.snapshot, self.port).await?
                            != self.listener
                        || probe(&observer.http, port).await? != NativeServingStatus::Ok
                    {
                        return Err("managed Core failed its retained ingress readiness".into());
                    }
                    if let Some(mut plan) = handoff {
                        // Recheck after the local probe, not while waiting
                        // for one. An unrefreshable dispatch is not a health
                        // failure. Keep serving under the incumbent lease.
                        match plan.revalidate().await {
                            Ok(()) => return Ok(Some(plan)),
                            Err(error) => tracing::warn!(%error, "native drain dispatch lost its authority; retaining ingress"),
                        }
                    }
                }
            }, |deadline| publish_local_deadline(&ingress, &self.control, deadline))
            .await
            .and_then(|result| result);
            if matches!(&result, Ok(Some(plan)) if !plan.is_live()) {
                tracing::warn!("native drain dispatch expired before withdrawing ingress");
                continue;
            }
            break result;
        };

        // Loss of authority or health is not an authorized planned stop.
        // Withdraw the worker writer now, even if joining ingress stalls.
        if running.is_err() {
            self.control.withdraw();
        }
        ingress.close().await?;
        let running = match running {
            Ok(Some(plan)) if !plan.is_live() => {
                self.control.withdraw();
                Err("native drain authorization expired while withdrawing ingress".into())
            }
            running => running,
        };
        let stop_deadline = match &running {
            Ok(Some(plan)) => Some(plan.stop_deadline()),
            _ => None,
        };
        let drained = self.confirm_child_exit(stop_deadline).await;
        let supervision_error = match running {
            Ok(Some(mut plan)) if drained.is_ok() => {
                let exit = drained?;
                let planned_drain = match plan.record_exit(&exit).await {
                    Ok(receipt) => PlannedDrainOutcome::Recorded(receipt),
                    Err(error) => PlannedDrainOutcome::Unacknowledged {
                        plan: Box::new(plan),
                        error,
                    },
                };
                // Do not release the local fence on an uncertain write.
                // A later exact replay can clarify the journal, but a
                // quarantined fence still requires explicit reconciliation.
                let local_fence_error =
                    if matches!(&planned_drain, PlannedDrainOutcome::Recorded(_)) {
                        self.fence.release().err()
                    } else {
                        None
                    };
                return Ok(ManagedFirstInstallTermination {
                    exit,
                    supervision_error: None,
                    owner_report_error: None,
                    local_fence_error,
                    planned_drain: Some(planned_drain),
                });
            }
            Ok(_) => None,
            Err(error) => Some(error),
        };
        // No live ingress remains. Only the still-fenced owner claim may
        // record that the previously active service has stopped. This report
        // can be rejected because a new desired rollout revoked the lease.
        // Keep the tracked clean exit for the separately authorized drainer.
        let mut owner_report_error = None;
        if drained.is_ok() || self.child.id().is_none() {
            let observation = self.work_observation(&active, NativeServingStatus::Unhealthy);
            let report = serving_report(
                &active,
                observation,
                ModuleReconciliationPhase::Failed,
                None,
            );
            owner_report_error = match report {
                Ok(report) => observer
                    .submit_serving_report(&active, &lease, report)
                    .await
                    .err(),
                Err(error) => Some(error),
            };
            if let Some(error) = &owner_report_error {
                tracing::warn!(%error, "local Core stopped; owner state requires reconciliation");
            }
        }
        let exit = drained?;
        Ok(ManagedFirstInstallTermination {
            exit,
            supervision_error,
            owner_report_error,
            local_fence_error: self.fence.release().err(),
            planned_drain: None,
        })
    }

    fn work_observation(
        &self,
        work: &ModuleStaticDistributionAssignmentWorkItem,
        status: NativeServingStatus,
    ) -> NativeServingObservation {
        NativeServingObservation {
            claim_id: work.claim_id,
            rollout_id: work.rollout.rollout_id,
            node_id: self.observation.node_id,
            expected_observation_revision: work.expected_observation_revision,
            artifact_digest: self.snapshot.artifact_digest().to_owned(),
            status,
        }
    }
}

fn publish_local_deadline(
    ingress: &LocalIngress,
    control: &ControlPipe,
    deadline: Instant,
) -> Result<(), String> {
    if let Err(error) = ingress.replace_live_deadline(deadline) {
        control.withdraw();
        return Err(error);
    }
    control.replace_live_deadline(deadline)
}

/// The new Active claim changes only observation state/claim identity, not
/// the immutable serving deployment or its assigned node/role.
fn validate_active_handoff(
    healthy: &ModuleStaticDistributionAssignmentWorkItem,
    active: &ModuleStaticDistributionAssignmentWorkItem,
    observation_revision: u64,
) -> Result<(), String> {
    let mut expected = healthy.rollout.clone();
    expected.status = ModuleStaticDistributionRolloutStatus::Converged;
    if active.rollout != expected
        || active.assignment.node_id != healthy.assignment.node_id
        || active.assignment.role != healthy.assignment.role
        || active.assignment.ordinal != healthy.assignment.ordinal
        || active.assignment.candidate_artifact_digest
            != healthy.assignment.candidate_artifact_digest
        || active.assignment.predecessor_artifact_digest
            != healthy.assignment.predecessor_artifact_digest
        || active.assignment.phase != ModuleReconciliationPhase::Active
        || active.assignment.observation_revision != observation_revision
        || active.expected_observation_revision != observation_revision
        || active.claim_id.is_nil()
        || active.claim_id == healthy.claim_id
        || active.assignment.active_claim_id != Some(active.claim_id)
        || active.assignment.claim_expires_at != Some(active.lease_expires_at)
        || active.assignment.claimed_by_agent != healthy.assignment.claimed_by_agent
        || active
            .assignment
            .claimed_by_agent
            .as_ref()
            .is_none_or(String::is_empty)
        || healthy.expected_observation_revision.checked_add(1) != Some(observation_revision)
    {
        return Err("local Core could not retain its exact owner assignment".into());
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn active_ingress_handoff_requires_the_exact_next_claim_and_deployment() {
    let mut healthy = crate::native_preparer::test_work(Uuid::new_v4(), b"core");
    healthy.rollout.status = ModuleStaticDistributionRolloutStatus::Activating;
    healthy.assignment.phase = ModuleReconciliationPhase::Healthy;
    healthy.expected_observation_revision = 2;
    healthy.assignment.observation_revision = 2;
    let mut active = healthy.clone();
    active.claim_id = Uuid::new_v4();
    active.assignment.active_claim_id = Some(active.claim_id);
    active.rollout.status = ModuleStaticDistributionRolloutStatus::Converged;
    active.assignment.phase = ModuleReconciliationPhase::Active;
    active.assignment.observation_revision = 3;
    active.expected_observation_revision = 3;
    validate_active_handoff(&healthy, &active, 3).unwrap();
    let mut invalid = active.clone();
    invalid.rollout.bundle_root_digest = "other".into();
    assert!(validate_active_handoff(&healthy, &invalid, 3).is_err());
    invalid = active.clone();
    invalid.rollout.composition_revision += 1;
    assert!(validate_active_handoff(&healthy, &invalid, 3).is_err());
    invalid = active.clone();
    invalid.claim_id = healthy.claim_id;
    invalid.assignment.active_claim_id = Some(invalid.claim_id);
    assert!(validate_active_handoff(&healthy, &invalid, 3).is_err());
    invalid = active.clone();
    invalid.assignment.claimed_by_agent = Some("another-agent".into());
    assert!(validate_active_handoff(&healthy, &invalid, 3).is_err());
    invalid = active.clone();
    invalid.assignment.claim_expires_at = None;
    assert!(validate_active_handoff(&healthy, &invalid, 3).is_err());
    invalid = active.clone();
    invalid.assignment.ordinal += 1;
    assert!(validate_active_handoff(&healthy, &invalid, 3).is_err());
    assert!(validate_active_handoff(&healthy, &active, 4).is_err());
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::native_readiness::managed::tests::{CHILD_HTTP, CHILD_PORT, snapshot};
    use async_trait::async_trait;
    use rustok_artifact_node_transport::{
        ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE, ModuleArtifactNodeAgentIdentity,
        NativeDistributionAgentGrpcService, StaticModuleArtifactNodeAgentAuthenticator,
    };
    use rustok_modules::{
        ModuleStaticDistributionAgentPort, ModuleStaticDistributionAssignmentClaimCommand,
        ModuleStaticDistributionAssignmentHeartbeatCommand,
        ModuleStaticDistributionAssignmentHeartbeatReceipt,
        ModuleStaticDistributionAssignmentReport, ModuleStaticDistributionAssignmentReportReceipt,
        ModuleStaticDistributionRollout, ModuleStaticDistributionRolloutError,
        ModuleStaticDistributionTransitionKind, ModuleStaticNativeDrainClaimCommand,
        ModuleStaticNativeDrainWorkItem, ModuleStaticNativeLaunchClaimCommand,
        ModuleStaticNativeLaunchWorkItem, ModuleStaticNativePredecessorDrainCommand,
    };
    use rustok_worker_transport::{
        MutualTlsListenerConfig, PeerCertificateFingerprint, WorkerAdmission,
    };
    use std::sync::{Arc, Mutex};
    use tonic::transport::{Certificate, Endpoint, Identity, server::TcpIncoming};

    // Test-only executable implementing the paused pipe boundary with a
    // real PID. Signature/owner checks in the real server are covered by
    // the separate PostgreSQL successor boot probe.
    use sha2::Digest;

    const PAUSED_CHILD: &[u8] = br#"#!/bin/sh
set -eu
[ "$1" = native-managed-update ]
IFS= read -r image < "$RUSTOK_CORE_UPDATE_LAUNCH_FILE"
printf '{"rollout_id":"%s","node_id":"%s","dispatch_key":"%s","signed_evidence_digest":"%s","artifact_digest":"%s","process_id":%s}\n' \
 "$RUSTOK_CORE_UPDATE_ROLLOUT_ID" "$RUSTOK_ARTIFACT_NODE_ID" "$RUSTOK_CORE_UPDATE_DISPATCH_KEY" "$RUSTOK_CORE_UPDATE_EVIDENCE_DIGEST" "$image" "$$"
if IFS= read -r unexpected; then
    exit 5
fi
"#;

    struct Owner {
        healthy: ModuleStaticDistributionAssignmentWorkItem,
        active: ModuleStaticDistributionAssignmentWorkItem,
        reports: Mutex<Vec<ModuleStaticDistributionAssignmentReport>>,
        drains: Mutex<Vec<ModuleStaticNativePredecessorDrainCommand>>,
        reject_first: bool,
        replacement: ModuleStaticDistributionRollout,
        predecessor: ModuleStaticDistributionRollout,
        dispatch: Mutex<Option<ModuleStaticNativeDrainWorkItem>>,
        successor: ModuleStaticDistributionAssignmentWorkItem,
        launch_approved: std::sync::atomic::AtomicBool,
        launch_dispatch: Mutex<Option<ModuleStaticNativeLaunchWorkItem>>,
    }

    #[async_trait]
    impl ModuleStaticDistributionAgentPort for Owner {
        async fn claim_native_launch(
            &self,
            command: ModuleStaticNativeLaunchClaimCommand,
        ) -> Result<Option<ModuleStaticNativeLaunchWorkItem>, ModuleStaticDistributionRolloutError>
        {
            use std::sync::atomic::Ordering;
            if !self.launch_approved.load(Ordering::Acquire) {
                return Ok(None);
            }
            assert_eq!(command.rollout_id, self.successor.rollout.rollout_id);
            assert_eq!(command.node_id, self.active.assignment.node_id);
            let record = self.drains.lock().unwrap()[0].clone();
            let now = chrono::Utc::now();
            let mut dispatch = self.launch_dispatch.lock().unwrap();
            let work = dispatch.get_or_insert_with(|| ModuleStaticNativeLaunchWorkItem {
                dispatch_key: command.dispatch_key,
                candidate: self.successor.rollout.clone(),
                candidate_artifact_digest: self
                    .successor
                    .assignment
                    .candidate_artifact_digest
                    .clone(),
                launch_plan_digest: format!("sha256:{}", "d".repeat(64)),
                signed_evidence_digest: command.signed_evidence_digest,
                drain_receipt: ModuleStaticNativePredecessorDrainReceipt {
                    rollout_id: record.rollout_id,
                    predecessor_rollout_id: record.predecessor_rollout_id,
                    node_id: record.node_id,
                    idempotency_key: record.context.idempotency_key,
                    evidence_digest: format!("sha256:{}", "a".repeat(64)),
                },
                issued_at: now,
                expires_at: now + chrono::Duration::seconds(15),
            });
            assert_eq!(command.dispatch_key, work.dispatch_key);
            let mut response = work.clone();
            response.issued_at = now;
            Ok(Some(response))
        }

        async fn claim_native_drain(
            &self,
            command: ModuleStaticNativeDrainClaimCommand,
        ) -> Result<Option<ModuleStaticNativeDrainWorkItem>, ModuleStaticDistributionRolloutError>
        {
            assert_eq!(command.predecessor_rollout_id, self.predecessor.rollout_id);
            assert_eq!(command.node_id, self.active.assignment.node_id);
            let now = chrono::Utc::now();
            let mut dispatch = self.dispatch.lock().unwrap();
            let work = dispatch.get_or_insert_with(|| ModuleStaticNativeDrainWorkItem {
                dispatch_key: command.dispatch_key,
                rollout_state_revision: 4,
                candidate: self.replacement.clone(),
                predecessor: self.predecessor.clone(),
                issued_at: now,
                expires_at: now + chrono::Duration::seconds(15),
                trace_id: "planned-drain-test".into(),
                correlation_id: Uuid::new_v4(),
            });
            assert_eq!(command.dispatch_key, work.dispatch_key);
            let mut response = work.clone();
            response.issued_at = now;
            Ok(Some(response))
        }

        async fn claim_assignment(
            &self,
            command: ModuleStaticDistributionAssignmentClaimCommand,
        ) -> Result<
            Option<ModuleStaticDistributionAssignmentWorkItem>,
            ModuleStaticDistributionRolloutError,
        > {
            let mut work = if self.reports.lock().unwrap().is_empty() {
                self.healthy.clone()
            } else {
                self.active.clone()
            };
            assert_eq!(command.node_id, work.assignment.node_id);
            work.assignment.claimed_by_agent = Some(command.agent_id);
            Ok(Some(work))
        }

        async fn claim_preparation(
            &self,
            _: ModuleStaticDistributionAssignmentClaimCommand,
        ) -> Result<
            Option<ModuleStaticDistributionAssignmentWorkItem>,
            ModuleStaticDistributionRolloutError,
        > {
            panic!("planned drain never claims replacement work")
        }

        async fn heartbeat_assignment(
            &self,
            command: ModuleStaticDistributionAssignmentHeartbeatCommand,
        ) -> Result<
            ModuleStaticDistributionAssignmentHeartbeatReceipt,
            ModuleStaticDistributionRolloutError,
        > {
            let lease_checked_at = chrono::Utc::now();
            Ok(ModuleStaticDistributionAssignmentHeartbeatReceipt {
                claim_id: command.claim_id,
                lease_checked_at,
                lease_expires_at: lease_checked_at + chrono::Duration::minutes(5),
            })
        }

        async fn report_assignment(
            &self,
            command: ModuleStaticDistributionAssignmentReport,
        ) -> Result<
            ModuleStaticDistributionAssignmentReportReceipt,
            ModuleStaticDistributionRolloutError,
        > {
            let result = ModuleStaticDistributionAssignmentReportReceipt {
                rollout_id: command.rollout_id,
                rollout_revision: 1,
                rollout_state_revision: 3,
                rollout_status: ModuleStaticDistributionRolloutStatus::Converged,
                node_id: command.node_id.clone(),
                role: command.role,
                observation_revision: command.expected_observation_revision + 1,
                phase: command.phase,
                created: true,
            };
            self.reports.lock().unwrap().push(command);
            Ok(result)
        }

        async fn record_attested_native_predecessor_drain(
            &self,
            command: ModuleStaticNativePredecessorDrainCommand,
        ) -> Result<ModuleStaticNativePredecessorDrainReceipt, ModuleStaticDistributionRolloutError>
        {
            assert_eq!(
                Some(command.context.idempotency_key),
                self.dispatch
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|item| item.dispatch_key)
            );
            let mut drains = self.drains.lock().unwrap();
            let first = drains.is_empty();
            drains.push(command.clone());
            if self.reject_first && first {
                return Err(ModuleStaticDistributionRolloutError::Store(
                    "fixture response lost".into(),
                ));
            }
            Ok(ModuleStaticNativePredecessorDrainReceipt {
                rollout_id: command.rollout_id,
                predecessor_rollout_id: command.predecessor_rollout_id,
                node_id: command.node_id,
                idempotency_key: command.context.idempotency_key,
                evidence_digest: format!("sha256:{}", "a".repeat(64)),
            })
        }
    }

    fn rollout(
        work: &ModuleStaticDistributionAssignmentWorkItem,
    ) -> ModuleStaticDistributionRollout {
        let i = &work.rollout;
        ModuleStaticDistributionRollout {
            rollout_id: i.rollout_id,
            predecessor_rollout_id: i.predecessor_rollout_id,
            distribution_release_id: i.distribution_release_id,
            transition_kind: ModuleStaticDistributionTransitionKind::Update,
            rollout_revision: i.rollout_revision,
            distribution_release_revision: i.distribution_release_revision,
            release_state_revision_at_request: i.distribution_release_revision,
            composition_revision: i.composition_revision,
            composition_digest: i.composition_digest.clone(),
            bundle_reference: i.bundle_reference.clone(),
            bundle_root_digest: i.bundle_root_digest.clone(),
            role_set_digest: i.role_set_digest.clone(),
            executor_mode: i.executor_mode,
            topology_reference: "topology:test".into(),
            topology_digest: format!("sha256:{}", "b".repeat(64)),
            policy_revision: i.policy_revision.clone(),
            target_assignment_count: 1,
            status: i.status,
            requested_by: Uuid::new_v4(),
            failure: None,
            assignments: vec![work.assignment.clone()],
        }
    }

    #[tokio::test]
    #[ignore = "requires disposable executor and drainer TLS fixtures"]
    async fn planned_stop_records_the_real_exit_without_failure_and_quarantines_uncertain_write() {
        let fixtures = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_AGENT_TEST_TLS_DIR").unwrap());
        let read = |name: &str| std::fs::read(fixtures.join(name)).unwrap();
        for reject_first in [false, true] {
            let root = fixtures.join(format!("planned-{reject_first}"));
            std::fs::create_dir(&root).unwrap();
            let snapshot = snapshot(&root);
            let layout = rustok_runtime::inspect_instance_layout(
                root.join("instance").display().to_string(),
                &root,
            )
            .unwrap();
            let run = layout.run();
            let mut fence = FirstInstallFence::acquire(&run).unwrap();
            let node = Uuid::new_v4();
            let mut healthy = crate::native_preparer::test_work(node, b"old");
            healthy.rollout.rollout_id = snapshot.operation_id();
            healthy.rollout.status = ModuleStaticDistributionRolloutStatus::Activating;
            healthy.assignment.candidate_artifact_digest = snapshot.artifact_digest().into();
            healthy.assignment.phase = ModuleReconciliationPhase::Healthy;
            healthy.assignment.observation_revision = 2;
            healthy.expected_observation_revision = 2;
            let mut active = healthy.clone();
            active.claim_id = Uuid::new_v4();
            active.assignment.active_claim_id = Some(active.claim_id);
            active.rollout.status = ModuleStaticDistributionRolloutStatus::Converged;
            active.assignment.phase = ModuleReconciliationPhase::Active;
            active.assignment.observation_revision = 3;
            active.expected_observation_revision = 3;
            let mut next = crate::native_preparer::test_work(node, PAUSED_CHILD);
            next.rollout.rollout_revision = 2;
            next.rollout.predecessor_rollout_id = Some(active.rollout.rollout_id);
            next.assignment.phase = ModuleReconciliationPhase::Prepared;
            next.assignment.observation_revision = 1;
            next.assignment.predecessor_artifact_digest =
                Some(active.assignment.candidate_artifact_digest.clone());
            let owner = Arc::new(Owner {
                healthy: healthy.clone(),
                active: active.clone(),
                reports: Mutex::new(Vec::new()),
                drains: Mutex::new(Vec::new()),
                reject_first,
                replacement: rollout(&next),
                predecessor: rollout(&active),
                dispatch: Mutex::new(None),
                successor: next,
                launch_approved: std::sync::atomic::AtomicBool::new(false),
                launch_dispatch: Mutex::new(None),
            });

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let config = MutualTlsListenerConfig::new(
                address,
                read("server.crt"),
                read("server.key"),
                read("ca.crt"),
                Duration::from_secs(10),
                Duration::from_secs(1),
                2,
                ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
                ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
            )
            .unwrap();
            let fingerprint = |name| {
                PeerCertificateFingerprint::parse(std::str::from_utf8(&read(name)).unwrap().trim())
                    .unwrap()
            };
            let auth = StaticModuleArtifactNodeAgentAuthenticator::new([
                (
                    fingerprint("executor.sha256"),
                    ModuleArtifactNodeAgentIdentity::new(node, "exec")
                        .unwrap()
                        .with_native_execution(),
                ),
                (
                    fingerprint("allowed.sha256"),
                    ModuleArtifactNodeAgentIdentity::new(node, "drain")
                        .unwrap()
                        .with_native_drain(),
                ),
            ])
            .unwrap();
            let service = NativeDistributionAgentGrpcService::new(
                owner.clone(),
                auth,
                WorkerAdmission::from_listener(&config).unwrap(),
            )
            .into_tonic_service(config.max_message_size);
            let server = tokio::spawn(async move {
                config
                    .server()
                    .unwrap()
                    .add_service(service)
                    .serve_with_incoming(TcpIncoming::from(listener))
                    .await
                    .unwrap();
            });
            let endpoint = Endpoint::from_shared(format!("https://{address}")).unwrap();
            let tls = |cert, key| {
                tonic::transport::ClientTlsConfig::new()
                    .domain_name("localhost")
                    .ca_certificate(Certificate::from_pem(read("ca.crt")))
                    .identity(Identity::from_pem(read(cert), read(key)))
            };
            let mut observer = NativeReadinessObserver::connect(
                endpoint.clone(),
                tls("executor.crt", "executor.key"),
                node,
            )
            .await
            .unwrap();
            let reporter = crate::NativeDrainReporter::connect(
                endpoint,
                tls("allowed.crt", "allowed.key"),
                node,
            )
            .await
            .unwrap();

            let ingress = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let ingress_address = ingress.local_addr().unwrap();
            let reserve = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = reserve.local_addr().unwrap().port();
            drop(reserve);
            let child = crate::native_process::command(&snapshot)
                .unwrap()
                .args([
                    "--exact",
                    "native_readiness::managed::tests::managed_child_fixture",
                ])
                .env(CHILD_PORT, port.to_string())
                .env(CHILD_HTTP, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            fence.child_started = true;
            let mut child = OwnedNativeChild::from_spawned(child).unwrap();
            let pid = child.id().unwrap();
            let listener = timeout(Duration::from_secs(8), async {
                loop {
                    if let Ok(listener) = exact_owned_listener(&mut child, &snapshot, port).await {
                        break listener;
                    }
                    sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            let until = Instant::now() + Duration::from_secs(60);
            let control = ControlPipe::start(child.stdin.take().unwrap(), until).unwrap();
            let mut prepared = healthy.clone();
            prepared.claim_id = Uuid::new_v4();
            prepared.assignment.active_claim_id = Some(prepared.claim_id);
            prepared.assignment.claimed_by_agent = Some("exec".into());
            prepared.rollout.status = ModuleStaticDistributionRolloutStatus::Preparing;
            prepared.assignment.phase = ModuleReconciliationPhase::Prepared;
            prepared.expected_observation_revision = 1;
            prepared.assignment.observation_revision = 1;
            let mut prepared_lease = NativeAssignmentLease::new(&prepared);
            prepared_lease.deadline = Some(until);
            let core = ManagedFirstInstall {
                child,
                control,
                prepared_lease,
                snapshot,
                fence,
                listener,
                port,
                observation: NativeServingObservation {
                    claim_id: healthy.claim_id,
                    rollout_id: healthy.rollout.rollout_id,
                    node_id: node,
                    expected_observation_revision: 2,
                    artifact_digest: healthy.assignment.candidate_artifact_digest.clone(),
                    status: NativeServingStatus::Ok,
                },
                work: prepared,
                healthy_revision: Some(2),
            };
            let result = timeout(
                Duration::from_secs(25),
                core.supervise_local_ingress(
                    &mut observer,
                    ingress,
                    std::future::pending(),
                    reporter
                        .wait_for_dispatch(active.rollout.rollout_id, Duration::from_millis(250)),
                ),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(result.exit.pid(), pid);
            assert!(result.supervision_error.is_none() && result.owner_report_error.is_none());
            assert!(result.local_fence_error.is_none());
            assert!(TcpStream::connect(ingress_address).await.is_err());
            let phases: Vec<_> = owner
                .reports
                .lock()
                .unwrap()
                .iter()
                .map(|r| r.phase)
                .collect();
            assert_eq!(phases, [ModuleReconciliationPhase::Active]);
            let recorded = owner.drains.lock().unwrap()[0].clone();
            assert_eq!(recorded.predecessor_pid, pid);
            assert_eq!(recorded.candidate_observation_revision, 1);
            assert_eq!(recorded.predecessor_observation_revision, 3);
            assert_eq!(run.join(FENCE_FILE).exists(), reject_first);
            match result.planned_drain.unwrap() {
                PlannedDrainOutcome::Recorded(receipt) => {
                    assert!(!reject_first);
                    assert_eq!(receipt.idempotency_key, recorded.context.idempotency_key);

                    // A verified real stop is not itself launch permission.
                    // Prove both the empty and positive replies over the
                    // execution connection, not the drain certificate.
                    let key = Uuid::new_v4();
                    let signed = format!("sha256:{}", "c".repeat(64));
                    assert!(
                        observer
                            .claim_successor_launch(&receipt, &signed, key)
                            .await
                            .unwrap()
                            .is_none()
                    );
                    owner
                        .launch_approved
                        .store(true, std::sync::atomic::Ordering::Release);
                    let mut offer = observer
                        .claim_successor_launch(&receipt, &signed, key)
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(offer.work().drain_receipt, receipt);
                    observer
                        .revalidate_successor_launch(&mut offer)
                        .await
                        .unwrap();
                    assert!(offer.is_live());

                    let artifact = &offer.work().candidate_artifact_digest;
                    let staged = layout.deployment_cache_entry(artifact).unwrap();
                    std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
                    std::fs::write(&staged, PAUSED_CHILD).unwrap();
                    rustok_runtime::materialize_role(
                        &layout,
                        rustok_runtime::RoleMaterializationRequest {
                            operation_id: receipt.rollout_id,
                            role: "monolith".into(),
                            bundle_digest: offer.work().candidate.bundle_root_digest.clone(),
                            artifact_digest: artifact.clone(),
                        },
                    )
                    .unwrap();
                    let launch_file = root.join("launch-fixture");
                    let proof = format!("{artifact}\n");
                    std::fs::write(&launch_file, &proof).unwrap();
                    let runtime = std::collections::BTreeMap::from([
                        (
                            "DATABASE_URL".into(),
                            "postgres://fixture@127.0.0.1:1/unused".into(),
                        ),
                        ("RUSTOK_ENV".into(), "test".into()),
                        ("RUSTOK_CONFIG_DIR".into(), root.display().to_string()),
                        (
                            "RUSTOK_JWT_KEYRING_FILE".into(),
                            launch_file.display().to_string(),
                        ),
                        (
                            "RUSTOK_MODULES_MANIFEST".into(),
                            launch_file.display().to_string(),
                        ),
                    ]);
                    let operations_release_id = Uuid::new_v4();
                    let config = crate::NativeSuccessorBootConfig {
                        signed_evidence_file: &launch_file,
                        supervisor_public_key: "fixture",
                        operations_release_id,
                        runtime_environment: &runtime,
                        loopback_port: port,
                    };
                    let handoff = rustok_runtime::NativeUpdateLaunchHandoff {
                        rollout_id: receipt.rollout_id,
                        predecessor_rollout_id: receipt.predecessor_rollout_id,
                        node_id: node,
                        operations_release_id,
                        drain_evidence_digest: receipt.evidence_digest.clone(),
                        signed_evidence_digest: signed,
                        launch_file_digest: format!(
                            "sha256:{}",
                            hex::encode(sha2::Sha256::digest(&proof))
                        ),
                        expires_unix_ms: (chrono::Utc::now() + chrono::Duration::seconds(10))
                            .timestamp_millis(),
                    };
                    config.validate_handoff(&receipt, &handoff).unwrap();
                    let mut wrong = handoff.clone();
                    wrong.predecessor_rollout_id = Uuid::new_v4();
                    assert!(config.validate_handoff(&receipt, &wrong).is_err());
                    let mut expired = handoff;
                    expired.expires_unix_ms = chrono::Utc::now().timestamp_millis();
                    assert!(config.validate_handoff(&receipt, &expired).is_err());
                    let boot = observer
                        .start_managed_successor(offer, &layout, config)
                        .await
                        .unwrap();
                    assert_ne!(boot.receipt().process_id, pid);
                    assert_eq!(boot.receipt().rollout_id, receipt.rollout_id);
                    assert!(layout.run().join(FENCE_FILE).exists());
                    assert!(
                        TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                            .await
                            .is_err()
                    );
                    let port_before = port;
                    let wrong_pid = rustok_runtime::NativeUpdateWorkerHandoff {
                        rollout_id: boot.receipt().rollout_id,
                        admission: rustok_runtime::ManagedUpdateWorkerAdmission {
                            launch_dispatch: boot.receipt().dispatch_key,
                            process_id: boot.receipt().process_id + 1,
                            admission_key: Uuid::new_v4(),
                            worker_evidence_digest: format!("sha256:{}", "d".repeat(64)),
                        },
                        expires_unix_ms: chrono::Utc::now().timestamp_millis() + 1000,
                    };
                    let error = boot
                        .supervise_workers(
                            async {
                                tokio::time::sleep(Duration::from_millis(150)).await;
                                assert!(layout.run().join(FENCE_FILE).exists());
                                Ok(wrong_pid)
                            },
                            std::future::pending(),
                            Duration::from_secs(1),
                        )
                        .await
                        .unwrap_err();
                    assert_eq!(
                        error,
                        "worker handoff is stale or differs from the exact paused successor"
                    );
                    assert!(
                        TcpStream::connect((Ipv4Addr::LOCALHOST, port_before))
                            .await
                            .is_err()
                    );
                    assert!(!layout.run().join(FENCE_FILE).exists());
                    assert_eq!(owner.reports.lock().unwrap().len(), 1);
                }
                PlannedDrainOutcome::Unacknowledged { mut plan, .. } => {
                    assert!(reject_first);
                    plan.record_exit(&result.exit).await.unwrap();
                    assert_eq!(
                        owner.drains.lock().unwrap().as_slice(),
                        [recorded.clone(), recorded]
                    );
                    assert!(run.join(FENCE_FILE).exists());
                }
            }
            server.abort();
        }
    }
}
