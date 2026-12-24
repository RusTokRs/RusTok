//! Retained first-install process. Observation does not grant traffic admission.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use rustok_artifact_node_transport::proto::{ClaimAssignmentRequest, claim_assignment_response};
use rustok_modules::{
    ModuleReconciliationPhase, ModuleStaticDistributionAssignmentWorkItem,
    ModuleStaticDistributionExecutorMode, ModuleStaticDistributionRole,
    ModuleStaticDistributionRolloutStatus,
};
use rustok_runtime::{
    InstanceLayout, NativeRoleProbeSnapshot, RoleMaterializationRequest,
    snapshot_native_role_for_probe,
};
use tokio::time::{Instant, sleep, timeout_at};
use uuid::Uuid;

use super::{ManagedNativeExit, control_pipe::ControlPipe};
use crate::native_lease::{NativeAssignmentLease, REVISION, rpc_error, validate_protocol};
use crate::native_process::{NATIVE_DRAIN_GRACE, OwnedNativeChild};
use crate::native_readiness::{
    ListeningSocket, NativeReadinessObserver, NativeServingHandoff, NativeServingObservation,
    NativeServingStatus, candidate, exact_owned_listener, loopback_reply, probe,
};

mod supervisor;
pub use supervisor::{ManagedFirstInstallTermination, PlannedDrainOutcome};

const SERVING_PROBE_LIMIT: Duration = Duration::from_secs(35);

/// Owns the verified process, its control pipe and the first-install fence.
/// It cannot be detached. An unconfirmed exit leaves the fence quarantined.
#[must_use = "the supervisor must retain the process or drain it explicitly"]
pub struct ManagedFirstInstall {
    child: OwnedNativeChild,
    control: ControlPipe,
    prepared_lease: NativeAssignmentLease,
    snapshot: NativeRoleProbeSnapshot,
    fence: FirstInstallFence,
    work: ModuleStaticDistributionAssignmentWorkItem,
    listener: ListeningSocket,
    port: u16,
    observation: NativeServingObservation,
    healthy_revision: Option<u64>,
}

impl ManagedFirstInstall {
    pub fn observation(&self) -> &NativeServingObservation {
        &self.observation
    }

    /// Send a fresh Healthy observation while retaining the same child.
    /// A non-ready response still does not consume the claim. A successful
    /// report is not traffic admission and must not be reused after drain.
    pub async fn report_healthy(
        &mut self,
        observer: &mut NativeReadinessObserver,
    ) -> Result<NativeServingHandoff, String> {
        let result = async {
            if self.healthy_revision.is_some() {
                return Err("managed Core Healthy claim was already reported".into());
            }
            self.control.live_deadline()?;
            if exact_owned_listener(&mut self.child, &self.snapshot, self.port).await?
                != self.listener
            {
                return Err("managed Core listener changed before reporting health".into());
            }
            let outcome = observer
                .observe_and_report_healthy_under_lease(
                    &self.work,
                    &self.snapshot,
                    &mut self.child,
                    self.port,
                    &mut self.prepared_lease,
                    |deadline| self.control.replace_live_deadline(deadline),
                )
                .await?;
            if let NativeServingHandoff::Recorded(receipt) = &outcome {
                self.healthy_revision = Some(receipt.observation_revision);
            }
            Ok(outcome)
        }
        .await;
        if result.is_err() {
            self.control.withdraw();
        }
        result
    }

    /// Verify a real change in access to the exact child's loopback HTTP
    /// application under a fresh Healthy/Activating claim. This consumes and
    /// drains the held process. It must not publish Active: no external route
    /// or sustained worker/traffic supervision is established here.
    pub async fn verify_loopback_traffic_and_drain(
        mut self,
        observer: &mut NativeReadinessObserver,
    ) -> Result<ManagedNativeExit, String> {
        let result = self.verify_loopback_and_drain(observer).await;
        match result {
            Err(error) if self.child.id().is_some() => Err(self.cleanup_after_failure(error).await),
            result => result,
        }
    }

