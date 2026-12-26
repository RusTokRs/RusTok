//! Owner-only Recovery serving rehearsal. All launch, worker, traffic and
//! ingress receipts pass through the real owner gates; no runtime or mTLS
//! delivery is simulated as a production cutover.
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, TransactionTrait};
use serde::Serialize;

use super::super::*;

#[derive(Default)]
struct RecoveryAuthority(Mutex<Option<(&'static str, String)>>);

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied("fixture approval absent".into())
}

impl RecoveryAuthority {
    fn approve(&self, domain: &'static str, value: &impl Serialize) {
        *self.0.lock().unwrap() = Some((domain, digest_json(value).unwrap()));
    }

    fn check(
        &self,
        domain: &'static str,
        value: &impl Serialize,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        let expected = (domain, digest_json(value).map_err(promotion_error)?);
        if self.0.lock().unwrap().as_ref() == Some(&expected) {
            Ok(())
        } else {
            Err(denied())
        }
    }
}

#[async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for RecoveryAuthority {
    async fn authorize_native_recovery_launch_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeLaunchAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        self.check("launch", command)
    }

    async fn authorize_native_recovery_worker_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeWorkerAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        self.check("workers", command)
    }

    async fn authorize_native_recovery_traffic_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeTrafficAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        self.check("traffic", command)
    }

    async fn authorize_native_recovery_ingress_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeIngressAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        self.check("ingress", command)
    }

    async fn authorize_native_recovery_serving_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeServingAuthorizationCommand,
        plan: &str,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        self.check("serving", &(command, plan))
    }

    async fn authorize_native_recovery_activation_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeActivationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        self.check("activation", command)
    }

    async fn authorize_request(
        &self,
        _: &DatabaseTransaction,
        _: &ModuleStaticDistributionRolloutRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }

    async fn authorize_report(
        &self,
        _: &DatabaseTransaction,
        _: &ModuleStaticDistributionAssignmentReport,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }

    async fn authorize_assignment_claim(
        &self,
        _: &DatabaseTransaction,
        _: &ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }

    async fn authorize_assignment_heartbeat(
        &self,
        _: &DatabaseTransaction,
        _: &ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }

    async fn authorize_recovery(
        &self,
        _: &DatabaseTransaction,
        _: &ModuleStaticDistributionRecoveryRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }
}

fn digest(value: char) -> String {
    format!("sha256:{}", value.to_string().repeat(64))
}

fn context(operator: &ModuleCommandContext) -> ModuleCommandContext {
    ModuleCommandContext {
        idempotency_key: Uuid::new_v4(),
        ..operator.clone()
    }
}

async fn now(db: &DatabaseConnection) -> chrono::DateTime<Utc> {
    let tx = db.begin().await.unwrap();
    let now = rollout_lease_database_now(&tx).await.unwrap();
    tx.commit().await.unwrap();
    now
}

