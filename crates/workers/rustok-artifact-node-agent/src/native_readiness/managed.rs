//! Local drain evidence, not authority to launch, activate, or accept traffic.

use std::time::Duration;

use rustok_modules::ModuleStaticDistributionAssignmentWorkItem;
use rustok_runtime::NativeRoleProbeSnapshot;
use tokio::{process::Child, time::timeout};
use uuid::Uuid;

use super::{ListeningSocket, exact_listener};

mod control_pipe;
mod first_install;
mod ingress;
pub use first_install::{ManagedFirstInstall, ManagedFirstInstallTermination, PlannedDrainOutcome};
mod launch;
pub use launch::{
    ManagedSuccessorBoot, NativeIngressExchange, NativeRecoveryExit, NativeRecoveryIngress,
    NativeSuccessorBootConfig, NativeSuccessorIngress, NativeSuccessorLaunch,
};
mod report;
pub use report::{
    NativeDrainRecordContext, NativeDrainReporter, NativePlannedDrain, NativeRecoveryDrainClient,
    NativeRecoveryDrainPlan,
};

/// A failed handoff cannot keep either independently timed gate open.
fn publish_local_deadline(
    ingress: &ingress::LocalIngress,
    control: &control_pipe::ControlPipe,
    deadline: tokio::time::Instant,
) -> Result<(), String> {
    if let Err(error) = control.replace_live_deadline(deadline) {
        control.withdraw();
        ingress.withdraw();
        return Err(error);
    }
    if let Err(error) = ingress.replace_live_deadline(deadline) {
        control.withdraw();
        ingress.withdraw();
        return Err(error);
    }
    Ok(())
}

/// Holds the exact serving child and prevents its handle being substituted
/// between verification, the shutdown request and exit observation.
pub struct ManagedNativeDrain<'a> {
    snapshot: &'a NativeRoleProbeSnapshot,
    child: &'a mut Child,
    listener: ListeningSocket,
    port: u16,
    requested: bool,
    settlement_failed: bool,
}

/// Non-durable local process evidence. The rollout owner still decides
/// whether to admit a successor using its own assignment and lease.
#[derive(Debug)]
pub struct ManagedNativeExit {
    pid: u32,
    operation_id: Uuid,
    role: String,
    artifact_digest: String,
}

impl ManagedNativeExit {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn artifact_digest(&self) -> &str {
        &self.artifact_digest
    }

    /// Correlate local exit evidence with the owner's exact predecessor.
    /// Equal bytes from a different rollout are not evidence. This is not
    /// permission to drain or launch and does not verify assignment liveness.
    pub fn matches_assignment_predecessor(
        &self,
        work: &ModuleStaticDistributionAssignmentWorkItem,
        local_node_id: Uuid,
    ) -> bool {
        !local_node_id.is_nil()
            && !self.operation_id.is_nil()
            && !work.rollout.rollout_id.is_nil()
            && work.rollout.rollout_id != self.operation_id
            && work.rollout.predecessor_rollout_id == Some(self.operation_id)
            && work.assignment.node_id == local_node_id.to_string()
            && work.assignment.role.as_str() == self.role
            && work.assignment.predecessor_artifact_digest.as_deref()
                == Some(self.artifact_digest.as_str())
    }
}

impl<'a> ManagedNativeDrain<'a> {
    /// The caller started the verified child in managed mode and retained
    /// its piped stdin. A foreign listener or missing pipe is rejected.
    pub async fn track(
        snapshot: &'a NativeRoleProbeSnapshot,
        child: &'a mut Child,
        port: u16,
    ) -> Result<Self, String> {
        if child.stdin.is_none() || port == 0 {
            return Err("managed drain requires a private control pipe and loopback port".into());
        }
        let listener = exact_listener(child, snapshot, port).await?;
        crate::native_process::validate_drain_child(child)
            .map_err(|_| "managed drain requires its own native process group")?;
        Ok(Self {
            snapshot,
            child,
            listener,
            port,
            requested: false,
            settlement_failed: false,
        })
    }

    /// Close the parent's pipe exactly once and wait for the same OS child.
    /// A deadline or cancellation leaves the guard in place for another wait.
    /// Neither a timeout nor a nonzero exit is evidence of clean drain.
    pub async fn drain(&mut self, limit: Duration) -> Result<ManagedNativeExit, String> {
        if limit.is_zero() {
            return Err("managed drain requires a positive deadline".into());
        }
        self.drain_with_authority(limit, || true).await
    }

    /// Planned dispatch authority is sampled after the last listener IO,
    /// immediately before EOF. Expiry cannot produce a planned receipt.
    async fn drain_with_authority(
        &mut self,
        limit: Duration,
        authorize: impl FnOnce() -> bool,
    ) -> Result<ManagedNativeExit, String> {
        timeout(limit, self.drain_inner(authorize))
            .await
            .map_err(|_| "managed child did not exit before the drain deadline".to_string())?
    }

    async fn drain_inner(
        &mut self,
        authorize: impl FnOnce() -> bool,
    ) -> Result<ManagedNativeExit, String> {
        if !self.requested {
            if exact_listener(self.child, self.snapshot, self.port).await? != self.listener {
                return Err("managed listener changed before drain".into());
            }
            crate::native_process::validate_drain_child(self.child)
                .map_err(|_| "managed process group changed before EOF")?;
            if !authorize() {
                return Err("managed drain dispatch expired before EOF".into());
            }
            let pipe = self
                .child
                .stdin
                .take()
                .ok_or("managed child no longer has its control pipe")?;
            drop(pipe);
            self.requested = true;
        }

        if self.settlement_failed {
            return Err(
                "managed child termination previously failed; no clean drain receipt".into(),
            );
        }
        let status = match crate::native_process::wait_clean_child(self.child).await {
            Ok(status) => status,
            Err(error) => {
                self.settlement_failed = true;
                let detail = error.to_string();
                let stopped = crate::native_process::terminate_raw_child(self.child).await;
                return Err(if stopped.is_ok() {
                    format!(
                        "could not confirm clean managed child exit: {detail}; forced cleanup completed"
                    )
                } else {
                    format!(
                        "could not confirm clean managed child exit: {detail}; forced cleanup unconfirmed"
                    )
                });
            }
        };
        if !status.success() {
            self.settlement_failed = true;
            return Err("managed child exited without confirming clean drain".into());
        }
        Ok(ManagedNativeExit {
            pid: self.listener.pid,
            operation_id: self.snapshot.operation_id(),
            role: self.snapshot.role().to_owned(),
            artifact_digest: self.snapshot.artifact_digest().to_owned(),
        })
    }
}

impl Drop for ManagedNativeDrain<'_> {
    fn drop(&mut self) {
        if self.requested && self.child.id().is_some() {
            crate::native_process::signal_abandoned_child(self.child);
        }
    }
}

#[cfg(test)]
mod tests;