    async fn verify_loopback_and_drain(
        &mut self,
        observer: &mut NativeReadinessObserver,
    ) -> Result<ManagedNativeExit, String> {
        let (_work, mut lease) = self.claim_healthy_lease(observer).await?;
        lease
            .watch_with_deadline(
                &mut observer.controller,
                async {
                    if exact_owned_listener(&mut self.child, &self.snapshot, self.port).await?
                        != self.listener
                        || loopback_reply(&observer.http, self.port, "/health")
                            .await?
                            .0
                            != reqwest::StatusCode::SERVICE_UNAVAILABLE
                    {
                        return Err(
                            "managed Core was not fenced before loopback traffic admission".into(),
                        );
                    }
                    self.control
                        .send_byte(rustok_runtime::MANAGED_CORE_ADMIT_TRAFFIC)
                        .await?;
                    let deadline = Instant::now() + Duration::from_secs(5);
                    loop {
                        let (status, _) =
                            loopback_reply(&observer.http, self.port, "/health").await?;
                        if status == reqwest::StatusCode::OK {
                            break;
                        }
                        if Instant::now() >= deadline {
                            return Err(
                                "managed Core did not open its loopback application route".into()
                            );
                        }
                        sleep(Duration::from_millis(50)).await;
                    }
                    if exact_owned_listener(&mut self.child, &self.snapshot, self.port).await?
                        != self.listener
                    {
                        return Err("managed Core listener changed during traffic admission".into());
                    }
                    Ok::<(), String>(())
                },
                |deadline| self.control.replace_live_deadline(deadline),
            )
            .await??;
        lease.renew(&mut observer.controller).await?;
        self.control.replace_live_deadline(lease.live_deadline()?)?;
        self.drain_child().await
    }

    async fn claim_healthy_lease(
        &self,
        observer: &mut NativeReadinessObserver,
    ) -> Result<
        (
            ModuleStaticDistributionAssignmentWorkItem,
            NativeAssignmentLease,
        ),
        String,
    > {
        // The Prepared report consumed its claim. Never bridge an expired
        // worker-control window using a newly acquired Healthy claim.
        let incumbent = self.control.live_deadline()?;
        let (work, lease) = timeout_at(incumbent, async {
            let work = self.claim_healthy(observer).await?;
            let mut lease = NativeAssignmentLease::new(&work);
            lease.renew(&mut observer.controller).await?;
            Ok::<_, String>((work, lease))
        })
        .await
        .map_err(|_| "managed Core Healthy claim handoff exceeded the Prepared lease")??;
        if Instant::now() >= incumbent {
            return Err("managed Core Healthy claim handoff exceeded the Prepared lease".into());
        }
        self.control.replace_live_deadline(lease.live_deadline()?)?;
        Ok((work, lease))
    }

    async fn claim_healthy(
        &self,
        observer: &mut NativeReadinessObserver,
    ) -> Result<ModuleStaticDistributionAssignmentWorkItem, String> {
        let revision = self
            .healthy_revision
            .ok_or("managed Core health was not acknowledged")?;
        let work = observer.claim_managed_assignment().await?;
        let assignment = &work.assignment;
        let mut expected = self.work.rollout.clone();
        expected.status = ModuleStaticDistributionRolloutStatus::Activating;
        if work.rollout != expected
            || work.rollout.predecessor_rollout_id.is_some()
            || assignment.phase != ModuleReconciliationPhase::Healthy
            || assignment.node_id != observer.node_id.to_string()
            || assignment.node_id != self.work.assignment.node_id
            || assignment.ordinal != self.work.assignment.ordinal
            || assignment.role != ModuleStaticDistributionRole::Monolith
            || assignment.predecessor_artifact_digest.is_some()
            || assignment.candidate_artifact_digest != self.snapshot.artifact_digest()
            || assignment.observation_revision != revision
            || work.expected_observation_revision != revision
            || work.claim_id.is_nil()
            || work.claim_id == self.work.claim_id
            || assignment.claimed_by_agent != self.work.assignment.claimed_by_agent
            || assignment.active_claim_id != Some(work.claim_id)
            || assignment.claim_expires_at != Some(work.lease_expires_at)
            || assignment
                .claimed_by_agent
                .as_ref()
                .is_none_or(String::is_empty)
        {
            return Err("managed traffic requires the exact owner's Healthy assignment".into());
        }

        Ok(work)
    }

    /// Release local launch authority only after a confirmed clean exit.
    pub async fn drain(mut self) -> Result<(), String> {
        self.drain_child().await.map(drop)
    }

    async fn drain_child(&mut self) -> Result<ManagedNativeExit, String> {
        let exit = self.confirm_child_exit(None).await?;
        self.fence.release()?;
        Ok(exit)
    }

