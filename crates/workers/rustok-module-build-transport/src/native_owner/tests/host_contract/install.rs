//! Actual owner installation preflight after the independent builder grant
//! has been withdrawn. Local signed fixture only, no deployment mutation.
use super::*;
use rustok_runtime::{
    InstanceLayout, InstancePlacement, prepare_instance_layout, verified_native_cache_entry,
};
use sea_orm::{DbBackend, Statement, TransactionTrait};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) async fn check_install(
    db: &DatabaseConnection,
    cas: &Path,
    assignment: &NativeOwnerAssignment,
    admitted: &NativeOwnerAdmissionReceipt,
    verifier: Arc<Verifier>,
    _expected_composition_match: bool,
) {
    let make_service = || {
        ModuleControlPlane::new(db.clone()).native_release_installation(
            verifier.clone(),
            CasArchiveStore::new(cas.to_owned()).unwrap(),
        )
    };
    let service = make_service();
    let registry = NativeReleaseInstallRegistry::new(db.clone());
    let request = NativeReleaseInstallRequest {
        context: ModuleCommandContext {
            actor_id: Uuid::new_v4(),
            tenant_id: None,
            trace_id: "independent-install-review".into(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        build_id: admitted.request.build_id,
        admission_id: admitted.request.release_request_id,
        target_id: Uuid::new_v4(),
        expected_payload_digest: admitted.payload_digest.clone(),
    };
    assert!(matches!(
        service.prepare(request.clone()).await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let grant = NativeReleaseInstallGrant {
        request: request.clone(),
        authority: assignment.identity.authority.clone(),
        expires_at_ms: now + 60_000,
    };
    let mut wrong = grant.clone();
    wrong.expires_at_ms = now - 1;
    assert!(registry.approve(wrong).await.is_err());
    let mut wrong = grant.clone();
    wrong.request.expected_payload_digest = sha2_local::digest(b"other bundle");
    assert!(registry.approve(wrong).await.is_err());
    let mut wrong = grant.clone();
    wrong.authority.reviewer_identity = "wrong independent review".into();
    assert!(registry.approve(wrong).await.is_err());
    assert!(registry.approve(grant.clone()).await.unwrap());
    assert!(registry.approve(grant.clone()).await.unwrap());
    let mut wrong = request.clone();
    wrong.target_id = Uuid::new_v4();
    assert!(matches!(
        service.prepare(wrong).await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    let mut wrong = request.clone();
    wrong.context.actor_id = Uuid::new_v4();
    assert!(service.prepare(wrong).await.is_err());
    let mut wrong = grant.clone();
    wrong.request.target_id = Uuid::new_v4();
    assert!(registry.approve(wrong).await.is_err());

    let original = verifier.replace_server_file(b"wrong executable bytes".to_vec());
    assert!(matches!(
        service.prepare(request.clone()).await,
        Err(NativeServerPublicationError::VerificationRejected)
    ));
    verifier.replace_server_file(original);
    let selection = service.prepare(request.clone()).await.unwrap();
    service.check_current(&selection).await.unwrap();
    assert_eq!(selection.binding().request, request);
    assert_eq!(
        selection.binding().admission.bundle_payload,
        admitted.bundle_payload
    );
    assert_eq!(
        selection.binding().admission.command.bundle,
        admitted.bundle
    );
    assert_eq!(
        selection.binding().admission.payload_digest,
        admitted.payload_digest
    );
    // Materialize only into the already prepared, exact target's existing
    // cache. No release-role directories or process state may appear.
    let local = tempfile::tempdir().unwrap();
    let layout_for = |id| {
        let layout = InstanceLayout::resolve(
            InstancePlacement {
                instance_id: id,
                root: local.path().join(id.to_string()).display().to_string(),
            },
            local.path(),
        )
        .unwrap();
        prepare_instance_layout(&layout).unwrap();
        layout
    };
    let layout = layout_for(request.target_id);
    let foreign = layout_for(Uuid::new_v4());
    assert!(matches!(
        service.stage_executables(&selection, foreign.root()).await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    let file = &selection
        .binding()
        .admission
        .bundle_payload
        .publication
        .inventory
        .files[0];
    let cache = layout.deployment_cache_entry(&file.digest).unwrap();
    assert!(matches!(
        service
            .materialize_selected_roles(&selection, foreign.root())
            .await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    assert!(
        service
            .materialize_selected_roles(&selection, layout.root())
            .await
            .is_err()
    );
    assert!(
        !layout
            .platform_bundle(&admitted.payload_digest)
            .unwrap()
            .exists()
    );
    // Substitute bytes after preflight, i.e. during the distinct cache read.
    let original = verifier.replace_server_file(b"wrong executable bytes".to_vec());
    assert!(
        service
            .stage_executables(&selection, layout.root())
            .await
            .is_err()
    );
    assert!(!cache.exists());
    verifier.replace_server_file(original);
    let iggy = &selection
        .binding()
        .admission
        .bundle_payload
        .publication
        .inventory
        .files[1];
    let iggy_cache = layout.deployment_cache_entry(&iggy.digest).unwrap();
    // A corrupted companion prevents publication of either new layer.
    let original_iggy = verifier.replace_iggy_file(b"wrong companion bytes".to_vec());
    assert!(
        service
            .stage_executables(&selection, layout.root())
            .await
            .is_err()
    );
    assert!(!cache.exists());
    assert!(!iggy_cache.exists());
    verifier.replace_iggy_file(original_iggy);
    service
        .stage_executables(&selection, layout.root())
        .await
        .unwrap();
    assert!(verified_native_cache_entry(&layout, &file.digest, file.bytes).unwrap());
    assert_eq!(std::fs::read(&cache).unwrap(), signed::FIXTURE_SERVER);
    assert_eq!(std::fs::read(&iggy_cache).unwrap(), b"fixture iggy bytes");
    assert!(verified_native_cache_entry(&layout, &iggy.digest, iggy.bytes).unwrap());
    assert!(
        !layout
            .platform_bundle(&admitted.payload_digest)
            .unwrap()
            .exists()
    );
    // Same immutable coordinates resume without a new download.
    let original = verifier.replace_server_file(b"no transfer on replay".to_vec());
    service
        .stage_executables(&selection, layout.root())
        .await
        .unwrap();
    verifier.replace_server_file(original);

    // Only the reviewed roles become prepared through the existing runtime
    // paths and operation journal. Companion integrity is mandatory even
    // though no role is mapped to the broker file itself.
    std::fs::write(&iggy_cache, b"corrupt cached companion").unwrap();
    assert!(
        service
            .materialize_selected_roles(&selection, layout.root())
            .await
            .is_err()
    );
    assert!(
        !layout
            .platform_bundle(&admitted.payload_digest)
            .unwrap()
            .exists()
    );
    std::fs::write(&iggy_cache, b"fixture iggy bytes").unwrap();
    let receipts = service
        .materialize_selected_roles(&selection, layout.root())
        .await
        .unwrap();
    let roles = &admitted.bundle_payload.selected_roles.roles;
    assert_eq!(receipts.len(), roles.len());
    for (receipt, role) in receipts.iter().zip(roles) {
        assert_eq!(receipt.operation_id, request.context.idempotency_key);
        assert_eq!(receipt.role, role.role.as_str());
        assert_eq!(receipt.bundle_digest, admitted.payload_digest);
        assert_eq!(receipt.artifact_digest, role.artifact_digest);
        assert!(!receipt.resumed);
        let path = layout
            .platform_role(&admitted.payload_digest, role.role.as_str())
            .unwrap();
        assert_eq!(receipt.materialization_path, path.display().to_string());
        assert_eq!(
            std::fs::read(path.join("artifact")).unwrap(),
            signed::FIXTURE_SERVER
        );
    }
    assert!(
        !layout
            .platform_role(&admitted.payload_digest, "monolith")
            .unwrap()
            .exists()
    );
    assert!(
        !layout
            .platform_role(&admitted.payload_digest, "admin_ssr")
            .unwrap()
            .exists()
    );
    assert!(
        service
            .materialize_selected_roles(&selection, layout.root())
            .await
            .unwrap()
            .iter()
            .all(|receipt| receipt.resumed)
    );
    #[cfg(target_os = "linux")]
    {
        let work_before = work_entries(&layout.work());
        let response = Box::pin(service.probe_prepared_roles(&selection, layout.root())).await;
        if _expected_composition_match {
            let response = response.unwrap();
            assert!(response.matches_challenge(response.nonce));
            assert_eq!(response.composition_hash, "a".repeat(64));
        } else {
            assert!(matches!(
                response,
                Err(NativeServerPublicationError::VerificationRejected)
            ));
        }
        assert_eq!(work_entries(&layout.work()), work_before);
        assert!(
            Box::pin(service.probe_prepared_roles(&selection, foreign.root()))
                .await
                .is_err()
        );
    }
    // Rejected journal substitution neither rewrites the record nor yields
    // aggregate success; exact restored bytes can be revalidated.
    let journal = layout
        .deployment_operation_journal(&request.context.idempotency_key.to_string())
        .unwrap()
        .join(format!("{}.json", roles[0].role.as_str()));
    let saved = std::fs::read(&journal).unwrap();
    std::fs::write(&journal, b"{}").unwrap();
    assert!(
        service
            .materialize_selected_roles(&selection, layout.root())
            .await
            .is_err()
    );
    assert!(
        Box::pin(service.probe_prepared_roles(&selection, layout.root()))
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(&journal).unwrap(), b"{}");
    std::fs::write(&journal, saved).unwrap();

    // The actual offline child has entered its private working directory
    // before revocation. No successful observation or leftover private
    // snapshot may survive withdrawal of the independent grant.
    #[cfg(target_os = "linux")]
    {
        let mut probe_grant = grant.clone();
        probe_grant.request.context.idempotency_key = Uuid::new_v4();
        probe_grant.request.target_id = Uuid::new_v4();
        assert!(registry.approve(probe_grant.clone()).await.unwrap());
        let probe_layout = layout_for(probe_grant.request.target_id);
        let probe_service = make_service();
        let probe_selection = probe_service
            .prepare(probe_grant.request.clone())
            .await
            .unwrap();
        probe_service
            .stage_executables(&probe_selection, probe_layout.root())
            .await
            .unwrap();
        probe_service
            .materialize_selected_roles(&probe_selection, probe_layout.root())
            .await
            .unwrap();
        let work = probe_layout.work();
        let work_before = work_entries(&work);
        let pending = tokio::spawn(async move {
            Box::pin(probe_service.probe_prepared_roles(&probe_selection, probe_layout.root()))
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if std::fs::read_dir(&work)
                    .unwrap()
                    .any(|entry| entry.unwrap().path().join("started").is_file())
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        registry.revoke(probe_grant).await.unwrap();
        assert!(matches!(
            pending.await.unwrap(),
            Err(NativeServerPublicationError::Unauthorized)
        ));
        assert_eq!(work_entries(&work), work_before);
    }

    // The complete local owner action starts from a fresh target and a
    // distinct independent grant. It emits one aggregate only after the
    // actual cache, role journals and process observation all agree.
    #[cfg(target_os = "linux")]
    {
        let mut local_grant = grant.clone();
        local_grant.request.context.idempotency_key = Uuid::new_v4();
        local_grant.request.target_id = Uuid::new_v4();
        assert!(registry.approve(local_grant.clone()).await.unwrap());
        let fresh_layout = layout_for(local_grant.request.target_id);
        let local_service = make_service();
        let local_selection = local_service
            .prepare(local_grant.request.clone())
            .await
            .unwrap();
        let fresh_cache = fresh_layout.deployment_cache_entry(&file.digest).unwrap();
        let fresh_iggy = fresh_layout.deployment_cache_entry(&iggy.digest).unwrap();
        let bundle = fresh_layout
            .platform_bundle(&admitted.payload_digest)
            .unwrap();
        assert!(!fresh_cache.exists() && !fresh_iggy.exists() && !bundle.exists());
        assert!(matches!(
            Box::pin(local_service.prepare_local_target(&local_selection, foreign.root())).await,
            Err(NativeServerPublicationError::Unauthorized)
        ));

        // Failed second-layer transfer cannot publish either cache entry or
        // advance to role creation; aggregate success is impossible.
        let original = verifier.replace_iggy_file(b"substituted companion".to_vec());
        assert!(
            Box::pin(local_service.prepare_local_target(&local_selection, fresh_layout.root()))
                .await
                .is_err()
        );
        assert!(!fresh_cache.exists() && !fresh_iggy.exists() && !bundle.exists());
        verifier.replace_iggy_file(original);

        let work_before = work_entries(&fresh_layout.work());
        let prepared =
            Box::pin(local_service.prepare_local_target(&local_selection, fresh_layout.root()))
                .await;
        if _expected_composition_match {
            let prepared = prepared.unwrap();
            assert_eq!(&prepared.binding, local_selection.binding());
            assert_eq!(prepared.roles.len(), roles.len());
            assert!(
                prepared
                    .startup_probe
                    .matches_challenge(prepared.startup_probe.nonce)
            );
            assert_eq!(prepared.startup_probe.composition_hash, "a".repeat(64));
            for (receipt, role) in prepared.roles.iter().zip(roles) {
                assert_eq!(
                    receipt.operation_id,
                    local_grant.request.context.idempotency_key
                );
                assert_eq!(receipt.role, role.role.as_str());
                assert_eq!(receipt.bundle_digest, admitted.payload_digest);
                assert_eq!(receipt.artifact_digest, role.artifact_digest);
                assert!(!receipt.resumed);
            }
            // An explicit restart re-verifies the exact admission and grant,
            // then reuses the very same local journal, without a new bundle
            // or operation, and observes a fresh process nonce.
            let restarted = make_service();
            let reselected = restarted
                .prepare(local_grant.request.clone())
                .await
                .unwrap();
            let replay = Box::pin(restarted.prepare_local_target(&reselected, fresh_layout.root()))
                .await
                .unwrap();
            assert_eq!(replay.binding, prepared.binding);
            assert_ne!(replay.startup_probe.nonce, prepared.startup_probe.nonce);
            assert_eq!(
                replay.startup_probe.composition_hash,
                prepared.startup_probe.composition_hash
            );
            assert_eq!(replay.roles.len(), prepared.roles.len());
            for (replayed, previous) in replay.roles.iter().zip(&prepared.roles) {
                assert!(replayed.resumed);
                let mut expected = previous.clone();
                expected.resumed = true;
                assert_eq!(*replayed, expected);
            }
            // The existing static-distribution contract has a distinct root
            // identity: actual OCI manifest digest, not the native local
            // payload namespace or executable digest.
            let evidence = &prepared.distribution_evidence;
            assert_eq!(
                evidence.bundle_reference,
                admitted.bundle.artifact.canonical()
            );
            assert_eq!(evidence.bundle_root_digest, admitted.bundle.artifact.digest);
            assert_ne!(evidence.bundle_root_digest, admitted.payload_digest);
            assert_ne!(evidence.bundle_root_digest, file.digest);
            assert_eq!(evidence.roles, *roles);
            assert_eq!(
                evidence.role_set_digest,
                admitted.bundle_payload.selected_roles.role_set_digest
            );
            assert_eq!(
                evidence.sbom_reference,
                admitted.bundle_payload.build_evidence.artifact.canonical()
            );
            assert_eq!(
                evidence.sbom_digest,
                admitted.bundle_payload.build_evidence.artifact.digest
            );
            assert_eq!(evidence.provenance_reference, evidence.sbom_reference);
            assert_eq!(evidence.provenance_digest, evidence.sbom_digest);
            assert_eq!(
                evidence.signature_reference,
                admitted.bundle.signature.canonical()
            );
            assert_eq!(
                evidence.test_evidence_reference,
                admitted.bundle_payload.test_evidence.artifact.canonical()
            );
            assert_eq!(replay.distribution_evidence, *evidence);

            // Use the existing independently signed first-install bootstrap
            // receipt shape, not a new release ID or unsigned install token.
            // This fixture attests synthetic migration/data inputs; the
            // handoff only matches native release evidence, not DB readiness.
            use base64::{Engine, engine::general_purpose::STANDARD};
            use ed25519_dalek::{Signer, SigningKey};
            use rustok_modules::{
                MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT,
                ModuleStaticDistributionBootstrapPreparation,
                ModuleStaticDistributionBootstrapReceipt,
                ModuleStaticDistributionBootstrapReceiptPayload,
                ModuleStaticDistributionReleaseAdmission,
                module_static_distribution_composition_digest,
            };
            let supervisor = SigningKey::from_bytes(&[91; 32]);
            let public_key = STANDARD.encode(supervisor.verifying_key().to_bytes());
            let sign = |receipt: &mut ModuleStaticDistributionBootstrapReceipt| {
                let bytes =
                    rustok_api::manifest_hash::canonical_json_bytes(&receipt.payload).unwrap();
                receipt.signature = STANDARD.encode(supervisor.sign(&bytes).to_bytes());
            };
            let identity = &admitted.bundle_payload.publication.inventory.identity;
            let platform_source_digest = identity.binding.platform_source_digest.clone();
            let platform_source_reference = format!("cas://{platform_source_digest}");
            let items = Vec::new();
            let composition_digest = module_static_distribution_composition_digest(
                &platform_source_reference,
                &platform_source_digest,
                &identity.toolchain_digest,
                &identity.target,
                &items,
            )
            .unwrap();
            let now: sea_orm::prelude::DateTimeUtc = SystemTime::now().into();
            let mut bootstrap = ModuleStaticDistributionBootstrapReceipt {
                payload: ModuleStaticDistributionBootstrapReceiptPayload {
                    contract: MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT.into(),
                    preparation_id: Uuid::new_v4(),
                    distribution_release_id: Uuid::new_v4(),
                    host_composition_revision: prepared.startup_probe.composition_revision.clone(),
                    host_composition_hash: prepared.startup_probe.composition_hash.clone(),
                    preparation: ModuleStaticDistributionBootstrapPreparation {
                        composition_revision: 1,
                        composition_digest,
                        platform_source_reference,
                        platform_source_digest,
                        toolchain_digest: identity.toolchain_digest.clone(),
                        build_target: identity.target.clone(),
                        items,
                        evidence: evidence.clone(),
                        admission: ModuleStaticDistributionReleaseAdmission {
                            verifier_identity: admitted.bundle_payload.reviewer_identity.clone(),
                            policy_revision: admitted
                                .bundle_payload
                                .release_policy_revision
                                .clone(),
                            evidence_reference: evidence.bundle_reference.clone(),
                            evidence_digest: evidence.bundle_root_digest.clone(),
                            signature_verified: true,
                            provenance_verified: true,
                            sbom_verified: true,
                            test_evidence_verified: true,
                            dependency_policy_verified: true,
                        },
                    },
                    migration_plan_digest: sha2_local::digest(b"fixture migration plan"),
                    data_contract_digest: sha2_local::digest(b"fixture data contract"),
                    signer_key_digest: sha2_local::digest(&supervisor.verifying_key().to_bytes()),
                    issued_at: now - Duration::from_secs(1),
                    expires_at: now + Duration::from_secs(30),
                },
                signature: String::new(),
            };
            sign(&mut bootstrap);
            assert_eq!(
                Box::pin(restarted.verify_bootstrap_handoff(
                    &reselected,
                    fresh_layout.root(),
                    &bootstrap,
                    &public_key
                ))
                .await
                .unwrap(),
                bootstrap.digest().unwrap()
            );
            // Independent valid signatures cannot substitute native payload,
            // combined evidence documents, or the actual Core identity.
            let mut wrong_root = bootstrap.clone();
            wrong_root.payload.preparation.evidence.bundle_root_digest =
                admitted.payload_digest.clone();
            let mut wrong_evidence = bootstrap.clone();
            wrong_evidence.payload.preparation.evidence.sbom_reference =
                admitted.bundle_payload.test_evidence.artifact.canonical();
            wrong_evidence.payload.preparation.evidence.sbom_digest = admitted
                .bundle_payload
                .test_evidence
                .artifact
                .digest
                .clone();
            let mut wrong_host = bootstrap.clone();
            wrong_host.payload.host_composition_hash = "b".repeat(64);
            for mut wrong in [wrong_root, wrong_evidence, wrong_host] {
                sign(&mut wrong);
                assert!(matches!(
                    Box::pin(restarted.verify_bootstrap_handoff(
                        &reselected,
                        fresh_layout.root(),
                        &wrong,
                        &public_key
                    ))
                    .await,
                    Err(NativeServerPublicationError::VerificationRejected)
                ));
            }
            let foreign_key =
                STANDARD.encode(SigningKey::from_bytes(&[92; 32]).verifying_key().to_bytes());
            assert!(matches!(
                Box::pin(restarted.verify_bootstrap_handoff(
                    &reselected,
                    fresh_layout.root(),
                    &bootstrap,
                    &foreign_key
                ))
                .await,
                Err(NativeServerPublicationError::VerificationRejected)
            ));
            assert!(matches!(
                Box::pin(restarted.verify_bootstrap_handoff(
                    &reselected,
                    foreign.root(),
                    &bootstrap,
                    &public_key
                ))
                .await,
                Err(NativeServerPublicationError::Unauthorized)
            ));
            // Exercise the actual existing bootstrap writer, not a synthetic
            // distribution ID. On this disposable owner DB the static
            // distribution ledger is fresh; the native intake ledger remains
            // separate. Both SQLite and PostgreSQL run the real migrations.
            db.execute_unprepared(
                "CREATE TABLE registry_module_releases (id TEXT PRIMARY KEY); CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY)",
            ).await.unwrap();
            let manager = sea_orm_migration::SchemaManager::new(db);
            for migration in rustok_modules::migrations::migrations() {
                if ["000034", "000035"]
                    .contains(&migration.name().split('_').nth(1).unwrap_or_default())
                {
                    migration.up(&manager).await.unwrap();
                }
            }
            let target_owner = ModuleControlPlane::new(db.clone())
                .static_distribution_bootstrap(public_key.clone());
            assert!(matches!(
                Box::pin(restarted.verify_imported_bootstrap_handoff(
                    &reselected,
                    fresh_layout.root(),
                    &bootstrap,
                    &public_key,
                    db,
                ))
                .await,
                Err(NativeServerPublicationError::VerificationRejected)
            ));
            let context = ModuleCommandContext {
                actor_id: local_grant.request.target_id,
                tenant_id: None,
                trace_id: "fixture-existing-installer-bootstrap".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            };
            let imported = target_owner
                .import(
                    rustok_modules::ModuleStaticDistributionBootstrapImportCommand {
                        receipt: bootstrap.clone(),
                        context,
                    },
                )
                .await
                .unwrap();
            assert!(imported.created);
            assert_eq!(imported.receipt_digest, bootstrap.digest().unwrap());
            let existing_binding = rustok_modules::resolve_static_distribution_install_binding(
                db,
                bootstrap.payload.distribution_release_id,
            )
            .await
            .unwrap();
            let verified_binding = Box::pin(restarted.verify_imported_bootstrap_handoff(
                &reselected,
                fresh_layout.root(),
                &bootstrap,
                &public_key,
                db,
            ))
            .await
            .unwrap();
            assert_eq!(verified_binding, existing_binding);
            assert_eq!(
                verified_binding.preparation_id,
                bootstrap.payload.preparation_id
            );
            assert_eq!(
                verified_binding.bundle_root_digest,
                evidence.bundle_root_digest
            );
            assert_eq!(verified_binding.roles, evidence.roles);
            assert!(
                target_owner
                    .resolve_imported_install_binding(&bootstrap, Uuid::new_v4())
                    .await
                    .is_err()
            );

            // The same IDs and native artifact facts do not prove the target
            // imported those independently signed receipt bytes.
            let mut replacement = bootstrap.clone();
            replacement.payload.migration_plan_digest =
                sha2_local::digest(b"different fixture migration");
            sign(&mut replacement);
            assert!(
                target_owner
                    .resolve_imported_install_binding(&replacement, local_grant.request.target_id)
                    .await
                    .is_err()
            );
            assert!(matches!(
                Box::pin(restarted.verify_imported_bootstrap_handoff(
                    &reselected,
                    fresh_layout.root(),
                    &replacement,
                    &public_key,
                    db,
                ))
                .await,
                Err(NativeServerPublicationError::VerificationRejected)
            ));
            // The readback never activates serving or creates a second ledger
            // record. The existing installer remains the sole import writer.
            let state = db.query_one_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT count(*) AS active FROM module_static_distribution_release_state WHERE state_id='current' AND active_release_id IS NOT NULL",
            )).await.unwrap().unwrap();
            let active: i64 = state.try_get("", "active").unwrap();
            assert_eq!(active, 0);

            // The probe takes two seconds; an otherwise valid receipt that
            // expires during it cannot yield even descriptive handoff success.
            let mut expiring = bootstrap.clone();
            expiring.payload.expires_at = sea_orm::prelude::DateTimeUtc::from(SystemTime::now())
                + Duration::from_millis(1200);
            sign(&mut expiring);
            assert!(matches!(
                Box::pin(restarted.verify_bootstrap_handoff(
                    &reselected,
                    fresh_layout.root(),
                    &expiring,
                    &public_key
                ))
                .await,
                Err(NativeServerPublicationError::VerificationRejected)
            ));
        } else {
            assert!(matches!(
                prepared,
                Err(NativeServerPublicationError::VerificationRejected)
            ));
        }
        assert!(verified_native_cache_entry(&fresh_layout, &file.digest, file.bytes).unwrap());
        assert!(verified_native_cache_entry(&fresh_layout, &iggy.digest, iggy.bytes).unwrap());
        assert!(
            !fresh_layout
                .platform_role(&admitted.payload_digest, "monolith")
                .unwrap()
                .exists()
        );
        assert_eq!(work_entries(&fresh_layout.work()), work_before);
        registry.revoke(local_grant).await.unwrap();
        assert!(matches!(
            Box::pin(local_service.prepare_local_target(&local_selection, fresh_layout.root()))
                .await,
            Err(NativeServerPublicationError::Unauthorized)
        ));
    }

    // A distinct target grant is revoked while its download is in flight.
    let mut stage_grant = grant.clone();
    stage_grant.request.context.idempotency_key = Uuid::new_v4();
    stage_grant.request.target_id = Uuid::new_v4();
    assert!(registry.approve(stage_grant.clone()).await.unwrap());
    let stage_layout = layout_for(stage_grant.request.target_id);
    let stage_cache = stage_layout.deployment_cache_entry(&file.digest).unwrap();
    let stage_service = make_service();
    let stage_selection = stage_service
        .prepare(stage_grant.request.clone())
        .await
        .unwrap();
    verifier.stall.store(true, Ordering::SeqCst);
    let pending_stage = tokio::spawn(async move {
        stage_service
            .stage_executables(&stage_selection, stage_layout.root())
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), verifier.entered.notified())
        .await
        .unwrap();
    registry.revoke(stage_grant).await.unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(5), pending_stage)
            .await
            .expect("withdrawal must cancel the stalled stream without registry cooperation")
            .unwrap(),
        Err(NativeServerPublicationError::Unauthorized)
    ));
    assert!(!stage_cache.exists());
    assert_eq!(
        std::fs::read_dir(stage_cache.parent().unwrap())
            .unwrap()
            .count(),
        0
    );
    // Expiry must also cancel an in-flight, permanently stalled stream.
    // Use a fresh grant, not a modified or re-enabled prior approval.
    let mut expiring_grant = grant.clone();
    expiring_grant.request.context.idempotency_key = Uuid::new_v4();
    expiring_grant.request.target_id = Uuid::new_v4();
    expiring_grant.expires_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        + 5_000;
    assert!(registry.approve(expiring_grant.clone()).await.unwrap());
    let expiry_layout = layout_for(expiring_grant.request.target_id);
    let expiry_cache = expiry_layout.deployment_cache_entry(&file.digest).unwrap();
    let expiry_service = make_service();
    let expiry_selection = expiry_service
        .prepare(expiring_grant.request.clone())
        .await
        .unwrap();
    verifier.stall.store(true, Ordering::SeqCst);
    let pending_expiry = tokio::spawn(async move {
        expiry_service
            .stage_executables(&expiry_selection, expiry_layout.root())
            .await
    });
    tokio::time::timeout(Duration::from_secs(3), verifier.entered.notified())
        .await
        .expect("transfer must begin while the grant is live");
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(7), pending_expiry)
            .await
            .expect("database-clock expiry must cancel the stalled transfer")
            .unwrap(),
        Err(NativeServerPublicationError::Unauthorized)
    ));
    assert!(!expiry_cache.exists());
    assert_eq!(
        std::fs::read_dir(expiry_cache.parent().unwrap())
            .unwrap()
            .count(),
        0
    );
    registry.revoke(expiring_grant).await.unwrap();

    let restarted = make_service();
    let replay = restarted.prepare(request.clone()).await.unwrap();
    assert_eq!(replay.binding(), selection.binding());

    // No sealed installation selection can be returned by a permanently
    // stalled signed-document verifier after the reviewed grant expires.
    let mut preflight_expiry = grant.clone();
    preflight_expiry.request.context.idempotency_key = Uuid::new_v4();
    preflight_expiry.request.target_id = Uuid::new_v4();
    preflight_expiry.expires_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        + 5_000;
    assert!(registry.approve(preflight_expiry.clone()).await.unwrap());
    let preflight_service = make_service();
    verifier.stall.store(true, Ordering::SeqCst);
    let pending_preflight = tokio::spawn({
        let request = preflight_expiry.request.clone();
        async move { preflight_service.prepare(request).await }
    });
    tokio::time::timeout(Duration::from_secs(3), verifier.entered.notified())
        .await
        .expect("signed verification must begin while the grant is live");
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(7), pending_preflight)
            .await
            .expect("database-clock expiry must cancel stalled preflight")
            .unwrap(),
        Err(NativeServerPublicationError::Unauthorized)
    ));
    registry.revoke(preflight_expiry).await.unwrap();

    // A revoked installation grant must invalidate in-flight verification
    // without holding a DB lock across the external verifier boundary.
    verifier.stall.store(true, Ordering::SeqCst);
    let pending = tokio::spawn({
        let request = request.clone();
        async move { restarted.prepare(request).await }
    });
    tokio::time::timeout(Duration::from_secs(10), verifier.entered.notified())
        .await
        .unwrap();
    registry.revoke(grant.clone()).await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), pending)
        .await
        .expect("withdrawal must cancel preflight without verifier cooperation")
        .unwrap();
    assert!(matches!(
        result,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    assert!(matches!(
        service.check_current(&selection).await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    assert!(matches!(
        service
            .materialize_selected_roles(&selection, layout.root())
            .await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    assert!(
        Box::pin(service.probe_prepared_roles(&selection, layout.root()))
            .await
            .is_err()
    );
    assert!(!registry.approve(grant.clone()).await.unwrap());
    assert!(service.prepare(request).await.is_err());

    for sql in [
        "UPDATE module_native_release_install_grants SET enabled=1",
        "UPDATE module_native_release_install_grants SET target_id='foreign'",
        "DELETE FROM module_native_release_install_grants",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    if db.get_database_backend() == DbBackend::Sqlite {
        assert!(db.execute_unprepared("INSERT OR REPLACE INTO module_native_release_install_grants SELECT * FROM module_native_release_install_grants").await.is_err());
    } else {
        assert!(
            db.execute_unprepared("TRUNCATE module_native_release_install_grants")
                .await
                .is_err()
        );
    }
    let migration = rustok_modules::migrations::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261227_000361_native_release_install_grants")
        .unwrap();
    let tx = db.begin().await.unwrap();
    assert!(
        migration
            .down(&sea_orm_migration::SchemaManager::new(&tx))
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    let count: i64 = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT count(*) AS count FROM module_native_release_install_grants",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap();
    assert_eq!(count, if cfg!(target_os = "linux") { 6 } else { 4 });
    let remaining: i64 = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT count(*) AS count FROM module_native_release_install_grants WHERE enabled=1",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap();
    assert_eq!(remaining, 0);
}

#[cfg(target_os = "linux")]
fn work_entries(work: &Path) -> Vec<std::ffi::OsString> {
    let mut entries: Vec<_> = std::fs::read_dir(work)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    entries.sort();
    entries
}
