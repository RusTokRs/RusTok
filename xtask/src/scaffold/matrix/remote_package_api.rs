use super::{
    GENERATED_POSTGRES_URL, Matrix,
    local_package_registry::{REGISTRY, Registry, stage_source},
    port_api, preview_cargo,
    remote_package_consumer::{consumer_manifest, write_probe},
    remote_port_api::{FIXTURE, OWNER, PORTS},
    remote_release_api as release,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value as Json, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use toml::Value;

const CASE: &str = "postgres_generated_remote_registry_package_contract";
pub(super) const PACKAGE_DIRS: &[(&str, &str)] = &[
    ("fluent-syntax", "crates/utils/fluent-syntax-vendored"),
    ("fluent-bundle", "crates/utils/fluent-bundle-vendored"),
    ("rustok-ui-i18n", "crates/ui/rustok-ui-i18n"),
    ("rustok-api", "crates/libs/rustok-api"),
];

pub(super) fn preview(offline: bool, postgres: bool) -> Json {
    json!({
        "profile": "generated-remote-package-api-tests-only", "fixture": FIXTURE,
        "requires_postgres": true, "postgres_selected": postgres,
        "registry": "disposable file:// Git index; real Cargo .crate archives and checksums; no remote publish API",
        "external_services": [format!("disposable PostgreSQL via {GENERATED_POSTGRES_URL}"), "OpenSSL ephemeral CA plus actual supervised TLS owner", "Git and ordinary Cargo dependencies from registry cache or crates.io"],
        "package": preview_cargo(offline,"package",&["--registry",REGISTRY,"--allow-dirty","--no-verify","--manifest-path","<standalone>/Cargo.toml"]),
        "foundation_packages": PACKAGE_DIRS.iter().map(|p|p.0).collect::<Vec<_>>(),
        "ports": [ "initial workspace version", "compatible patch upgrade", "corrupted next patch (checksum negative)" ],
        "consumer": ["registry-only manifest and lockfile", "locked old after yank", "fresh old version refused", "explicit patch update", "corrupt archive refused", "build both real independent executables"],
        "positive": preview_cargo(offline,"test",&["--locked","--manifest-path","<disposable>/package-supervisor/Cargo.toml","--test","release_artifacts",CASE,"--","--exact","--ignored"]),
        "boundary": "isolated Cargo source package lifecycle and real TLS runtime; not signed production registry publish, module control-plane install or public deployment"
    })
}

pub(super) fn output(command: &mut Command, label: &str) -> Result<Output> {
    let result = command
        .output()
        .with_context(|| format!("Cannot execute {label}"))?;
    ensure!(
        result.status.success(),
        "{label} failed:\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(result)
}

fn versions(workspace: &Value, source: &Path) -> Result<BTreeMap<String, String>> {
    let mut versions = BTreeMap::new();
    let workspace_version = workspace["workspace"]["package"]["version"]
        .as_str()
        .context("Missing workspace version")?;
    for (name, path) in PACKAGE_DIRS {
        let manifest: Value =
            toml::from_str(&fs::read_to_string(source.join(path).join("Cargo.toml"))?)?;
        let version = manifest["package"]["version"]
            .as_str()
            .unwrap_or(workspace_version);
        semver::Version::parse(version)?;
        versions.insert((*name).into(), version.into());
    }
    versions.insert(PORTS.into(), workspace_version.into());
    Ok(versions)
}

impl Matrix {
    pub(super) fn generated_remote_package_api_tests(&self, scratch: &Path) -> Result<()> {
        self.generate_with_matching_previews(FIXTURE)?;
        // Resolve the new generated workspace members before copying its lock.
        output(
            self.cargo_process("tree").args([
                "-p",
                OWNER,
                "--no-default-features",
                "--features",
                "service",
                "--edges",
                "normal,build",
            ]),
            "Generated owner lock resolution",
        )?;
        let workspace: Value =
            toml::from_str(&fs::read_to_string(self.source.join("Cargo.toml"))?)?;
        let versions = versions(&workspace, &self.source)?;
        let old = versions[PORTS].clone();
        let mut next = semver::Version::parse(&old)?;
        next.patch = next.patch.checked_add(1).context("Version overflow")?;
        let new = next.to_string();
        next.patch = next.patch.checked_add(1).context("Version overflow")?;
        let corrupt = next.to_string();
        let generated = self.source.join("crates/modules").join(OWNER);
        let root_lock = self.source.join("Cargo.lock");
        let registry = Registry::new(&scratch.join("cargo-fixture-registry"))?;
        let packaging = scratch.join("package-sources");
        fs::create_dir(&packaging)?;
        let mut artifacts = BTreeMap::new();
        for (name, path) in PACKAGE_DIRS {
            let stage = packaging.join(format!("{name}-{}", versions[*name]));
            stage_source(
                &workspace,
                &self.source.join(path),
                &stage,
                &versions[*name],
                &versions,
                &root_lock,
            )?;
            let digest = registry.package(
                &mut self.cargo_process("package"),
                &stage,
                name,
                &versions[*name],
            )?;
            artifacts.insert(format!("{name}-{}", versions[*name]), digest);
        }
        let package_ports = |version: &str| -> Result<String> {
            let stage = packaging.join(format!("{PORTS}-{version}"));
            stage_source(
                &workspace,
                &generated.join("ports"),
                &stage,
                version,
                &versions,
                &root_lock,
            )?;
            registry.package(&mut self.cargo_process("package"), &stage, PORTS, version)
        };
        artifacts.insert(format!("{PORTS}-{old}"), package_ports(&old)?);

        let consumer = scratch.join("registry-consumer");
        fs::create_dir_all(consumer.join("src"))?;
        fs::write(
            consumer.join("Cargo.toml"),
            consumer_manifest(&workspace, &versions, &format!("~{old}"))?,
        )?;
        fs::copy(
            generated.join("tests/record/port_consumer.rs"),
            consumer.join("src/lib.rs"),
        )?;
        fs::write(consumer.join("src/main.rs"), release::CLIENT)?;
        fs::copy(&root_lock, consumer.join("Cargo.lock"))?;
        output(
            &mut self.registry_command(&registry, "tree", &consumer),
            "Initial registry resolution",
        )?;
        self.registry_consumer_graph(&registry, &consumer, &versions, &old)?;
        let lock = consumer.join("Cargo.lock");
        let old_lock = release::sha256(&lock)?;

        let build_client = |directory: &Path| -> Result<PathBuf> {
            self.build_named_artifact(
                self.registry_command(&registry, "build", directory).args([
                    "--locked",
                    "--bin",
                    release::CLIENT_BIN,
                    "--message-format=json-render-diagnostics",
                ]),
                release::CLIENT_BIN,
                "debug",
            )
        };
        let bundle = scratch.join("installed-registry-artifacts");
        let first = build_client(&consumer)?;
        let first = release::stage(
            &first,
            &bundle
                .join("consumer")
                .join(format!("consumer{}", std::env::consts::EXE_SUFFIX)),
        )?;
        artifacts.insert(format!("{PORTS}-{new}"), package_ports(&new)?);
        registry.yank(PORTS, &old)?;
        // A new resolution refuses a yanked exact version. The existing
        // locked consumer can still rebuild the old archive unchanged.
        let refused = scratch.join("yanked-package-probe");
        write_probe(&refused, &workspace, &versions, &old)?;
        let blocked = self
            .registry_command(&registry, "generate-lockfile", &refused)
            .output()?;
        let log = String::from_utf8_lossy(&blocked.stderr);
        ensure!(
            !blocked.status.success() && log.contains("yanked") && log.contains(&old),
            "Expected fresh exact yanked-version refusal:\n{log}"
        );
        let still_old = build_client(&consumer)?;
        ensure!(
            release::sha256(&lock)? == old_lock
                && release::sha256(&still_old)? == first["sha256"].as_str().unwrap(),
            "Locked consumer silently changed after registry update"
        );
        println!("Fresh yanked version refused; existing lock and executable unchanged.");

        output(
            self.registry_command(&registry, "update", &consumer).args([
                "-p",
                PORTS,
                "--precise",
                &new,
            ]),
            "Explicit registry patch upgrade",
        )?;
        self.registry_consumer_graph(&registry, &consumer, &versions, &new)?;
        let upgraded = build_client(&consumer)?;
        let upgraded = release::stage(
            &upgraded,
            &bundle
                .join("consumer-next")
                .join(format!("consumer{}", std::env::consts::EXE_SUFFIX)),
        )?;
        ensure!(
            upgraded["sha256"] != first["sha256"],
            "Consumer patch upgrade did not change executable"
        );
        artifacts.insert(format!("{PORTS}-{corrupt}"), package_ports(&corrupt)?);
        registry.corrupt_archive(PORTS, &corrupt)?;
        let corrupt_probe = scratch.join("corrupt-package-probe");
        write_probe(&corrupt_probe, &workspace, &versions, &corrupt)?;
        output(
            &mut self.registry_command(&registry, "generate-lockfile", &corrupt_probe),
            "Corrupt-version index resolution",
        )?;
        let rejected = self
            .registry_command(&registry, "fetch", &corrupt_probe)
            .arg("--locked")
            .output()?;
        let log = String::from_utf8_lossy(&rejected.stderr);
        ensure!(
            !rejected.status.success()
                && log.to_ascii_lowercase().contains("checksum")
                && log.contains(PORTS)
                && log.contains(&corrupt),
            "Expected actual Cargo archive checksum mismatch:\n{log}"
        );
        println!("Corrupted registry package refused by Cargo checksum verification.");

        let owner_graph = output(
            self.cargo_process("tree").args([
                "--locked",
                "-p",
                OWNER,
                "--no-default-features",
                "--features",
                "service",
                "--edges",
                "normal,build",
                "--prefix",
                "none",
                "--format",
                "{p}|{f}",
            ]),
            "owner production graph",
        )?;
        let graph = String::from_utf8(owner_graph.stdout)?;
        release::verify_port_features(&graph, "grpc-server", "grpc-client")?;
        let normal = graph
            .lines()
            .map(|l| l.split('|').next().unwrap_or(l))
            .collect::<Vec<_>>()
            .join("\n");
        port_api::assert_absent(
            &normal,
            &[
                "rustok-server",
                "rustok-distribution",
                "rustok-blog",
                "rustok-product",
                "rustok-admin",
                "rustok-storefront",
                "async-graphql",
                "leptos",
            ],
        )?;
        let owner = self.build_named_artifact(
            self.cargo_process("build").args([
                "--locked",
                "-p",
                OWNER,
                "--no-default-features",
                "--features",
                "service",
                "--bin",
                release::OWNER_BIN,
                "--message-format=json-render-diagnostics",
            ]),
            release::OWNER_BIN,
            "debug",
        )?;
        let owner = release::stage(
            &owner,
            &bundle
                .join("owner")
                .join(format!("owner{}", std::env::consts::EXE_SUFFIX)),
        )?;
        let evidence = json!({"profile":"package","owner":owner,"consumer":first,"consumer_next":upgraded,"old_version":old,"new_version":new,"archive_sha256":artifacts,"old_lock_sha256":old_lock,"upgraded_lock_sha256":release::sha256(&lock)?});
        fs::write(
            bundle.join("manifest.json"),
            serde_json::to_vec_pretty(&evidence)?,
        )?;
        println!("Package lifecycle artifacts: {evidence}");

        let supervisor = scratch.join("package-supervisor");
        fs::create_dir_all(supervisor.join("src"))?;
        fs::create_dir_all(supervisor.join("tests/support"))?;
        fs::write(
            supervisor.join("Cargo.toml"),
            release::manifest(&workspace, true)?,
        )?;
        fs::write(supervisor.join("src/lib.rs"), "")?;
        fs::copy(&root_lock, supervisor.join("Cargo.lock"))?;
        fs::write(
            supervisor.join("tests/release_artifacts.rs"),
            release::SUPERVISOR,
        )?;
        for file in ["fixtures.rs", "tls_identity.rs"] {
            fs::copy(
                generated.join("tests/record").join(file),
                supervisor.join("tests/support").join(file),
            )?;
        }
        let supervisor_manifest = supervisor.join("Cargo.toml");
        let supervisor_manifest = supervisor_manifest
            .to_str()
            .context("Invalid package supervisor manifest path")?;
        output(
            self.cargo_process("tree")
                .args(&port_api::external_graph(supervisor_manifest)[1..]),
            "Supervisor lock resolution",
        )?;
        let result = self
            .cargo_process("test")
            .args([
                "--locked",
                "--manifest-path",
                supervisor_manifest,
                "--test",
                "release_artifacts",
                CASE,
                "--",
                "--exact",
                "--ignored",
            ])
            .env("RUSTOK_SCAFFOLD_RELEASE_BUNDLE", fs::canonicalize(&bundle)?)
            .output()?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        ensure!(
            result.status.success()
                && log.contains(&format!("test {CASE} ... ok"))
                && log.contains("test result: ok. 1 passed; 0 failed"),
            "Registry package runtime failed:\n{log}"
        );
        println!("Generated API contract {CASE}: 1 passed, 0 failed.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_preview_and_consumer_have_no_paths() {
        let workspace: Value = toml::from_str(include_str!("../../../../Cargo.toml")).unwrap();
        let versions = BTreeMap::from([
            ("rustok-api".into(), "0.1.0".into()),
            (PORTS.into(), "0.1.0".into()),
        ]);
        let manifest: Value =
            toml::from_str(&consumer_manifest(&workspace, &versions, "~0.1.0").unwrap()).unwrap();
        assert!(manifest.get("patch").is_none());
        assert!(manifest["dependencies"][PORTS].get("path").is_none());
        assert_eq!(
            manifest["dependencies"][PORTS]["registry"].as_str(),
            Some(REGISTRY)
        );
        assert_eq!(
            manifest["dependencies"]["rustok-api"]["registry"].as_str(),
            Some(REGISTRY)
        );
        let plan = preview(false, true);
        assert!(plan["positive"].to_string().contains(CASE));
        assert!(
            plan["registry"]
                .as_str()
                .unwrap()
                .contains("no remote publish API")
        );
    }
}
