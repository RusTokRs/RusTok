use super::*;

fn rollout(agent: Uuid) -> ModuleStaticDistributionRollout {
    let work = crate::native_preparer::test_work(agent, b"core");
    let identity = work.rollout;
    ModuleStaticDistributionRollout {
        rollout_id: identity.rollout_id,
        predecessor_rollout_id: None,
        distribution_release_id: identity.distribution_release_id,
        transition_kind: ModuleStaticDistributionTransitionKind::Update,
        rollout_revision: identity.rollout_revision,
        distribution_release_revision: identity.distribution_release_revision,
        release_state_revision_at_request: 1,
        composition_revision: identity.composition_revision,
        composition_digest: identity.composition_digest,
        bundle_reference: identity.bundle_reference,
        bundle_root_digest: identity.bundle_root_digest,
        role_set_digest: identity.role_set_digest,
        executor_mode: identity.executor_mode,
        topology_reference: "topology:test".into(),
        topology_digest: identity.policy_revision.clone(),
        policy_revision: identity.policy_revision,
        target_assignment_count: 1,
        status: identity.status,
        requested_by: Uuid::new_v4(),
        failure: None,
        assignments: vec![work.assignment],
    }
}

#[test]
fn request_binds_exact_owner_snapshots_and_keeps_the_retry_key() {
    let node = Uuid::new_v4();
    let mut old = rollout(node);
    old.status = ModuleStaticDistributionRolloutStatus::Converged;
    old.assignments[0].phase = ModuleReconciliationPhase::Active;
    old.assignments[0].observation_revision = 6;
    let mut next = rollout(node);
    next.predecessor_rollout_id = Some(old.rollout_id);
    next.assignments[0].phase = ModuleReconciliationPhase::Prepared;
    next.assignments[0].observation_revision = 2;
    let digest = old.assignments[0].candidate_artifact_digest.clone();
    next.assignments[0].predecessor_artifact_digest = Some(digest.clone());
    let observed = ManagedNativeExit {
        operation_id: old.rollout_id,
        role: "monolith".into(),
        artifact_digest: digest,
        pid: 42,
    };
    let context = NativeDrainRecordContext {
        expected_rollout_state_revision: 9,
        idempotency_key: Uuid::new_v4(),
        trace_id: "native-test".into(),
        correlation_id: Uuid::new_v4(),
    };
    let request = request_for_exit(&observed, &next, &old, node, &context).unwrap();
    assert_eq!(request.predecessor_pid, 42);
    assert_eq!(request.candidate_observation_revision, 2);
    assert_eq!(request.predecessor_observation_revision, 6);
    assert_eq!(request.idempotency_key, context.idempotency_key.to_string());
    assert_eq!(
        request,
        request_for_exit(&observed, &next, &old, node, &context).unwrap()
    );
    assert!(request_for_exit(&observed, &next, &old, Uuid::new_v4(), &context).is_err());
    let mut stale = old.clone();
    stale.rollout_id = Uuid::new_v4();
    next.predecessor_rollout_id = Some(stale.rollout_id);
    assert!(request_for_exit(&observed, &next, &stale, node, &context).is_err());
}