    async fn confirm_child_exit(
        &mut self,
        stop_deadline: Option<Instant>,
    ) -> Result<ManagedNativeExit, String> {
        let result = async {
            if exact_owned_listener(&mut self.child, &self.snapshot, self.port).await?
                != self.listener
            {
                return Err("managed Core listener changed before drain".into());
            }
            self.control.request_eof(stop_deadline).await?;
            crate::native_process::confirm_clean_exit(
                &mut self.child,
                NATIVE_DRAIN_GRACE,
                "managed Core",
            )
            .await?;
            Ok(ManagedNativeExit {
                pid: self.listener.pid,
                operation_id: self.snapshot.operation_id(),
                role: self.snapshot.role().to_owned(),
                artifact_digest: self.snapshot.artifact_digest().to_owned(),
            })
        }
        .await;
        match result {
            Err(error) if self.child.id().is_some() => Err(self.cleanup_after_failure(error).await),
            result => result,
        }
    }

    /// An unsolicited EOF closes the worker gate but never certifies a
    /// planned/clean drain. Let the owned host finish ordinary shutdown
    /// before escalating to bounded forced cleanup; keep the fence.
    async fn cleanup_after_failure(&mut self, reason: String) -> String {
        self.control.withdraw();
        let joined =
            tokio::time::timeout(Duration::from_secs(1), self.control.withdraw_and_join()).await;
        if matches!(joined, Ok(Ok(()))) {
            match crate::native_process::confirm_clean_exit(
                &mut self.child,
                NATIVE_DRAIN_GRACE,
                "managed Core after control withdrawal",
            )
            .await
            {
                Ok(()) => format!(
                    "{reason}; ordinary host exit confirmed after withdrawal; local fence retained"
                ),
                Err(error) => format!("{reason}; {error}"),
            }
        } else {
            crate::native_process::terminate_after_managed_core_failure(&mut self.child, reason)
                .await
        }
    }
}

const FENCE_FILE: &str = "native-first-install.lock";

pub(super) struct FirstInstallFence {
    path: PathBuf,
    spawn_attempted: bool,
}

impl FirstInstallFence {
    pub(super) fn acquire(run: &Path) -> Result<Self, String> {
        let metadata = fs::symlink_metadata(run)
            .map_err(|_| "managed first install requires an initialized run directory")?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err("managed first install requires a real run directory".into());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x0400 != 0 {
                return Err("managed first install cannot use a reparse point".into());
            }
        }
        let path = run.join(FENCE_FILE);
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    "managed first-install launch already held or requires recovery"
                } else {
                    "could not reserve the managed first-install launch"
                }
            })?;
        let fence = Self {
            path,
            spawn_attempted: false,
        };
        file.sync_all()
            .map_err(|_| "could not persist the first-install launch fence")?;
        #[cfg(unix)]
        fs::File::open(run)
            .and_then(|dir| dir.sync_all())
            .map_err(|_| "could not persist the first-install run directory")?;
        Ok(fence)
    }

    /// Quarantine before invoking the OS/async spawn boundary. Even if the
    /// owned process is forcibly settled after pipe setup fails, failure
    /// must never authorize a repeat launch or remove the fence.
    pub(super) async fn spawn(
        &mut self,
        command: &mut std::process::Command,
    ) -> Result<OwnedNativeChild, crate::native_process::NativeSpawnError> {
        if self.spawn_attempted {
            return Err(crate::native_process::NativeSpawnError::Start(
                std::io::Error::other("native launch fence already attempted spawn"),
            ));
        }
        self.spawn_attempted = true;
        OwnedNativeChild::spawn(command).await
    }

    pub(super) fn release(&mut self) -> Result<(), String> {
        fs::remove_file(&self.path).map_err(|_| {
            "clean drain confirmed but the first-install fence could not be released".into()
        })
    }
}

impl Drop for FirstInstallFence {
    fn drop(&mut self) {
        if !self.spawn_attempted {
            // Cancellation before any attempted spawn cannot have left an executing child.
            // A failed removal only blocks the next launch, which is fail-closed.
            if let Err(error) = fs::remove_file(&self.path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("unused native first-install fence requires cleanup");
            }
        }
    }
}

impl NativeReadinessObserver {
    /// Claim a prepared, first-install monolith, launch the exact materialized
    /// image with migrations disabled, and observe its loopback serving route.
    /// This is a bounded acceptance probe: the child is drained before return,
    /// and this method never reports Healthy or Active to the owner.
    pub async fn probe_managed_first_install(
        &mut self,
        expected_rollout_id: Uuid,
        layout: &InstanceLayout,
        port: u16,
        environment: &BTreeMap<String, String>,
    ) -> Result<NativeServingObservation, String> {
        let managed = self
            .start_managed_first_install(expected_rollout_id, layout, port, environment)
            .await?;
        let observation = managed.observation.clone();
        managed.drain().await?;
        Ok(observation)
    }

