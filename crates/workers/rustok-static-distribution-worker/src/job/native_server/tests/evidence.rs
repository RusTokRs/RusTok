use super::*;

#[tokio::test]
async fn native_build_evidence_pinned_offline_cargo_links_exact_candidate_fixture_and_rejects_output_reuse()
 {
    let fixture = Fixture::new(false);
    let (binary, digest, observation) = fixture.compile().await.unwrap();
    assert_eq!(observation.packages.len(), 1);
    assert_eq!(observation.packages[0].name, "rustok-server");
    let saved = fixture
        .root
        .join("native-server-execution/cargo-build-transcript.jsonl");
    assert_eq!(digest_file(&saved).unwrap(), observation.transcript_digest);
    let transcript = fs::read(&saved).unwrap();
    let mut incomplete = transcript
        .split(|&b| b == b'\n')
        .filter(|line| {
            !line.is_empty()
                && !String::from_utf8_lossy(line).contains(r#""reason":"build-finished""#)
        })
        .flat_map(|line| line.iter().copied().chain([b'\n']))
        .collect::<Vec<_>>();
    assert!(
        observe_build(
            &fixture.files.workspace,
            &binary,
            &fixture.plan.cargo_features,
            observation.cargo_args.clone(),
            &digest_bytes(SOURCE_LOCK.as_bytes()),
            &incomplete
        )
        .is_err()
    );
    incomplete.extend_from_slice(br#"{"reason":"build-finished","success":false}"#);
    assert!(
        observe_build(
            &fixture.files.workspace,
            &binary,
            &fixture.plan.cargo_features,
            observation.cargo_args.clone(),
            &digest_bytes(SOURCE_LOCK.as_bytes()),
            &incomplete
        )
        .is_err()
    );

    assert_eq!(digest, digest_file(&binary).unwrap());
    let output = Command::new(binary).output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, fixture.manifest);
    assert_eq!(
        fs::read(fixture.files.workspace.join("modules.toml")).unwrap(),
        SOURCE_DEFAULT
    );
    assert!(fixture.compile().await.is_err());
}

#[tokio::test]
async fn native_build_evidence_selected_cargo_packages_and_exact_receipt_binding() {
    use rustok_modules::{
        NativeCandidateLeaseRequest, NativeServerBuildIdentity, NativeServerFile,
        NativeServerInventory, NativeServerPublicationAuthority, NativeServerPublicationCommand,
        NativeServerPublicationReceipt, OciArtifactReference,
    };
    use uuid::Uuid;
    let fixture = Fixture::new(false);
    let ws = &fixture.files.workspace;
    fs::write(ws.join("Cargo.toml"), "[workspace]\nmembers=[\"apps/server\",\"crates/selected\",\"crates/unused\"]\nresolver=\"3\"\n").unwrap();
    for name in ["selected", "unused"] {
        let path = ws.join("crates").join(name);
        fs::create_dir_all(path.join("src")).unwrap();
        fs::write(
            path.join("Cargo.toml"),
            format!("[package]\nname=\"{name}\"\nversion=\"1.0.0\"\nedition=\"2024\"\n"),
        )
        .unwrap();
        fs::write(path.join("src/lib.rs"), "pub fn value() -> u32 { 1 }").unwrap();
    }
    let server_toml = SERVER_TOML.replace("mod-blog = []", "mod-blog = [\"dep:selected\"]")
        + "\n[dependencies]\nselected={path=\"../../crates/selected\",optional=true}\nunused={path=\"../../crates/unused\",optional=true}\n";
    fs::write(ws.join("apps/server/Cargo.toml"), server_toml).unwrap();
    let lock = r#"
version = 4
[[package]]
name = "rustok-server"
version = "0.0.0"
dependencies = ["selected", "unused"]
[[package]]
name = "selected"
version = "1.0.0"
[[package]]
name = "unused"
version = "1.0.0"
"#;
    fs::write(ws.join("Cargo.lock"), lock).unwrap();
    let lock_digest = digest_bytes(lock.as_bytes());
    let (binary, digest, observed) = compile_server(
        &fixture.files,
        &fixture.plan,
        &fixture.manifest,
        &lock_digest,
        &fixture.config,
        8 * 1024 * 1024,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        observed
            .packages
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["rustok-server", "selected"]
    );
    let identity = NativeServerBuildIdentity {
        binding: NativeCandidateOverlayBinding {
            build_id: Uuid::new_v4(),
            candidate: rustok_build::BuildCandidateBinding {
                base_revision: 1,
                base_manifest_hash: "a".repeat(64),
                target_manifest_hash: "b".repeat(64),
            },
            request_hash: "c".repeat(64),
            platform_source_digest: digest_bytes(b"fixture-source"),
            manifest_sha256: fixture.files.manifest_sha256.clone(),
        },
        overlay_digest: digest_bytes(b"fixture-overlay"),
        lease_id: Uuid::new_v4(),
        worker_id: Uuid::new_v4(),
        source_lock_digest: lock_digest.clone(),
        toolchain_digest: fixture.config.toolchain_digest.clone(),
        publisher_config_digest: fixture.config.publisher_config_digest.clone(),
        target: fixture.config.build_target.clone(),
        admin_assets_digest: None,
    };
    // Local executable and synthetic OCI coordinates: no registry or KMS
    // access. Evidence is produced from the real selected compiler stream.
    let reference = |bytes: &[u8]| OciArtifactReference {
        registry: "registry.example.org".into(),
        repository: "rustok/native".into(),
        digest: digest_bytes(bytes),
    };
    let server = reference(b"server-manifest");
    let signature = reference(b"server-signature");
    let inventory = NativeServerInventory::new(
        identity.clone(),
        vec![NativeServerFile {
            name: "rustok-server".into(),
            media_type: rustok_modules::NATIVE_SERVER_LAYER_MEDIA_TYPE.into(),
            digest: digest.clone(),
            bytes: fs::metadata(binary).unwrap().len(),
            mode: 0o755,
        }],
    )
    .unwrap();
    let receipt = NativeServerPublicationReceipt {
        command: NativeServerPublicationCommand {
            attempt_id: uuid::Uuid::new_v4(),
            publication_id: Uuid::new_v4(),
            lease_request: NativeCandidateLeaseRequest {
                build_id: identity.binding.build_id,
                request_id: Uuid::new_v4(),
            },
            lease_id: identity.lease_id,
            artifact: server.clone(),
            signature: signature.clone(),
            policy_revision: "fixture".into(),
        },
        authority: NativeServerPublicationAuthority {
            worker_id: identity.worker_id,
            policy_revision: "fixture".into(),
            target: identity.target.clone(),
            source_lock_digest: lock_digest,
            toolchain_digest: identity.toolchain_digest.clone(),
            publisher_config_digest: identity.publisher_config_digest.clone(),
            registry: server.registry.clone(),
            repository: server.repository.clone(),
            signer_identity: "fixture".into(),
            include_iggy: false,
        },
        inventory,
    };
    let bytes = crate::publisher::native_evidence::build_native_evidence(
        &receipt.inventory,
        &server,
        &signature,
        &observed,
        64 * 1024,
    )
    .unwrap();
    rustok_modules::validate_native_server_build_evidence(&receipt, &fixture.plan, &bytes).unwrap();
    let make_manifest = |subject_digest: &str| {
        serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": rustok_modules::NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE,
        "config": { "mediaType": "application/vnd.oci.empty.v1+json", "digest": digest_bytes(b"{}"), "size": 2 },
        "layers": [{ "mediaType": rustok_modules::NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE, "digest": digest_bytes(&bytes), "size": bytes.len() }],
        "subject": { "mediaType": "application/vnd.oci.image.manifest.v1+json", "digest": subject_digest, "size": b"server-manifest".len() }
    })).unwrap()
    };
    let evidence_manifest = make_manifest(&server.digest);
    let descriptor = rustok_modules::native_server_build_evidence_descriptor(
        &server,
        &reference(&evidence_manifest),
        b"server-manifest",
        &evidence_manifest,
    )
    .unwrap();
    assert_eq!(descriptor.digest, digest_bytes(&bytes));
    assert_eq!(descriptor.bytes, bytes.len() as u64);
    let foreign = make_manifest(&digest_bytes(b"foreign-server"));
    assert!(
        rustok_modules::native_server_build_evidence_descriptor(
            &server,
            &reference(&foreign),
            b"server-manifest",
            &foreign,
        )
        .is_err()
    );
    assert!(
        rustok_modules::native_server_build_evidence_descriptor(
            &server,
            &reference(&evidence_manifest),
            b"server-manifest",
            &foreign,
        )
        .is_err()
    );

    assert!(
        crate::publisher::native_evidence::build_native_evidence(
            &receipt.inventory,
            &server,
            &signature,
            &observed,
            20,
        )
        .is_err()
    );
    let original: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let mutations = [
        (
            "/provenance/predicate/buildDefinition/externalParameters/shipped_files/0/digest",
            serde_json::json!(digest_bytes(b"foreign-file")),
        ),
        (
            "/provenance/predicate/buildDefinition/externalParameters/identity/overlay_digest",
            serde_json::json!(digest_bytes(b"foreign-overlay")),
        ),
        (
            "/provenance/predicate/buildDefinition/externalParameters/cargo_args",
            serde_json::json!(["build"]),
        ),
        (
            "/sbom/metadata/component/hashes/0/content",
            serde_json::json!("a".repeat(64)),
        ),
        (
            "/provenance/predicate/buildDefinition/internalParameters/server_signature/digest",
            serde_json::json!(digest_bytes(b"foreign-signature")),
        ),
        ("/sbom/components", serde_json::json!([])),
    ];
    for (path, replacement) in mutations {
        let mut changed = original.clone();
        *changed.pointer_mut(path).unwrap() = replacement;
        assert!(
            rustok_modules::validate_native_server_build_evidence(
                &receipt,
                &fixture.plan,
                &serde_json::to_vec(&changed).unwrap(),
            )
            .is_err(),
            "{path}"
        );
    }
}
