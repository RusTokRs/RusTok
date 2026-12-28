//! External-prebuilt publication recovery on the real registry schema.

use rustok_modules::{
    ArtifactModuleKind, ArtifactPayloadKind, ArtifactVerificationEvidence,
    MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION, MODULE_PUBLISH_BUNDLE_CONTENT_TYPE,
    ModuleArtifactDescriptor, ModuleAuthorSignatureEvidenceCommand, ModuleCommandContext,
    ModuleExternalArtifactIdentity, ModuleExternalPrebuiltStageCommand,
    ModuleExternalSourceEvidence, ModuleGovernanceActorContext, ModuleGovernanceAutomatedCheck,
    ModuleGovernanceError, ModuleGovernancePublishRequestNextAction,
    ModulePlatformAdmissionCommand, ModulePublicationArtifactOrigin,
    ModulePublishArtifactAttachCommand, ModulePublishRequestCreateCommand,
    ModuleValidationJobClaimCommand, ModuleValidationJobClaimIdentity,
    ModuleValidationJobEnqueueCommand, ModuleValidationJobResultCommand,
    ModuleValidationJobResultOutcome, OciArtifactReference, SeaOrmModuleGovernanceService,
    TrustEvidenceKind, TrustEvidenceReference, canonical_artifact_descriptor_digest,
};
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait};
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn stage_digest(marker: char) -> String {
    format!("sha256:{}", marker.to_string().repeat(64))
}

#[tokio::test]
async fn sqlite_external_admission_crash_requires_fresh_review_and_claim() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    verify_external_admission_crash_recovery(db).await;
}

#[tokio::test]
#[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL with CREATE DATABASE privileges"]
async fn postgres_external_admission_crash_requires_fresh_review_and_claim() {
    use rustok_test_utils::{
        postgres_fixture::with_postgres_database, unique_postgres_database_name,
    };
    let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
    let name = unique_postgres_database_name("external_admission_crash");
    with_postgres_database(&url, &name, |fixture| async move {
        verify_external_admission_crash_recovery(fixture.connection()).await;
        Ok::<(), sea_orm::DbErr>(())
    })
    .await
    .unwrap();
}

