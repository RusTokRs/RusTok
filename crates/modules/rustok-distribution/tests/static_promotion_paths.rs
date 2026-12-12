use std::{fs, path::PathBuf, process::Command};

use rustok_distribution::generate_static_distribution;
use rustok_modules::{
    ModuleStaticDistributionBuild, ModuleStaticDistributionBuildStatus,
    ModuleStaticDistributionExecutorMode, ModuleStaticDistributionItem,
    ModuleStaticDistributionPreparationSource, ModuleStaticDistributionWorkItem,
    module_static_distribution_composition_digest,
};
use uuid::Uuid;

struct FixtureDirectory(PathBuf);

impl FixtureDirectory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("rustok-static-promotion-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cargo_finds_generated_native_package_at_the_worker_materialization_path() {
    let digest = format!("sha256:{}", "a".repeat(64));
    let source_reference = format!("cas://{digest}");
    let target = "x86_64-unknown-linux-gnu";
    let claim_id = Uuid::from_u128(1);
    let package = "external-classifieds-fixture";
    let items = vec![ModuleStaticDistributionItem {
        promotion_id: Uuid::from_u128(2),
        promotion_revision: 1,
        release_id: "fixture-release".into(),
        module_slug: "external_classifieds".into(),
        module_version: "0.1.0".into(),
        cargo_package: package.into(),
        entry_type: "NativeClassifieds".into(),
        source_reference: source_reference.clone(),
        source_digest: digest.clone(),
        dependency_lock_digest: digest.clone(),
        executor_mode: ModuleStaticDistributionExecutorMode::StaticNative,
    }];
    let composition_digest = module_static_distribution_composition_digest(
        &source_reference,
        &digest,
        &digest,
        target,
        &items,
    )
    .unwrap();
    let generated = generate_static_distribution(&ModuleStaticDistributionWorkItem {
        claim_id,
        attempt_number: 1,
        lease_expires_at: "2099-01-01T00:00:00Z".parse().unwrap(),
        build: ModuleStaticDistributionBuild {
            distribution_build_id: Uuid::from_u128(3),
            predecessor_build_id: None,
            composition_revision: 1,
            composition_digest,
            platform_source_reference: source_reference,
            platform_source_digest: digest.clone(),
            toolchain_digest: digest,
            build_target: target.into(),
            preparation_source: ModuleStaticDistributionPreparationSource::Built,
            bootstrap_receipt_digest: None,
            status: ModuleStaticDistributionBuildStatus::Running,
            requested_by: Uuid::from_u128(4),
            attempt_count: 1,
            active_claim_id: Some(claim_id),
            claimed_by: Some("fixture-runner".into()),
            result: None,
            failure: None,
            completion_digest: None,
            items,
        },
    })
    .unwrap();

    let fixture = FixtureDirectory::new();
    let source = &generated.manifest.sources[0];
    let native_manifest = format!("{}/Cargo.toml", source.materialization_path);
    let distribution_manifest = &generated.manifest.cargo_manifest_path;
    fixture.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"crates/modules/rustok-distribution\"]\n",
    );
    fixture.write(
        &native_manifest,
        &format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
    );
    fixture.write(
        &format!("{}/src/lib.rs", source.materialization_path),
        "pub struct NativeClassifieds;\n",
    );
    fixture.write(distribution_manifest, &format!("[package]\nname = \"rustok-distribution\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[dependencies]\n{}", generated.cargo_dependencies_toml));
    fixture.write(
        &generated.manifest.registry_source_path,
        &generated.registry_source,
    );
    let distribution_lib = PathBuf::from(distribution_manifest)
        .with_file_name("src")
        .join("lib.rs");
    fixture.write(distribution_lib.to_str().unwrap(), "");

    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--offline", "--format-version", "1"])
        .current_dir(&fixture.0)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "Cargo could not resolve the promoted package: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let found = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"].as_str() == Some(package))
        .unwrap();
    let resolved = PathBuf::from(found["manifest_path"].as_str().unwrap())
        .canonicalize()
        .unwrap();
    assert_eq!(
        resolved,
        fixture.0.join(native_manifest).canonicalize().unwrap()
    );
}