#[test]
fn planned_drain_requires_the_retained_active_assignment_and_prepared_successor() {
    let node = Uuid::new_v4();
    let mut old = rollout(node);
    old.status = ModuleStaticDistributionRolloutStatus::Converged;
    old.assignments[0].phase = ModuleReconciliationPhase::Active;
    old.assignments[0].observation_revision = 3;
    let mut next = rollout(node);
    next.rollout_revision = old.rollout_revision + 1;
    next.predecessor_rollout_id = Some(old.rollout_id);
    next.assignments[0].phase = ModuleReconciliationPhase::Prepared;
    next.assignments[0].observation_revision = 1;
    next.assignments[0].predecessor_artifact_digest =
        Some(old.assignments[0].candidate_artifact_digest.clone());
    let mut context = NativeDrainRecordContext {
        expected_rollout_state_revision: 4,
        idempotency_key: Uuid::new_v4(),
        trace_id: "planned-drain-test".into(),
        correlation_id: Uuid::new_v4(),
    };
    let mut active = crate::native_preparer::test_work(node, b"core");
    active.rollout.rollout_id = old.rollout_id;
    active.rollout.rollout_revision = old.rollout_revision;
    active.rollout.distribution_release_id = old.distribution_release_id;
    active.rollout.distribution_release_revision = old.distribution_release_revision;
    active
        .rollout
        .bundle_root_digest
        .clone_from(&old.bundle_root_digest);
    active.assignment = old.assignments[0].clone();
    active.expected_observation_revision = 3;
    assert!(validate_plan_against(&next, &old, node, &context, &active).is_ok());

    for status in [
        ModuleStaticDistributionRolloutStatus::Failed,
        ModuleStaticDistributionRolloutStatus::Activating,
    ] {
        let mut invalid = next.clone();
        invalid.status = status;
        assert!(validate_plan_against(&invalid, &old, node, &context, &active).is_err());
    }
    let mut pending = next.clone();
    pending.assignments[0].phase = ModuleReconciliationPhase::Pending;
    assert!(validate_plan_against(&pending, &old, node, &context, &active).is_err());
    let mut other_role_bytes = next.clone();
    other_role_bytes.assignments[0].predecessor_artifact_digest =
        Some(format!("sha256:{}", "a".repeat(64)));
    assert!(validate_plan_against(&other_role_bytes, &old, node, &context, &active).is_err());
    assert!(validate_plan_against(&next, &old, Uuid::new_v4(), &context, &active).is_err());

    let mut stale_active = active.clone();
    stale_active.expected_observation_revision += 1;
    assert!(validate_plan_against(&next, &old, node, &context, &stale_active).is_err());
    let mut other_release = active.clone();
    other_release.rollout.distribution_release_id = Uuid::new_v4();
    assert!(validate_plan_against(&next, &old, node, &context, &other_release).is_err());
    context.trace_id.clear();
    assert!(validate_plan_against(&next, &old, node, &context, &active).is_err());
}

#[test]
fn dispatch_deadline_uses_the_full_round_trip_and_rejects_an_unbounded_offer() {
    let node = Uuid::new_v4();
    let clock = chrono::Utc::now();
    let mut work = ModuleStaticNativeDrainWorkItem {
        dispatch_key: Uuid::new_v4(),
        rollout_state_revision: 1,
        candidate: rollout(node),
        predecessor: rollout(node),
        issued_at: clock,
        expires_at: clock + chrono::Duration::seconds(15),
        trace_id: "dispatch-deadline-test".into(),
        correlation_id: Uuid::new_v4(),
    };
    let sent = Instant::now();
    assert_eq!(
        drain_dispatch_deadline(sent, sent + Duration::from_secs(2), &work),
        Some(sent + Duration::from_millis(14_500)),
    );
    assert!(drain_dispatch_deadline(sent, sent + Duration::from_millis(14_500), &work).is_none());
    work.expires_at = clock + chrono::Duration::seconds(16);
    assert!(drain_dispatch_deadline(sent, sent, &work).is_none());
    work.expires_at = clock;
    assert!(drain_dispatch_deadline(sent, sent, &work).is_none());
}

#[test]
fn a_receipt_for_another_node_or_identity_is_rejected() {
    let node = Uuid::new_v4();
    let candidate = Uuid::new_v4();
    let predecessor = Uuid::new_v4();
    let key = Uuid::new_v4();
    let mut receipt = ModuleStaticNativePredecessorDrainReceipt {
        rollout_id: candidate,
        predecessor_rollout_id: predecessor,
        node_id: node.to_string(),
        idempotency_key: key,
        evidence_digest: format!("sha256:{}", "a".repeat(64)),
    };
    assert!(validate_receipt(&receipt, candidate, predecessor, node, key).is_ok());
    assert!(validate_receipt(&receipt, candidate, Uuid::new_v4(), node, key).is_err());
    assert!(validate_receipt(&receipt, candidate, predecessor, Uuid::new_v4(), key).is_err());
    assert!(validate_receipt(&receipt, candidate, predecessor, node, Uuid::new_v4()).is_err());
    receipt.evidence_digest = "not-a-digest".into();
    assert!(validate_receipt(&receipt, candidate, predecessor, node, key).is_err());
}