pub(super) async fn verify_recovery_serving_lease(
    db: &DatabaseConnection,
    operator: &ModuleCommandContext,
    plan: &ModuleStaticNativeLaunchPlan,
    rollout_id: Uuid,
    node: &str,
    executor_id: Uuid,
) {
    let heads = load_rollout_state(db, false).await.unwrap();
    let release = load_release_state(db, false).await.unwrap();
    let target_release_id = plan.candidate.distribution_release_id;
    let events = super::CapturingEventWriter::default();
    let owner = SeaOrmModuleStaticDistributionRolloutService {
        db: db.clone(),
        authorizer: RecoveryAuthority::default(),
        topology: (),
        infrastructure: ControlPlaneInfrastructure::default()
            .with_transactional_event_writer(Arc::new(events.clone())),
    };
    let executor = SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
        db.clone(),
        ControlPlaneInfrastructure::default(),
    );
    let launch = ModuleStaticNativeLaunchAuthorizationCommand {
        rollout_id,
        node_id: node.into(),
        expected_launch_plan_digest: plan.launch_plan_digest.clone(),
        signed_evidence_digest: digest('a'),
        expires_at: now(db).await + chrono::Duration::seconds(45),
        context: context(operator),
    };
    owner.authorizer.approve("launch", &launch);
    owner
        .authorize_native_recovery_launch(launch.clone())
        .await
        .unwrap();
    let claim = ModuleStaticNativeLaunchClaimCommand {
        rollout_id,
        signed_evidence_digest: launch.signed_evidence_digest.clone(),
        dispatch_key: Uuid::new_v4(),
        node_id: node.into(),
        actor_id: executor_id,
    };
    let dispatch = executor
        .claim_native_recovery_launch(claim.clone())
        .await
        .unwrap()
        .unwrap();
    let boot = record_native_recovery_launch_boot(
        db,
        ModuleStaticNativeLaunchBootCommand {
            rollout_id,
            node_id: node.into(),
            dispatch_key: dispatch.dispatch_key,
            signed_evidence_digest: launch.signed_evidence_digest,
            process_id: 142,
        },
        |current| {
            assert_eq!(current, plan);
            Ok(())
        },
    )
    .await
    .unwrap();

    let workers = owner
        .inspect_native_recovery_worker_plan(&boot)
        .await
        .unwrap();
    let worker = ModuleStaticNativeWorkerAuthorizationCommand {
        boot: boot.clone(),
        expected_plan_digest: workers.plan_digest,
        worker_evidence_digest: digest('b'),
        expires_at: now(db).await + chrono::Duration::seconds(25),
        context: context(operator),
    };
    owner.authorizer.approve("workers", &worker);
    owner
        .authorize_native_recovery_workers(worker.clone())
        .await
        .unwrap();
    let worker_key = worker.context.idempotency_key;
    consume_native_recovery_worker_admission(
        db,
        ModuleStaticNativeWorkerConsumeCommand {
            boot: boot.clone(),
            admission_key: worker_key,
            worker_evidence_digest: worker.worker_evidence_digest,
        },
        |_| Ok(()),
    )
    .await
    .unwrap();

    let readiness = ModuleStaticNativeReadinessObservation {
        boot: boot.clone(),
        worker_admission_key: worker_key,
        loopback_port: 5160,
        checked_at: now(db).await,
        status: ModuleStaticNativeReadinessStatus::Ok,
        response_digest: digest('c'),
    };
    let traffic_plan = owner
        .inspect_native_recovery_traffic_plan(&readiness)
        .await
        .unwrap();
    let traffic = ModuleStaticNativeTrafficAuthorizationCommand {
        expected_plan_digest: traffic_plan.plan_digest,
        readiness,
        attestation_digest: digest('d'),
        expires_at: now(db).await + chrono::Duration::seconds(9),
        context: context(operator),
    };
    owner.authorizer.approve("traffic", &traffic);
    owner
        .authorize_native_recovery_traffic(traffic.clone())
        .await
        .unwrap();
    let traffic_command = ModuleStaticNativeTrafficCommand {
        boot: boot.clone(),
        worker_admission_key: worker_key,
        decision_key: traffic.context.idempotency_key,
        attestation_digest: traffic.attestation_digest,
        loopback_port: 5160,
    };
    let window = consume_native_recovery_traffic(db, &traffic_command)
        .await
        .unwrap();
    let ingress_request = ModuleStaticNativeIngressRequest {
        traffic: traffic_command.clone(),
        ingress_port: 5161,
        traffic_expires_at: window.expires_at,
    };
    let ingress_plan = owner
        .inspect_native_recovery_ingress_plan(&ingress_request)
        .await
        .unwrap();
    let ingress = ModuleStaticNativeIngressAuthorizationCommand {
        traffic: traffic_command.clone(),
        ingress_port: ingress_request.ingress_port,
        expected_plan_digest: ingress_plan.plan_digest,
        evidence_digest: digest('e'),
        expires_at: window.expires_at,
        context: context(operator),
    };
    owner.authorizer.approve("ingress", &ingress);
    owner
        .authorize_native_recovery_ingress(ingress.clone(), window.expires_at)
        .await
        .unwrap();
    let claim = ModuleStaticNativeIngressClaimCommand {
        rollout_id,
        publication_key: ingress.context.idempotency_key,
        dispatch_key: Uuid::new_v4(),
        node_id: node.into(),
        actor_id: executor_id,
    };
    let bridge = executor
        .claim_native_recovery_ingress(claim.clone())
        .await
        .unwrap()
        .unwrap();
    let mut observation = ModuleStaticNativeIngressObservation {
        rollout_id,
        publication_key: bridge.publication_key,
        dispatch_key: bridge.dispatch_key,
        process_id: boot.process_id,
        ingress_port: bridge.ingress_port,
        backend_port: bridge.backend_port,
        checked_at: now(db).await,
        readiness_status: ModuleStaticNativeReadinessStatus::Ok,
        serving_body_digest: digest('a'),
        readiness_body_digest: digest('b'),
    };
    let receipt = executor
        .record_native_recovery_ingress(ModuleStaticNativeIngressObservationCommand {
            node_id: node.into(),
            actor_id: executor_id,
            observation: observation.clone(),
        })
        .await
        .unwrap();

    let plan = inspect_native_recovery_cutover(db, &receipt, node)
        .await
        .unwrap();
    assert_eq!(plan.boot, boot);
    assert!(
        owner
            .inspect_native_serving_plan(&receipt, node)
            .await
            .is_err()
    );
    let command = ModuleStaticNativeServingAuthorizationCommand {
        ingress: receipt,
        executor_id,
        node_id: node.into(),
        evidence_digest: digest('f'),
        authorized_until: now(db).await + chrono::Duration::seconds(20),
        context: context(operator),
    };
    assert!(
        owner
            .authorize_native_recovery_serving(command.clone(), &plan.plan_digest)
            .await
            .is_err()
    );

    let wrong_plan = digest('0');
    owner
        .authorizer
        .approve("serving", &(&command, wrong_plan.as_str()));
    assert!(matches!(
        owner
            .authorize_native_recovery_serving(command.clone(), &wrong_plan)
            .await,
        Err(ModuleStaticDistributionRolloutError::StaleRollout)
    ));
    owner
        .authorizer
        .approve("serving", &(&command, plan.plan_digest.as_str()));
    assert!(
        owner
            .authorize_native_serving(command.clone())
            .await
            .is_err()
    );
    let first = owner
        .authorize_native_recovery_serving(command.clone(), &plan.plan_digest)
        .await
        .unwrap();
    assert_eq!(first.generation, 1);
    assert_eq!(first.bridge.boot, boot);
    assert!(
        owner
            .inspect_native_recovery_activation(rollout_id, first.lease_key)
            .await
            .is_err()
    );
    assert_eq!(
        owner
            .authorize_native_recovery_serving(command.clone(), &plan.plan_digest)
            .await
            .unwrap(),
        first
    );
    let mut changed = command.clone();
    changed.context.idempotency_key = Uuid::new_v4();
    owner
        .authorizer
        .approve("serving", &(&changed, plan.plan_digest.as_str()));
    assert!(
        owner
            .authorize_native_recovery_serving(changed, &plan.plan_digest)
            .await
            .is_err()
    );

    let read = ModuleStaticNativeServingReadCommand {
        rollout_id,
        lease_key: first.lease_key,
        node_id: node.into(),
        executor_id,
    };
    assert!(executor.read_native_serving(read.clone()).await.is_err());
    assert!(
        executor
            .read_native_recovery_serving(ModuleStaticNativeServingReadCommand {
                executor_id: Uuid::new_v4(),
                ..read.clone()
            })
            .await
            .is_err()
    );
    assert_eq!(
        executor
            .read_native_recovery_serving(read.clone())
            .await
            .unwrap()
            .generation,
        1
    );
    assert!(
        verify_native_recovery_serving_lease(db, &boot, bridge.backend_port, first.lease_key)
            .await
            .is_err()
    );
    observation.checked_at = now(db).await;
    let mut renewal = ModuleStaticNativeServingRenewCommand {
        lease_key: first.lease_key,
        expected_generation: 1,
        observation,
        node_id: node.into(),
        executor_id,
    };
    assert!(
        executor
            .renew_native_recovery_serving(renewal.clone())
            .await
            .is_err()
    );
    assert!(
        confirm_native_serving_continuity(db, &traffic_command, first.lease_key)
            .await
            .is_err()
    );
    assert!(
        confirm_native_recovery_serving_continuity(
            db,
            &ModuleStaticNativeTrafficCommand {
                decision_key: Uuid::new_v4(),
                ..traffic_command.clone()
            },
            first.lease_key
        )
        .await
        .is_err()
    );
    let adopted = confirm_native_recovery_serving_continuity(db, &traffic_command, first.lease_key)
        .await
        .unwrap();
    assert_eq!(adopted.generation, 1);
    assert_eq!(adopted.expires_at, first.expires_at);
    assert!(
        verify_native_serving_lease(db, &boot, bridge.backend_port, first.lease_key)
            .await
            .is_err()
    );
    assert_eq!(
        verify_native_recovery_serving_lease(db, &boot, bridge.backend_port, first.lease_key)
            .await
            .unwrap()
            .generation,
        1
    );

    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    renewal.observation.checked_at = now(db).await;
    assert!(
        executor
            .renew_native_serving(renewal.clone())
            .await
            .is_err()
    );
    let mut degraded = renewal.clone();
    degraded.observation.readiness_status = ModuleStaticNativeReadinessStatus::Degraded;
    assert!(
        executor
            .renew_native_recovery_serving(degraded)
            .await
            .is_err()
    );
    let mut renewed = executor
        .renew_native_recovery_serving(renewal.clone())
        .await
        .unwrap();
    assert_eq!(renewed.generation, 2);
    assert!(renewed.expires_at > first.expires_at);
    assert!(
        executor
            .renew_native_recovery_serving(renewal.clone())
            .await
            .is_err()
    );
    // Acknowledged Recovery continuity may cross the temporary ingress
    // deadline only through successive exact generations of its own lease.
    // Keep each five-second window live while sampling the real DB clock.
    for _ in 0..6 {
        if now(db).await >= window.expires_at {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        renewal.expected_generation = renewed.generation;
        renewal.observation.checked_at = now(db).await;
        renewed = executor
            .renew_native_recovery_serving(renewal.clone())
            .await
            .unwrap();
    }
    assert!(now(db).await >= window.expires_at);
    assert!(
        revalidate_native_recovery_traffic(db, &traffic_command)
            .await
            .is_err()
    );
    assert_eq!(
        verify_native_recovery_serving_lease(db, &boot, bridge.backend_port, first.lease_key)
            .await
            .unwrap()
            .generation,
        renewed.generation
    );
    assert!(
        owner
            .inspect_native_activation(rollout_id, first.lease_key)
            .await
            .is_err()
    );
    assert_eq!(load_rollout_state(db, false).await.unwrap(), heads);
    assert_eq!(load_release_state(db, false).await.unwrap(), release);
    assert_eq!(
        load_rollout(db, rollout_id, false).await.unwrap().status,
        ModuleStaticDistributionRolloutStatus::Preparing
    );

    let activation = owner
        .inspect_native_recovery_activation(rollout_id, first.lease_key)
        .await
        .unwrap();
    assert_eq!(activation.lease.generation, renewed.generation);
    let activation = ModuleStaticNativeActivationCommand {
        rollout_id,
        lease_key: first.lease_key,
        expected_generation: renewed.generation,
        node_id: node.into(),
        artifact_digest: boot.artifact_digest.clone(),
        expires_at: renewed.expires_at,
        expected_observation_digest: activation.observation_digest,
        allow_degraded: false,
        context: context(operator),
    };
    assert!(
        owner
            .activate_native_recovery_serving(activation.clone())
            .await
            .is_err()
    );
    let mut stale = activation.clone();
    stale.expected_generation += 1;
    owner.authorizer.approve("activation", &stale);
    assert!(matches!(
        owner.activate_native_recovery_serving(stale).await,
        Err(ModuleStaticDistributionRolloutError::StaleRollout)
    ));
    let mut degraded = activation.clone();
    degraded.allow_degraded = true;
    owner.authorizer.approve("activation", &degraded);
    assert!(
        owner
            .activate_native_recovery_serving(degraded)
            .await
            .is_err()
    );
    owner.authorizer.approve("activation", &activation);
    assert!(
        owner
            .activate_native_serving(activation.clone())
            .await
            .is_err()
    );
    assert_eq!(load_rollout_state(db, false).await.unwrap(), heads);
    assert!(events.0.lock().unwrap().is_empty());
    // The owner fixture has no default transactional event table. Failure
    // to append the Recovery convergence event must undo the retained
    // release selection, observation, assignment and activation marker.
    let missing_writer = SeaOrmModuleStaticDistributionRolloutService {
        db: db.clone(),
        authorizer: RecoveryAuthority::default(),
        topology: (),
        infrastructure: ControlPlaneInfrastructure::default(),
    };
    missing_writer.authorizer.approve("activation", &activation);
    assert!(matches!(
        missing_writer
            .activate_native_recovery_serving(activation.clone())
            .await,
        Err(ModuleStaticDistributionRolloutError::Store(_))
    ));
    assert_eq!(load_rollout_state(db, false).await.unwrap(), heads);
    assert_eq!(load_release_state(db, false).await.unwrap(), release);
    assert_eq!(
        load_rollout(db, rollout_id, false).await.unwrap().status,
        ModuleStaticDistributionRolloutStatus::Preparing
    );
    let tx = db.begin().await.unwrap();
    assert!(
        super::super::native_activation::load_native_activation(&tx, rollout_id)
            .await
            .unwrap()
            .is_none()
    );
    tx.commit().await.unwrap();
    let activated = owner
        .activate_native_recovery_serving(activation.clone())
        .await
        .unwrap();
    assert!(activated.created);
    assert_eq!(activated.activation_generation, renewed.generation);
    assert_eq!(activated.rollout_state_revision, heads.revision + 1);
    assert_eq!(activated.release_state_revision, release.revision + 1);
    let mut altered = activation.clone();
    altered.context.actor_id = Uuid::new_v4();
    owner.authorizer.approve("activation", &altered);
    assert!(matches!(
        owner.activate_native_recovery_serving(altered).await,
        Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
    ));
    owner.authorizer.approve("activation", &activation);
    assert_eq!(
        owner
            .activate_native_recovery_serving(activation)
            .await
            .unwrap(),
        ModuleStaticNativeActivationReceipt {
            created: false,
            ..activated
        }
    );
    let converged = load_rollout_state(db, false).await.unwrap();
    assert_eq!(converged.converged_id(), Some(rollout_id));
    let current_release = load_release_state(db, false).await.unwrap();
    assert_eq!(current_release.active_release_id, Some(target_release_id));
    assert_eq!(
        load_rollout(db, heads.observed_id.unwrap(), false)
            .await
            .unwrap()
            .status,
        ModuleStaticDistributionRolloutStatus::Superseded
    );
    let current_rollout = load_rollout(db, rollout_id, false).await.unwrap();
    assert_eq!(
        current_rollout.assignments[0].phase,
        ModuleReconciliationPhase::Active
    );
    {
        let captured = events.0.lock().unwrap();
        assert_eq!(captured.len(), 3);
        assert!(
            matches!(&captured[0].event, DomainEvent::ModuleStaticDistributionRecoveryConverged { rollout_id: id, target_release_id: target, .. } if *id == rollout_id && *target == target_release_id)
        );
    }
    let tx = db.begin().await.unwrap();
    assert!(
        super::super::native_activation::has_current_activation_or_legacy_observation(
            &tx,
            &current_rollout,
            converged,
            current_release
        )
        .await
        .unwrap()
    );
    tx.commit().await.unwrap();
    assert!(executor.read_native_serving(read.clone()).await.is_err());
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    renewal.expected_generation = renewed.generation;
    renewal.observation.checked_at = now(db).await;
    let after = executor
        .renew_native_recovery_serving(renewal)
        .await
        .unwrap();
    assert_eq!(after.generation, renewed.generation + 1);
    assert_eq!(
        verify_native_recovery_serving_lease(db, &boot, bridge.backend_port, first.lease_key)
            .await
            .unwrap()
            .generation,
        after.generation
    );

    // PostgreSQL's test journal is disposable and synthetic. A new journal
    // fact cannot silently extend authority to a different schema history.
    if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        db.execute_unprepared(
            "INSERT INTO public.seaql_migrations VALUES ('fixture_changed_after_recovery', 2)",
        )
        .await
        .unwrap();
        assert!(
            executor
                .read_native_recovery_serving(read.clone())
                .await
                .is_err()
        );
        assert!(
            verify_native_recovery_serving_lease(db, &boot, bridge.backend_port, first.lease_key)
                .await
                .is_err()
        );
    }

    crate::SeaOrmSecurityEpochStore::advance(db, "revoke Recovery serving fixture", Utc::now())
        .await
        .unwrap();
    assert!(executor.read_native_recovery_serving(read).await.is_err());
    assert!(
        verify_native_recovery_serving_lease(db, &boot, bridge.backend_port, first.lease_key)
            .await
            .is_err()
    );
}
