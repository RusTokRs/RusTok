use super::*;

fn bundle(document: &SignedDocument) -> NativeReleaseBundleReference {
    NativeReleaseBundleReference {
        artifact: document.artifact(),
        signature: document.signature_ref(),
    }
}

pub(super) async fn check(
    db: &DatabaseConnection,
    plane: &ModuleControlPlane,
    cas: &std::path::Path,
    review: &Review,
    verifier: &FixtureEvidenceVerifier,
    key: &SigningKey,
    command: &NativeReleaseQualificationCommand,
    qualified: &NativeReleaseQualification,
) {
    let signed = SignedDocument::new(qualified.bundle_payload().encode().unwrap(), key);
    let admission = NativeReleaseAdmissionCommand {
        qualification: command.clone(),
        bundle: bundle(&signed),
    };
    let mut verifier = verifier.clone();
    verifier.bundle = Some(signed);
    let service = |v: FixtureEvidenceVerifier| {
        plane.native_release_qualification(
            review.clone(),
            v,
            CasArchiveStore::new(cas.to_path_buf()).unwrap(),
        )
    };
    let owner = service(verifier.clone());
    let count = || async {
        db.query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT count(*) AS count FROM module_native_release_admissions",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "count")
        .unwrap()
    };

    // A qualification-only actor is not allowed to record release admission.
    review.admission_live.store(false, Ordering::SeqCst);
    assert!(owner.qualify(command.clone()).await.is_ok());
    assert!(matches!(
        owner.admit(admission.clone()).await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    assert_eq!(count().await, 0);
    review.admission_live.store(true, Ordering::SeqCst);

    // Even a correctly signed incomplete bundle cannot stand in for the
    // independently derived exact role set. Use actual local signatures.
    let mut payload = qualified.bundle_payload();
    payload.selected_roles.roles.pop();
    let wrong = SignedDocument::new(payload.encode().unwrap(), key);
    let mut wrong_admission = admission.clone();
    wrong_admission.bundle = bundle(&wrong);
    let mut wrong_verifier = verifier.clone();
    wrong_verifier.bundle = Some(wrong);
    assert!(matches!(
        service(wrong_verifier).admit(wrong_admission).await,
        Err(NativeServerPublicationError::VerificationRejected)
    ));
    let mut alias = admission.clone();
    alias.bundle.signature = command.test_evidence.signature.clone();
    assert!(owner.admit(alias).await.is_err());
    assert_eq!(count().await, 0);

    // Loss of admission authority after signature I/O prevents settlement.
    verifier.revoke_bundle.store(true, Ordering::SeqCst);
    assert!(matches!(
        owner.admit(admission.clone()).await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    assert_eq!(count().await, 0);
    review.admission_live.store(true, Ordering::SeqCst);
    let receipt = owner.admit(admission.clone()).await.unwrap();
    assert_eq!(receipt.bundle_payload, qualified.bundle_payload());
    assert_eq!(
        receipt.payload_digest,
        sha256_digest(&receipt.bundle_payload.encode().unwrap())
    );
    assert_eq!(owner.admit(admission.clone()).await.unwrap(), receipt);
    assert_eq!(count().await, 1);

    let mut conflict = command.clone();
    conflict.context.idempotency_key = Uuid::new_v4();
    let requalified = owner.qualify(conflict.clone()).await.unwrap();
    let conflict_bundle = SignedDocument::new(requalified.bundle_payload().encode().unwrap(), key);
    let conflict_admission = NativeReleaseAdmissionCommand {
        qualification: conflict,
        bundle: bundle(&conflict_bundle),
    };
    let mut conflict_verifier = verifier.clone();
    conflict_verifier.bundle = Some(conflict_bundle);
    assert!(matches!(
        service(conflict_verifier).admit(conflict_admission).await,
        Err(NativeServerPublicationError::ReleaseConflict)
    ));

    for sql in [
        "UPDATE module_native_release_admissions SET receipt_json=receipt_json",
        "DELETE FROM module_native_release_admissions",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    let replace = if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        "TRUNCATE module_native_release_admissions"
    } else {
        "INSERT OR REPLACE INTO module_native_release_admissions SELECT build_id,publication_id,admission_id,receipt_json FROM module_native_release_admissions"
    };
    assert!(db.execute_unprepared(replace).await.is_err());
    assert_eq!(count().await, 1);
}

#[test]
fn native_release_qualification_bundle_referrer_is_exact_and_bounded() {
    let server_manifest = b"fixture server manifest";
    let server = reference(server_manifest);
    let payload = b"fixture complete native role bundle";
    let media = NATIVE_RELEASE_BUNDLE_MEDIA_TYPE;
    let base = json!({
        "schemaVersion":2,
        "mediaType":"application/vnd.oci.image.manifest.v1+json",
        "artifactType":media,
        "config":{"mediaType":"application/vnd.oci.empty.v1+json","digest":sha256_digest(b"{}"),"size":2},
        "layers":[{"mediaType":media,"digest":sha256_digest(payload),"size":payload.len()}],
        "subject":{"mediaType":"application/vnd.oci.image.manifest.v1+json","digest":server.digest,"size":server_manifest.len()}
    });
    let verify = |manifest: &serde_json::Value| {
        let bytes = serde_json::to_vec(manifest).unwrap();
        crate::native_server_signature::native_server_referrer_descriptor(
            &server,
            &reference(&bytes),
            server_manifest,
            &bytes,
            media,
            MAX_NATIVE_RELEASE_BUNDLE_BYTES,
        )
    };
    let descriptor = verify(&base).unwrap();
    assert_eq!(descriptor.digest, sha256_digest(payload));
    assert_eq!(descriptor.bytes, payload.len() as u64);
    for (path, wrong) in [
        ("/subject/digest", json!(sha256_digest(b"other server"))),
        (
            "/artifactType",
            json!(crate::NATIVE_RELEASE_TEST_EVIDENCE_MEDIA_TYPE),
        ),
        ("/layers/0/size", json!(MAX_NATIVE_RELEASE_BUNDLE_BYTES + 1)),
        ("/config/digest", json!(sha256_digest(b"foreign config"))),
    ] {
        let mut changed = base.clone();
        *changed.pointer_mut(path).unwrap() = wrong;
        assert!(verify(&changed).is_err(), "{path}");
    }
}
