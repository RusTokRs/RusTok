//! Bounded successor dispatch and verified local image. The dedicated host
//! startup, worker and traffic protocols must independently consume authority.
use std::time::Duration;

use rustok_artifact_node_transport::proto::{
    ClaimSuccessorLaunchRequest, claim_successor_launch_response,
};
use rustok_modules::{
    ModuleStaticDistributionExecutorMode, ModuleStaticDistributionRolloutStatus,
    ModuleStaticNativeLaunchWorkItem, ModuleStaticNativePredecessorDrainReceipt,
};
use rustok_runtime::{
    InstanceLayout, NativeRoleProbeSnapshot, RoleMaterializationRequest,
    snapshot_native_role_for_probe,
};
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use super::super::NativeReadinessObserver;
use crate::native_lease::{REVISION, RPC_TIMEOUT, rpc_error, validate_protocol};

/// Exact launch preparation held by the executor that accepted the owner's
/// dispatch. It cannot be constructed out of a stop receipt or initial install.
#[must_use]
pub struct NativeSuccessorLaunch {
    work: ModuleStaticNativeLaunchWorkItem,
    deadline: Instant,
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

impl NativeReadinessObserver {
    /// Obtain an exact launch-only dispatch using this node's execution
    /// credential. The trusted supervisor must retain the same key across RPC
    /// retries. Absence of work or a stop receipt alone does not permit launch.
    pub async fn claim_successor_launch(
        &mut self,
        predecessor: &ModuleStaticNativePredecessorDrainReceipt,
        signed_evidence_digest: &str,
        dispatch_key: Uuid,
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
        let response = timeout_at(
            sent + RPC_TIMEOUT,
            self.controller
                .claim_successor_launch(ClaimSuccessorLaunchRequest {
                    protocol_revision: REVISION,
                    rollout_id: predecessor.rollout_id.to_string(),
                    signed_evidence_digest: signed_evidence_digest.to_owned(),
                    dispatch_key: dispatch_key.to_string(),
                }),
        )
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
        Ok(Some(NativeSuccessorLaunch { work, deadline }))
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
            .claim_successor_launch(
                &grant.work.drain_receipt,
                &grant.work.signed_evidence_digest,
                grant.work.dispatch_key,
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