    /// Hold the exact first-install child across the readiness handoff.
    /// Callers must use the trusted, independently fenced deployment root.
    /// This path cannot take over a previous or already activated rollout.
    pub async fn start_managed_first_install(
        &mut self,
        expected_rollout_id: Uuid,
        layout: &InstanceLayout,
        port: u16,
        environment: &BTreeMap<String, String>,
    ) -> Result<ManagedFirstInstall, String> {
        if port == 0 || expected_rollout_id.is_nil() {
            return Err("managed readiness requires an explicit rollout and loopback port".into());
        }
        validate_serving_environment(environment)?;
        if !std::fs::symlink_metadata(layout.marker()).is_ok_and(|metadata| metadata.is_file()) {
            return Err("managed readiness requires the prepared instance marker".into());
        }
        let current =
            rustok_runtime::inspect_instance_layout(layout.placement().root.clone(), layout.root())
                .map_err(|_| "could not verify the managed first-install instance marker")?;
        if current.placement() != layout.placement() {
            return Err(
                "managed first-install instance marker does not match its placement".into(),
            );
        }
        let mut fence = FirstInstallFence::acquire(&layout.run())?;
        let work = self.claim_managed_assignment().await?;
        validate_first_install(&work, expected_rollout_id, self.node_id)?;
        let request = RoleMaterializationRequest {
            operation_id: work.rollout.rollout_id,
            role: work.assignment.role.as_str().to_owned(),
            bundle_digest: work.rollout.bundle_root_digest.clone(),
            artifact_digest: work.assignment.candidate_artifact_digest.clone(),
        };
        let mut lease = NativeAssignmentLease::new(&work);
        lease.renew(&mut self.controller).await?;
        let root = layout.clone();
        // A revoked claim may leave a temporary rehashed copy, but can never
        // cause a process to start. The snapshot drops with the task output.
        let snapshot = lease
            .watch(
                &mut self.controller,
                tokio::task::spawn_blocking(move || {
                    snapshot_native_role_for_probe(&root, &request)
                }),
            )
            .await?
            .map_err(|_| "managed image verification did not finish".to_owned())?
            .map_err(|_| "managed image does not match the materialized assignment".to_owned())?;
        self.validate_prepared_monolith(&work, &snapshot, port)?;
        lease.renew(&mut self.controller).await?;
        let mut command = crate::native_process::command(&snapshot)
            .map_err(|_| "could not initialize the managed Core command".to_owned())?;
        command
            .args(["native-managed"])
            .envs(environment)
            .env("RUSTOK_INSTANCE_ROOT", layout.root())
            .env("RUSTOK_ARTIFACT_NODE_ID", self.node_id.to_string())
            .env(
                "RUSTOK_CORE_INSTALL_RELEASE_ID",
                work.rollout.distribution_release_id.to_string(),
            )
            .env("RUSTOK_BINDING", "127.0.0.1")
            .env("RUSTOK_PORT", port.to_string())
            .env("DATABASE_AUTO_MIGRATE", "false")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = fence.spawn(&mut command).await.map_err(|error| {
            format!("managed Core launch failed; local fence retained: {error}")
        })?;
        let ready = async {
            let pipe = child
                .take_stdin()
                .ok_or("managed Core control pipe missing")?;
            let control =
                ControlPipe::start_owned(pipe, lease.live_deadline()?, child.stop_handle())?;
            lease.renew(&mut self.controller).await?;
            control.replace_live_deadline(lease.live_deadline()?)?;
            lease
                .watch_with_deadline(
                    &mut self.controller,
                    control.send_byte(rustok_runtime::MANAGED_CORE_ADMIT_WORKERS),
                    |deadline| control.replace_live_deadline(deadline),
                )
                .await??;
            let deadline = Instant::now() + SERVING_PROBE_LIMIT;
            let (listener, status) = lease
                .watch_with_deadline(
                    &mut self.controller,
                    async {
                        let mut last = None;
                        let mut failure =
                            "managed Core did not expose a serving readiness response".into();
                        while Instant::now() < deadline {
                            match child.is_running() {
                                Ok(true) => {}
                                Ok(false) => {
                                    return Err(
                                        "managed Core process group is no longer live".into()
                                    );
                                }
                                Err(error) => {
                                    return Err(format!(
                                        "managed Core ownership check failed ({:?})",
                                        error.kind()
                                    ));
                                }
                            }
                            match exact_owned_listener(&mut child, &snapshot, port).await {
                                Ok(before) => match probe(&self.http, port).await {
                                    Ok(status) => {
                                        if exact_owned_listener(&mut child, &snapshot, port).await?
                                            != before
                                        {
                                            return Err(
                                                "managed Core listener changed during readiness"
                                                    .to_owned(),
                                            );
                                        }
                                        if status == NativeServingStatus::Ok {
                                            return Ok((before, status));
                                        }
                                        last = Some((before, status));
                                    }
                                    Err(error) => failure = error,
                                },
                                Err(error) => failure = error,
                            }
                            sleep(Duration::from_millis(150)).await;
                        }
                        last.ok_or(failure)
                    },
                    |deadline| control.replace_live_deadline(deadline),
                )
                .await??;
            lease.renew(&mut self.controller).await?;
            control.replace_live_deadline(lease.live_deadline()?)?;
            if exact_owned_listener(&mut child, &snapshot, port).await? != listener {
                return Err("managed Core listener changed before readiness handoff".into());
            }
            Ok::<_, String>((listener, status, control))
        }
        .await;
        let (listener, status, control) = match ready {
            Ok(ready) => ready,
            Err(error) => {
                return Err(
                    crate::native_process::terminate_after_managed_core_failure(&mut child, error)
                        .await,
                );
            }
        };
        let observation = NativeServingObservation {
            claim_id: work.claim_id,
            rollout_id: work.rollout.rollout_id,
            node_id: self.node_id,
            expected_observation_revision: work.expected_observation_revision,
            artifact_digest: snapshot.artifact_digest().to_owned(),
            status,
        };
        Ok(ManagedFirstInstall {
            child,
            control,
            prepared_lease: lease,
            snapshot,
            fence,
            work,
            listener,
            port,
            observation,
            healthy_revision: None,
        })
    }