fn recovery_dispatch_fixture() -> (
    ModuleStaticNativeRecoveryDrainWorkItem,
    ModuleStaticNativeLaunchBootReceipt,
) {
    let node = Uuid::new_v4();
    let mut old = rollout(node);
    old.status = ModuleStaticDistributionRolloutStatus::Converged;
    old.assignments[0].phase = ModuleReconciliationPhase::Active;
    let mut next = rollout(node);
    next.status = ModuleStaticDistributionRolloutStatus::Preparing;
    next.transition_kind = ModuleStaticDistributionTransitionKind::Recovery;
    next.rollout_revision = old.rollout_revision + 1;
    next.predecessor_rollout_id = Some(old.rollout_id);
    next.assignments[0].phase = ModuleReconciliationPhase::Prepared;
    next.assignments[0].candidate_artifact_digest = format!("sha256:{}", "f".repeat(64));
    old.assignments[0].predecessor_artifact_digest =
        Some(next.assignments[0].candidate_artifact_digest.clone());
    let boot = ModuleStaticNativeLaunchBootReceipt {
        rollout_id: old.rollout_id,
        node_id: node.to_string(),
        dispatch_key: Uuid::new_v4(),
        signed_evidence_digest: format!("sha256:{}", "a".repeat(64)),
        artifact_digest: old.assignments[0].candidate_artifact_digest.clone(),
        process_id: 42,
    };
    let issued = chrono::Utc::now();
    let work = ModuleStaticNativeDrainWorkItem {
        dispatch_key: Uuid::new_v4(),
        rollout_state_revision: 3,
        candidate: next,
        predecessor: old,
        issued_at: issued,
        expires_at: issued + chrono::Duration::seconds(3),
        trace_id: "recovery-dispatch-test".into(),
        correlation_id: Uuid::new_v4(),
    };
    (
        ModuleStaticNativeRecoveryDrainWorkItem {
            work,
            predecessor_pid: 42,
        },
        boot,
    )
}

#[test]
fn recovery_dispatch_must_match_the_owned_boot_and_the_retained_artifact() {
    let (recovery, boot) = recovery_dispatch_fixture();
    let key = recovery.work.dispatch_key;
    assert!(validate_recovery_drain_work(&recovery, &boot, key).is_ok());
    assert!(validate_recovery_drain_work(&recovery, &boot, Uuid::new_v4()).is_err());
    let mut invalid = recovery.clone();
    invalid.predecessor_pid += 1;
    assert!(validate_recovery_drain_work(&invalid, &boot, key).is_err());
    let mut wrong = boot.clone();
    wrong.node_id = Uuid::new_v4().to_string();
    assert!(validate_recovery_drain_work(&recovery, &wrong, key).is_err());
    wrong = boot.clone();
    wrong.artifact_digest = format!("sha256:{}", "b".repeat(64));
    assert!(validate_recovery_drain_work(&recovery, &wrong, key).is_err());
    let mut invalid = recovery.clone();
    invalid.work.candidate.assignments[0].candidate_artifact_digest =
        format!("sha256:{}", "1".repeat(64));
    assert!(validate_recovery_drain_work(&invalid, &boot, key).is_err());
    let mut invalid = recovery.clone();
    invalid.work.candidate.transition_kind = ModuleStaticDistributionTransitionKind::Update;
    assert!(validate_recovery_drain_work(&invalid, &boot, key).is_err());
}

#[test]
fn recovery_dispatch_revalidation_cannot_replace_or_extend_the_original() {
    let (work, _) = recovery_dispatch_fixture();
    let original_deadline = Instant::now() + Duration::from_secs(1);
    let mut plan = NativeRecoveryDrainPlan {
        work: work.clone(),
        deadline: original_deadline,
    };
    let mut replay = work.clone();
    replay.work.issued_at += chrono::Duration::milliseconds(300);
    assert!(
        plan.accept_revalidation(NativeRecoveryDrainPlan {
            work: replay,
            deadline: original_deadline + Duration::from_secs(1),
        })
        .is_ok()
    );
    assert_eq!(plan.deadline, original_deadline);
    let mut changed = work.clone();
    changed.work.expires_at += chrono::Duration::seconds(1);
    assert!(
        plan.accept_revalidation(NativeRecoveryDrainPlan {
            work: changed,
            deadline: original_deadline,
        })
        .is_err()
    );
    assert!(
        plan.accept_revalidation(NativeRecoveryDrainPlan {
            work,
            deadline: Instant::now(),
        })
        .is_err()
    );
}
