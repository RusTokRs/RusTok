use super::*;
use rustok_modules::{
    ModuleStaticDistributionRole, NativeCandidateLeaseRequest, NativeReleaseTestEvidence,
    NativeReleaseTestEvidenceReference, NativeServerBuildEvidenceReference,
    NativeServerBuildIdentity, NativeServerFile, NativeServerInventory,
    NativeServerPublicationAuthority, NativeServerPublicationCommand,
    NativeServerPublicationReceipt, OciArtifactReference, native_release_test_cases,
    native_release_test_roles, validate_native_release_test_transcript,
};

#[derive(Default)]
struct TestModule {
    children: std::collections::BTreeMap<String, TestModule>,
    cases: Vec<String>,
}

impl TestModule {
    fn add(&mut self, mut path: std::str::Split<'_, &str>) {
        let name = path.next().unwrap();
        if path.clone().next().is_none() {
            self.cases.push(name.to_owned());
        } else {
            self.children.entry(name.into()).or_default().add(path);
        }
    }

    fn render(&self, output: &mut String) {
        for name in &self.cases {
            // This is intentionally a real libtest fixture, not a claim
            // that the platform's actual Core tests ran in this process.
            output.push_str(&format!(
                "#[test] fn {name}() {{ assert!(include_str!(env!(\"RUSTOK_MODULES_MANIFEST\")).contains(\"crates/blog\")); }}\n"
            ));
        }
        for (name, module) in &self.children {
            output.push_str(&format!("mod {name} {{\n"));
            module.render(output);
            output.push_str("}\n");
        }
    }
}