    async fn claim_managed_assignment(
        &mut self,
    ) -> Result<ModuleStaticDistributionAssignmentWorkItem, String> {
        let response = self
            .controller
            .claim_assignment(ClaimAssignmentRequest {
                protocol_revision: REVISION,
            })
            .await
            .map_err(rpc_error)?
            .into_inner();
        validate_protocol(response.protocol_revision)?;
        let Some(claim_assignment_response::Result::WorkItemJson(bytes)) = response.result else {
            return Err("owner returned no prepared Core execution assignment".into());
        };
        serde_json::from_slice(&bytes)
            .map_err(|_| "invalid managed Core execution assignment".to_owned())
    }
}

fn validate_serving_environment(environment: &BTreeMap<String, String>) -> Result<(), String> {
    // Serving startup validates the compiled registry against its selected
    // runtime manifest. Never silently use the repository's full manifest.
    let mut shared = environment.clone();
    let manifest = shared
        .remove("RUSTOK_MODULES_MANIFEST")
        .ok_or("managed Core requires an explicit composition manifest")?;
    let path = Path::new(&manifest);
    if !path.is_absolute() || !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        return Err("managed Core requires an absolute regular composition manifest".into());
    }
    let file = shared
        .remove("RUSTOK_CORE_INSTALL_PREPARATION_FILE")
        .ok_or("managed Core requires signed supervisor preparation")?;
    let path = Path::new(&file);
    if !path.is_absolute() || !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        return Err("managed Core requires an absolute regular preparation file".into());
    }
    if shared
        .remove("RUSTOK_CORE_INSTALL_SUPERVISOR_PUBLIC_KEY")
        .is_none_or(|key| key.trim() != key || key.is_empty())
    {
        return Err("managed Core requires the trusted supervisor public key".into());
    }
    candidate::validate_environment(&shared)
}