async fn verify_external_admission_crash_recovery(db: sea_orm::DatabaseConnection) {
    use ModuleGovernancePublishRequestNextAction as Action;
    use sea_orm_migration::prelude::SchemaManager;

    let backend = db.get_database_backend();
    // Exercise the actual registry migration chain, rather than replacing the
    // admission/claim guards with a permissive hand-written test schema.
    for migration in rustok_modules::migrations::migrations()
        .into_iter()
        .filter(|migration| {
            let name = migration.name();
            (name.contains("registry") && !name.contains("storage_principal"))
                || name.contains("publication_receipt_revision")
                || name.contains("author_signature_attachment_witness")
                || name.contains("000001_module_artifact_installations")
                || name.contains("000008_module_artifact_deactivation_operations")
        })
    {
        let result = if migration.use_transaction() == Some(true) {
            let tx = db.begin().await.unwrap();
            let result = migration.up(&SchemaManager::new(&tx)).await;
            if result.is_ok() {
                tx.commit().await.unwrap();
            }
            result
        } else {
            migration.up(&SchemaManager::new(&db)).await
        };
        result.unwrap_or_else(|error| panic!("migration {}: {error}", migration.name()));
    }
    let author_id = Uuid::new_v4();
    let author = serde_json::json!({"kind":"user","id":author_id});
    let manager_id = Uuid::new_v4();
    let manager = serde_json::json!({"kind":"user","id":manager_id});
    let ctx = |actor_id| ModuleCommandContext {
        actor_id,
        tenant_id: None,
        trace_id: "test:external-admission-crash".into(),
        correlation_id: Uuid::new_v4(),
        idempotency_key: Uuid::new_v4(),
    };
    let owner = SeaOrmModuleGovernanceService::new(db.clone());
    let request_id = owner
        .create_publish_request(ModulePublishRequestCreateCommand {
            slug: "sample_module".into(),
            version: "1.0.0".into(),
            crate_name: "sample-module".into(),
            default_locale: "en-US".into(),
            ownership: "third_party".into(),
            trust_level: "reviewed".into(),
            license: "MIT".into(),
            entry_type: Some("sandboxed".into()),
            artifact_origin: ModulePublicationArtifactOrigin::ExternalPrebuilt,
            marketplace: serde_json::json!({"category":"utilities","tags":[]}),
            ui_packages: serde_json::json!({"admin":null,"storefront":null}),
            name: "Sample module".into(),
            description: "A publish request description long enough for policy.".into(),
            context: ctx(author_id),
            actor_principal: author.clone(),
            actor_can_manage_modules: true,
        })
        .await
        .unwrap();
    let descriptor = ModuleArtifactDescriptor {
        schema_version: MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
        slug: "sample_module".into(),
        version: "1.0.0".into(),
        payload_kind: ArtifactPayloadKind::WasmComponent,
        module_kind: ArtifactModuleKind::Optional,
        runtime_abi: "rustok:module/runtime@1".into(),
        platform_compatibility: "^0.1".into(),
        required_features: vec![],
        artifact_digest: stage_digest('e'),
        entrypoint: "main".into(),
        capabilities: vec![],
        bindings: vec![],
        dependencies: vec![],
        permissions: vec![],
        schema_documents: vec![],
        settings_schema_digest: None,
        data_schema_digest: None,
        localization_catalogs: vec![],
        ui_contributions: vec![],
        persistence_contract: None,
    };
    let identity = ModuleExternalArtifactIdentity {
        reference: OciArtifactReference {
            registry: "registry.example.com".into(),
            repository: "modules/external".into(),
            digest: stage_digest('d'),
        },
        payload_digest: stage_digest('e'),
        descriptor_digest: canonical_artifact_descriptor_digest(&descriptor),
    };
    // Owner-level test: persist exact bytes in local storage through the public
    // owner upload path. These metadata bytes and trust facts are fixtures;
    // the separately mounted worker test checks the real bundle and verifier.
    let metadata = serde_json::to_vec(&identity).unwrap();
    let checksum = hex::encode(Sha256::digest(&metadata));
    let storage_dir = tempfile::tempdir().unwrap();
    let mut storage_config = rustok_storage::StorageConfig::default();
    storage_config.bind_local_base_dir(storage_dir.path());
    let storage = rustok_storage::StorageRuntime::from_config(&storage_config)
        .await
        .unwrap();
    let attachment = owner
        .upload_publish_artifact_bytes(
            ModulePublishArtifactAttachCommand {
                request_id: request_id.clone(),
                expected_revision: 1,
                context: ctx(author_id),
                actor_principal: author.clone(),
                actor_can_manage_modules: false,
                checksum_sha256: checksum.clone(),
                artifact_size: metadata.len() as i64,
                content_type: MODULE_PUBLISH_BUNDLE_CONTENT_TYPE.into(),
            },
            &storage,
            metadata.into(),
        )
        .await
        .unwrap();
    let evidence = ArtifactVerificationEvidence {
        manifest_digest: identity.reference.digest.clone(),
        payload_digest: identity.payload_digest.clone(),
        media_type: ArtifactPayloadKind::WasmComponent
            .oci_layer_media_type()
            .into(),
        signer_identity: "fixture:external-signer".into(),
        trust_policy_revision: 3,
        capability_policy_revision: 5,
        signature_verified: true,
        provenance_verified: true,
        sbom_verified: true,
        license_policy_verified: true,
        vulnerability_policy_verified: true,
        evidence: [
            TrustEvidenceKind::Signature,
            TrustEvidenceKind::Provenance,
            TrustEvidenceKind::Sbom,
        ]
        .into_iter()
        .map(|kind| TrustEvidenceReference {
            reference: format!(
                "oci://{}/{}@{}#{}",
                identity.reference.registry,
                identity.reference.repository,
                identity.reference.digest,
                kind.as_str()
            ),
            digest: stage_digest('d'),
            kind,
        })
        .collect(),
        verified_at: chrono::Utc::now(),
    };
    let provenance = evidence
        .evidence
        .iter()
        .find(|fact| fact.kind == TrustEvidenceKind::Provenance)
        .unwrap();
    let stage = ModuleExternalPrebuiltStageCommand {
        request_id: request_id.clone(),
        expected_revision: attachment.attachment_revision,
        context: ctx(manager_id),
        artifact_digest: format!("sha256:{checksum}"),
        external_artifact: identity.clone(),
        source_evidence: ModuleExternalSourceEvidence::Reproducible {
            reference: "https://fixture.example/source.tar".into(),
            digest: stage_digest('b'),
        },
        provenance_reference: provenance.reference.clone(),
        provenance_digest: provenance.digest.clone(),
        provenance_policy_revision: "trust:3;capability:5".into(),
        quarantine_review_reference: "https://fixture.example/review".into(),
        quarantine_policy_revision: "fixture-quarantine".into(),
        quarantine_approved_by_principal: manager.clone(),
        actor_principal: manager.clone(),
        actor_can_manage_modules: true,
    };
    let staged = owner.stage_external_prebuilt(stage.clone()).await.unwrap();
    let signed = owner
        .record_author_signature_evidence(ModuleAuthorSignatureEvidenceCommand {
            request_id: request_id.clone(),
            expected_revision: staged.request_revision,
            context: ctx(author_id),
            actor_principal: author.clone(),
            actor_can_manage_modules: false,
            evidence_reference: "https://fixture.example/signature".into(),
            signature_digest_sha256: "c".repeat(64),
            signer_identity: "fixture:author".into(),
            policy_revision: "fixture:author-policy".into(),
        })
        .await
        .unwrap();
    let enqueue = |revision| ModuleValidationJobEnqueueCommand {
        request_id: request_id.clone(),
        expected_revision: revision,
        context: ctx(author_id),
        actor_principal: author.clone(),
        actor_can_manage_modules: false,
        allow_rejected_retry: false,
    };
    let queued = owner
        .enqueue_validation_job(enqueue(signed.request_revision))
        .await
        .unwrap();
    let worker = serde_json::json!({"kind":"service","id":"first-worker"});
    let job_id = queued.validation_job_id.unwrap();
    let claim = owner
        .claim_validation_job(ModuleValidationJobClaimCommand {
            validation_job_id: job_id.clone(),
            actor_principal: worker.clone(),
        })
        .await
        .unwrap()
        .unwrap()
        .work_item
        .unwrap();
    let admission = ModulePlatformAdmissionCommand {
        request_id: request_id.clone(),
        expected_revision: claim.expected_request_revision,
        stage_revision: staged.stage_revision,
        registry_id: "local".into(),
        reference: identity.reference.clone(),
        descriptor: descriptor.clone(),
        evidence: evidence.clone(),
        actor_principal: worker.clone(),
        validation_claim: Some(ModuleValidationJobClaimIdentity {
            validation_job_id: job_id.clone(),
            claim_token: claim.claim_token.clone(),
        }),
    };
    let committed = owner
        .record_platform_admission(admission.clone())
        .await
        .unwrap();
    assert!(committed.recorded);
    let mut exact_admission_replay = admission.clone();
    exact_admission_replay.expected_revision = committed.request_revision;
    let replay = owner
        .record_platform_admission(exact_admission_replay)
        .await
        .unwrap();
    assert!(!replay.recorded);
    assert_eq!(replay.evidence_id, committed.evidence_id);
    let result = ModuleValidationJobResultCommand {
        validation_job_id: job_id.clone(),
        expected_request_revision: committed.request_revision,
        claim_token: claim.claim_token,
        actor_principal: worker,
        outcome: ModuleValidationJobResultOutcome::Passed,
        warnings: vec![],
        errors: vec![],
        automated_checks: vec![ModuleGovernanceAutomatedCheck {
            key: "artifact_contract".into(),
            status: "passed".into(),
            detail: None,
        }],
    };
    let actor = ModuleGovernanceActorContext {
        principal: author.clone(),
        can_manage_modules: false,
    };
    let status = owner
        .publish_request_status_snapshot(&request_id, Some(&actor))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.next_action, Some(Action::PollStatus));
    let observed = owner
        .enqueue_validation_job(enqueue(committed.request_revision))
        .await
        .unwrap();
    assert_eq!(observed.validation_job_id.as_deref(), Some(job_id.as_str()));
    assert!(!observed.queued);

    // Simulate lost process/response after the committed admission. Advance
    // only the clock age in the disposable database, restore the original
    // guard before exercising any owner call, and leave the admission intact.
    drop(owner);
    let expiry = match backend {
        DbBackend::Postgres => {
            "UPDATE registry_validation_jobs SET started_at=clock_timestamp()-INTERVAL '16 minutes' WHERE status='running'"
        }
        DbBackend::Sqlite => {
            "UPDATE registry_validation_jobs SET started_at=datetime('now','-16 minutes') WHERE status='running'"
        }
        _ => panic!("unsupported fixture database"),
    };
    assert!(db.execute_unprepared(expiry).await.is_err());
    let tx = db.begin().await.unwrap();
    match backend {
        DbBackend::Postgres => {
            tx.execute_unprepared("ALTER TABLE registry_validation_jobs DISABLE TRIGGER registry_validation_job_claim_guard").await.unwrap();
            tx.execute_unprepared(expiry).await.unwrap();
            tx.execute_unprepared("ALTER TABLE registry_validation_jobs ENABLE TRIGGER registry_validation_job_claim_guard").await.unwrap();
        }
        DbBackend::Sqlite => {
            let guard = tx.query_one_raw(Statement::from_string(DbBackend::Sqlite, "SELECT sql FROM sqlite_master WHERE type='trigger' AND name='registry_validation_job_update_guard'")).await.unwrap().unwrap().try_get::<String>("", "sql").unwrap();
            tx.execute_unprepared("DROP TRIGGER registry_validation_job_update_guard")
                .await
                .unwrap();
            tx.execute_unprepared(expiry).await.unwrap();
            tx.execute_unprepared(&guard).await.unwrap();
        }
        _ => panic!("unsupported fixture database"),
    }
    tx.commit().await.unwrap();
    let owner = SeaOrmModuleGovernanceService::new(db.clone());
    assert!(matches!(
        owner.apply_validation_job_result(result.clone()).await,
        Err(ModuleGovernanceError::ValidationJobNotRunning(_))
    ));
    assert!(
        owner
            .record_platform_admission(admission.clone())
            .await
            .is_err()
    );
    let status = owner
        .publish_request_status_snapshot(&request_id, Some(&actor))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.request.revision, committed.request_revision);
    assert_eq!(status.next_action, Some(Action::StageExternalPrebuilt));
    assert!(
        !status
            .governance_actions
            .iter()
            .any(|action| action.key == "validate")
    );
    let lifecycle = owner
        .lifecycle_snapshot("sample_module")
        .await
        .unwrap()
        .unwrap();
    assert!(
        !lifecycle
            .governance_actions
            .iter()
            .any(|action| action.key == "validate")
    );
    assert_eq!(
        owner
            .enqueue_validation_job(enqueue(committed.request_revision))
            .await,
        Err(ModuleGovernanceError::PublishRequestMissingExternalPrebuiltStage)
    );

    let mut restage = stage;
    restage.expected_revision = committed.request_revision;
    restage.context = ctx(manager_id);
    let mut unauthorized = restage.clone();
    unauthorized.actor_can_manage_modules = false;
    assert!(owner.stage_external_prebuilt(unauthorized).await.is_err());
    let fresh_stage = owner
        .stage_external_prebuilt(restage.clone())
        .await
        .unwrap();
    assert_eq!(fresh_stage.attachment_revision, staged.attachment_revision);
    assert_ne!(fresh_stage.stage_revision, staged.stage_revision);
    assert!(
        !owner
            .stage_external_prebuilt(restage)
            .await
            .unwrap()
            .created
    );
    let status = owner
        .publish_request_status_snapshot(&request_id, Some(&actor))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.next_action, Some(Action::TriggerValidation));
    assert!(
        status
            .governance_actions
            .iter()
            .any(|action| action.key == "validate")
    );

    let lifecycle = owner
        .lifecycle_snapshot("sample_module")
        .await
        .unwrap()
        .unwrap();
    assert!(
        lifecycle
            .governance_actions
            .iter()
            .any(|action| action.key == "validate")
    );
    let retry = enqueue(fresh_stage.request_revision);
    let next = owner.enqueue_validation_job(retry.clone()).await.unwrap();
    assert!(next.queued);
    assert_eq!(owner.enqueue_validation_job(retry).await.unwrap(), next);
    let next_job = next.validation_job_id.unwrap();
    assert_ne!(next_job, job_id);
    let next_worker = serde_json::json!({"kind":"service","id":"replacement-worker"});
    let next_claim = owner
        .claim_validation_job(ModuleValidationJobClaimCommand {
            validation_job_id: next_job.clone(),
            actor_principal: next_worker.clone(),
        })
        .await
        .unwrap()
        .unwrap()
        .work_item
        .unwrap();
    let mut next_result = result.clone();
    next_result.validation_job_id = next_job.clone();
    next_result.claim_token = next_claim.claim_token.clone();
    next_result.actor_principal = next_worker.clone();
    next_result.expected_request_revision = next_claim.expected_request_revision;
    assert_eq!(
        owner.apply_validation_job_result(next_result.clone()).await,
        Err(ModuleGovernanceError::PublishRequestMissingExternalPlatformAdmission)
    );
    let mut next_admission = admission;
    next_admission.expected_revision = next_claim.expected_request_revision;
    next_admission.validation_claim = Some(ModuleValidationJobClaimIdentity {
        validation_job_id: next_job.clone(),
        claim_token: next_claim.claim_token,
    });
    next_admission.actor_principal = next_worker;
    assert!(
        owner
            .record_platform_admission(next_admission.clone())
            .await
            .is_err()
    );
    next_admission.stage_revision = fresh_stage.stage_revision;
    let recovered = owner
        .record_platform_admission(next_admission)
        .await
        .unwrap();
    assert!(recovered.recorded);
    assert_ne!(recovered.evidence_id, committed.evidence_id);
    next_result.expected_request_revision = recovered.request_revision;
    assert!(owner.apply_validation_job_result(result).await.is_err());
    assert_eq!(
        owner
            .apply_validation_job_result(next_result.clone())
            .await
            .unwrap(),
        request_id
    );
    assert_eq!(
        owner
            .apply_validation_job_result(next_result)
            .await
            .unwrap(),
        request_id
    );
    let status = owner
        .publish_request_status_snapshot(&request_id, Some(&actor))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.request.status, "approved");
    assert!(!status.approval_override_required);
    assert_eq!(status.next_action, Some(Action::FinalizePublication));
    let rows = db.query_all_raw(Statement::from_string(backend,
        "SELECT validation_job_id FROM registry_publication_evidence WHERE authority='platform_admission' ORDER BY recorded_request_revision"
    )).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].try_get::<String>("", "validation_job_id").unwrap(),
        job_id
    );
    assert_eq!(
        rows[1].try_get::<String>("", "validation_job_id").unwrap(),
        next_job
    );
    let contracts = db.query_all_raw(Statement::from_string(backend,
        "SELECT manifest_digest, payload_digest FROM registry_publish_platform_admissions ORDER BY stage_revision"
    )).await.unwrap();
    assert_eq!(contracts.len(), 2);
    for contract in contracts {
        assert_eq!(
            contract.try_get::<String>("", "manifest_digest").unwrap(),
            identity.reference.digest
        );
        assert_eq!(
            contract.try_get::<String>("", "payload_digest").unwrap(),
            identity.payload_digest
        );
    }
    let jobs = db
        .query_all_raw(Statement::from_string(
            backend,
            "SELECT status, last_error FROM registry_validation_jobs ORDER BY attempt_number",
        ))
        .await
        .unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].try_get::<String>("", "status").unwrap(), "failed");
    assert_eq!(
        jobs[0].try_get::<String>("", "last_error").unwrap(),
        "validation_worker_lease_expired"
    );
    assert_eq!(
        jobs[1].try_get::<String>("", "status").unwrap(),
        "succeeded"
    );
    let signatures = db
        .query_all_raw(Statement::from_string(
            backend,
            "SELECT id FROM registry_publication_evidence WHERE authority='author_signature'",
        ))
        .await
        .unwrap();
    assert_eq!(signatures.len(), 1);
    assert!(
        owner
            .published_artifact_contracts()
            .await
            .unwrap()
            .is_empty()
    );
}