fn configure_fixture_checks(fixture: &Fixture) {
    let workspace = &fixture.files.workspace;
    // The minimal local fixture executes the very same fixed command and
    // challenge parser with no service credentials. It is not a Core binary.
    let source = workspace.join("apps/server/src/main.rs");
    let original = fs::read_to_string(&source).unwrap();
    let probe = r##"
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 3 && args[1] == "native-startup-probe" {
        println!(r#"{{"nonce":"{}","composition_revision":"rustok-distribution@fixture","composition_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}"#, args[2]);
        return;
    }
"##;
    fs::write(
        source,
        original.replace("fn main() {", &format!("fn main() {{{probe}")),
    )
    .unwrap();
    let mut test_module = TestModule::default();
    for case in native_release_test_cases(&fixture.plan).unwrap() {
        test_module.add(case.split("::"));
    }
    let mut lib = String::new();
    test_module.render(&mut lib);
    // If the exact filter is lost, this unselected test must fail.
    lib.push_str("#[test] fn unrelated_general_case() { panic!(\"general suite must not run\"); }");
    fs::write(workspace.join("apps/server/src/lib.rs"), lib).unwrap();
}

fn reference(data: &[u8]) -> OciArtifactReference {
    OciArtifactReference {
        registry: "registry.example.org".into(),
        repository: "rustok/native".into(),
        digest: digest_bytes(data),
    }
}

#[tokio::test]
async fn native_release_test_real_selected_libtest_and_binary_probe_bind_evidence() {
    let fixture = Fixture::new(false);
    let mut publisher = crate::StaticDistributionPublisherConfig::load(
        &fixture.config.publisher_config_path,
        &fixture.config.publisher_config_digest,
    )
    .unwrap();
    publisher.validate_native_signing_mode().unwrap();
    publisher.cosign_signing_mode =
        rustok_build_publication::CosignSigningMode::TransparencyRequired;
    assert!(publisher.validate_native_signing_mode().is_err());
    configure_fixture_checks(&fixture);
    let (binary, digest, _) = fixture.compile().await.unwrap();
    let lock = digest_bytes(SOURCE_LOCK.as_bytes());
    let attempt = fixture.root.join("native-server-execution");
    let (nonce, probe, transcript) = super::super::super::native_release_test::run_checks(
        &fixture.files.workspace,
        &fixture.files.manifest_path,
        &attempt,
        &fixture.plan,
        &fixture.config,
        &binary,
        &digest,
        &lock,
    )
    .await
    .unwrap();
    let expected = native_release_test_cases(&fixture.plan).unwrap();
    assert_eq!(expected.len(), 8);
    validate_native_release_test_transcript(&expected, &transcript).unwrap();
    assert!(!transcript.contains("unrelated_general_case"));
    assert!(probe.matches_challenge(nonce));
    assert_eq!(
        fs::read(attempt.join("native-release-test-transcript.txt")).unwrap(),
        transcript.as_bytes()
    );
    // The released executable is the same one that completed the probe.
    assert_eq!(digest_file(&binary).unwrap(), digest);
    // Replaying a completed isolated test stage does not run tests a second time.
    assert!(
        super::super::super::native_release_test::run_checks(
            &fixture.files.workspace,
            &fixture.files.manifest_path,
            &attempt,
            &fixture.plan,
            &fixture.config,
            &binary,
            &digest,
            &lock,
        )
        .await
        .is_err()
    );

    let identity = NativeServerBuildIdentity {
        binding: NativeCandidateOverlayBinding {
            build_id: uuid::Uuid::new_v4(),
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
        lease_id: uuid::Uuid::new_v4(),
        worker_id: uuid::Uuid::new_v4(),
        source_lock_digest: lock,
        toolchain_digest: fixture.config.toolchain_digest.clone(),
        publisher_config_digest: fixture.config.publisher_config_digest.clone(),
        target: fixture.config.build_target.clone(),
        admin_assets_digest: None,
    };
    let inventory = NativeServerInventory::new(
        identity.clone(),
        vec![NativeServerFile {
            name: "rustok-server".into(),
            media_type: rustok_modules::NATIVE_SERVER_LAYER_MEDIA_TYPE.into(),
            digest,
            bytes: fs::metadata(&binary).unwrap().len(),
            mode: 0o755,
        }],
    )
    .unwrap();
    let server = reference(b"server");
    let signature = reference(b"signature");
    let build = NativeServerBuildEvidenceReference {
        artifact: reference(b"build"),
        signature: reference(b"build-signature"),
    };
    let test_ref = NativeReleaseTestEvidenceReference {
        artifact: reference(b"tests"),
        signature: reference(b"test-signature"),
    };
    test_ref.validate_for(&server, &signature, &build).unwrap();
    let mut alias = test_ref.clone();
    alias.artifact = build.artifact.clone();
    assert!(alias.validate_for(&server, &signature, &build).is_err());
    let evidence = NativeReleaseTestEvidence::new(
        server.clone(),
        signature.clone(),
        build.clone(),
        inventory.clone(),
        &fixture.plan,
        nonce,
        probe,
        transcript,
    )
    .unwrap();
    let receipt = NativeServerPublicationReceipt {
        command: NativeServerPublicationCommand {
            attempt_id: uuid::Uuid::new_v4(),
            publication_id: uuid::Uuid::new_v4(),
            lease_request: NativeCandidateLeaseRequest {
                build_id: identity.binding.build_id,
                request_id: uuid::Uuid::new_v4(),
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
            source_lock_digest: identity.source_lock_digest.clone(),
            toolchain_digest: identity.toolchain_digest.clone(),
            publisher_config_digest: identity.publisher_config_digest.clone(),
            registry: server.registry.clone(),
            repository: server.repository.clone(),
            signer_identity: "fixture".into(),
            include_iggy: false,
        },
        inventory: inventory.clone(),
    };
    let bytes = evidence.encode().unwrap();
    let media = rustok_modules::NATIVE_RELEASE_TEST_EVIDENCE_MEDIA_TYPE;
    let manifest_for = |subject: &str, kind: &str| {
        serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": kind,
        "config": {"mediaType":"application/vnd.oci.empty.v1+json","digest":digest_bytes(b"{}"),"size":2},
        "layers": [{"mediaType":kind,"digest":digest_bytes(&bytes),"size":bytes.len()}],
        "subject": {"mediaType":"application/vnd.oci.image.manifest.v1+json","digest":subject,"size":b"server".len()}
    })).unwrap()
    };
    let manifest = manifest_for(&server.digest, media);
    let descriptor = rustok_modules::native_release_test_evidence_descriptor(
        &server,
        &reference(&manifest),
        b"server",
        &manifest,
    )
    .unwrap();
    assert_eq!(descriptor.digest, digest_bytes(&bytes));
    assert_eq!(descriptor.bytes, bytes.len() as u64);
    for wrong in [
        manifest_for(&digest_bytes(b"foreign-server"), media),
        manifest_for(
            &server.digest,
            rustok_modules::NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE,
        ),
    ] {
        assert!(
            rustok_modules::native_release_test_evidence_descriptor(
                &server,
                &reference(&wrong),
                b"server",
                &wrong,
            )
            .is_err()
        );
    }

    assert_eq!(
        NativeReleaseTestEvidence::verify_for(&bytes, &receipt, &build, &fixture.plan).unwrap(),
        evidence
    );
    let original: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    for (path, replacement) in [
        (
            "/inventory/identity/lease_id",
            serde_json::json!(uuid::Uuid::new_v4()),
        ),
        ("/covered_roles", serde_json::json!([])),
        (
            "/covered_role_set_digest",
            serde_json::json!(digest_bytes(b"wrong-role-set")),
        ),
        (
            "/build_evidence/artifact/digest",
            serde_json::json!(digest_bytes(b"foreign")),
        ),
        ("/transcript", serde_json::json!("running 0 tests")),
        ("/startup_probe/nonce", serde_json::json!(uuid::Uuid::nil())),
        ("/cargo_args", serde_json::json!(["test", "--workspace"])),
    ] {
        let mut changed = original.clone();
        *changed.pointer_mut(path).unwrap() = replacement;
        assert!(
            NativeReleaseTestEvidence::verify_for(
                &serde_json::to_vec(&changed).unwrap(),
                &receipt,
                &build,
                &fixture.plan
            )
            .is_err(),
            "{path}"
        );
    }
    let roles = native_release_test_roles(&fixture.plan, &inventory).unwrap();
    assert_eq!(
        roles.iter().map(|r| r.role).collect::<Vec<_>>(),
        vec![
            ModuleStaticDistributionRole::Monolith,
            ModuleStaticDistributionRole::Api,
            ModuleStaticDistributionRole::Worker,
            ModuleStaticDistributionRole::Registry
        ]
    );
    let subset = evidence
        .select_covered_roles(
            &fixture.plan,
            &[
                ModuleStaticDistributionRole::Api,
                ModuleStaticDistributionRole::Worker,
            ],
        )
        .unwrap();
    assert_eq!(subset.roles.len(), 2);
    assert_ne!(subset.role_set_digest, evidence.covered_role_set_digest);
    for missing_or_invalid in [
        vec![],
        vec![ModuleStaticDistributionRole::StorefrontSsr],
        vec![
            ModuleStaticDistributionRole::Worker,
            ModuleStaticDistributionRole::Api,
        ],
        vec![
            ModuleStaticDistributionRole::Api,
            ModuleStaticDistributionRole::Api,
        ],
    ] {
        assert!(
            evidence
                .select_covered_roles(&fixture.plan, &missing_or_invalid)
                .is_err()
        );
    }
    let mut surfaces = fixture.plan.clone();
    surfaces
        .cargo_features
        .extend(["embed-admin".into(), "embed-storefront".into()]);
    assert_eq!(native_release_test_cases(&surfaces).unwrap().len(), 12);
    assert!(native_release_test_roles(&surfaces, &inventory).is_err());
}

#[test]
fn native_release_test_rejects_zero_ignored_extra_duplicate_or_forged_results() {
    let cases = vec!["a::test".to_owned(), "b::test".to_owned()];
    let valid = "running 2 tests\ntest a::test ... ok\ntest b::test ... ok\n\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 7 filtered out; finished in 0.01s\n";
    validate_native_release_test_transcript(&cases, valid).unwrap();
    for bad in [
        valid.replace("running 2 tests", "running 0 tests"),
        valid.replace("test b::test ... ok", "test b::test ... ignored"),
        valid.replace("test b::test ... ok", "test a::test ... ok"),
        valid.replace("test b::test ... ok", "test another::test ... ok"),
        valid.replace("0 ignored", "1 ignored"),
        valid.replace("0 failed", "1 failed"),
        valid.replace("2 passed", "0 passed"),
        valid.replace("test result: ok.", "test result: FAILED."),
        format!("{valid}test another::test ... ok\n"),
    ] {
        assert!(validate_native_release_test_transcript(&cases, &bad).is_err());
    }
}