fn validate_first_install(
    work: &ModuleStaticDistributionAssignmentWorkItem,
    expected_rollout_id: Uuid,
    node_id: Uuid,
) -> Result<(), String> {
    let rollout = &work.rollout;
    let assignment = &work.assignment;
    if rollout.rollout_id != expected_rollout_id
        || rollout.rollout_revision != 1
        || rollout.predecessor_rollout_id.is_some()
        || rollout.status != ModuleStaticDistributionRolloutStatus::Preparing
        || rollout.executor_mode != ModuleStaticDistributionExecutorMode::StaticNative
        || assignment.predecessor_artifact_digest.is_some()
        || assignment.role != ModuleStaticDistributionRole::Monolith
        || assignment.phase != ModuleReconciliationPhase::Prepared
        || assignment.node_id != node_id.to_string()
        || work.claim_id.is_nil()
        || assignment.active_claim_id != Some(work.claim_id)
    {
        return Err(
            "managed readiness accepts only the expected first-install Prepared Core assignment"
                .into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_requires_its_selected_manifest_without_widening_the_candidate_allowlist() {
        let directory = std::env::temp_dir().join(format!("rustok-manifest-{}", Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let manifest = directory.join("modules.toml");
        fs::write(&manifest, "[modules]\n").unwrap();
        let mut env = BTreeMap::from([
            ("RUSTOK_ENV".into(), "installer-test".into()),
            ("RUSTOK_CONFIG_DIR".into(), directory.display().to_string()),
            (
                "RUSTOK_JWT_KEYRING_FILE".into(),
                directory.join("jwt.json").display().to_string(),
            ),
            ("DATABASE_URL".into(), "test-only".into()),
        ]);
        assert!(validate_serving_environment(&env).is_err());
        env.insert("RUSTOK_MODULES_MANIFEST".into(), "modules.toml".into());
        assert!(validate_serving_environment(&env).is_err());
        env.insert(
            "RUSTOK_MODULES_MANIFEST".into(),
            manifest.display().to_string(),
        );
        assert!(validate_serving_environment(&env).is_err());
        env.insert(
            "RUSTOK_CORE_INSTALL_PREPARATION_FILE".into(),
            manifest.display().to_string(),
        );
        env.insert(
            "RUSTOK_CORE_INSTALL_SUPERVISOR_PUBLIC_KEY".into(),
            "test-key".into(),
        );
        assert!(validate_serving_environment(&env).is_ok());
        assert!(candidate::validate_environment(&env).is_err());
        env.insert(
            "RUSTOK_CORE_INSTALL_RELEASE_ID".into(),
            Uuid::new_v4().to_string(),
        );
        assert!(validate_serving_environment(&env).is_err());
        env.remove("RUSTOK_CORE_INSTALL_RELEASE_ID");
        env.insert("DATABASE_AUTO_MIGRATE".into(), "true".into());
        assert!(validate_serving_environment(&env).is_err());
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn launch_fence_releases_before_spawn_but_not_after_an_uncertain_spawn() {
        let directory =
            std::env::temp_dir().join(format!("rustok-first-install-{}", Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let run = directory.as_path();
        let path = run.join(FENCE_FILE);
        fs::write(&path, "operator-owned").unwrap();
        assert!(FirstInstallFence::acquire(run).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "operator-owned");
        fs::remove_file(&path).unwrap();

        let fence = FirstInstallFence::acquire(run).unwrap();
        assert!(FirstInstallFence::acquire(run).is_err());
        drop(fence);
        assert!(!path.exists());

        let mut uncertain = FirstInstallFence::acquire(run).unwrap();
        let mut command = std::process::Command::new(directory.join("missing-role"));
        assert!(uncertain.spawn(&mut command).await.is_err());
        let retry = uncertain.spawn(&mut command).await.err().unwrap();
        assert!(
            matches!(retry, crate::native_process::NativeSpawnError::Start(error)
            if error.kind() == std::io::ErrorKind::Other)
        );
        drop(uncertain);
        assert!(path.is_file());
        assert!(FirstInstallFence::acquire(run).is_err());
        fs::remove_dir_all(directory).unwrap();
    }
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn confirmed_forced_setup_failure_keeps_the_durable_fence() {
        use std::os::unix::process::CommandExt;
        let directory =
            std::env::temp_dir().join(format!("rustok-first-install-{}", Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let mut fence = FirstInstallFence::acquire(&directory).unwrap();
        let mut command = std::process::Command::new("/bin/sleep");
        // A real process starts, but the stock owner rejects unexpected
        // stderr piping and must force settlement without releasing the lock.
        command.process_group(0).arg("60").stderr(Stdio::piped());
        assert!(matches!(
            fence.spawn(&mut command).await,
            Err(crate::native_process::NativeSpawnError::SetupStopped(_))
        ));
        drop(fence);
        assert!(directory.join(FENCE_FILE).is_file());
        assert!(FirstInstallFence::acquire(&directory).is_err());
        fs::remove_dir_all(directory).unwrap();
    }
}
