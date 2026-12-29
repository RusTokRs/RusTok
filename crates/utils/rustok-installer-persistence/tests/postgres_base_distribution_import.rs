use std::{error::Error, io::Write};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{Duration, Utc};
use ed25519_dalek::{Signer, SigningKey};
use rustok_installer::{
    AdminBootstrap, InstallBootstrapPort, InstallComposition, InstallDistributionBinding,
    InstallDistributionPreparation, InstallDistributionPreparationRequest, InstallPlan,
    InstallSchemaPort, InstancePlacement, SecretValue, TenantBootstrap,
    distribution_deployment_request, load_base_distribution_receipt,
};
use rustok_installer_persistence::{
    SeaOrmInstallerPorts, observe_install_distribution_deployment,
    submit_install_distribution_rollout,
};
use rustok_migrations::{Migrator, verification::validate_journal};
use rustok_modules::{
    MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT, ModuleCommandContext,
    ModuleStaticDistributionBootstrapPreparation, ModuleStaticDistributionBootstrapReceipt,
    ModuleStaticDistributionBootstrapReceiptPayload, ModuleStaticDistributionBuildEvidence,
    ModuleStaticDistributionExecutorMode, ModuleStaticDistributionItem,
    ModuleStaticDistributionReleaseAdmission, ModuleStaticDistributionRole,
    ModuleStaticDistributionRoleArtifact, ModuleStaticDistributionRolloutRequest,
    module_static_distribution_composition_digest, resolve_static_distribution_install_binding,
};
use rustok_modules::{
    ModuleControlPlane, ModuleReconciliationEvidence, ModuleReconciliationPhase,
    ModuleStaticDistributionAgentPort, ModuleStaticDistributionAssignment,
    ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRelease,
    ModuleStaticDistributionRolloutAuthorizer, ModuleStaticDistributionRolloutError,
    ModuleStaticDistributionRolloutReceipt, ModuleStaticDistributionRolloutStatus,
    ModuleStaticDistributionTopologyResolveError, ModuleStaticDistributionTopologyResolver,
    ModuleStaticDistributionTopologySnapshot, module_static_distribution_topology_digest,
};
#[cfg(target_os = "linux")]
use rustok_test_utils::postgres_fixture::{PostgresDatabase, with_postgres_databases};
use rustok_test_utils::{
    assert_postgres_table_missing, connect_postgres, postgres_database_url,
    postgres_fixture::with_postgres_database, unique_postgres_database_name,
};
use sea_orm_migration::MigratorTrait;
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[cfg(target_os = "linux")]
#[path = "support/native_handoff.rs"]
mod native_handoff;

#[tokio::test]
#[ignore = "requires isolated PostgreSQL and RUSTOK_MIGRATION_SMOKE_ADMIN_URL"]
async fn postgres_signed_base_distribution_survives_install_schema()
-> Result<(), Box<dyn Error + Send + Sync>> {
    verify_signed_base_distribution(
        #[cfg(target_os = "linux")]
        None,
    )
    .await
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires disposable PostgreSQL and native execution mTLS fixtures"]
async fn postgres_native_health_handoff_records_healthy_without_active()
-> Result<(), Box<dyn Error + Send + Sync>> {
    verify_signed_base_distribution(Some(native_handoff::Fixture::from_env()?)).await
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires isolated PostgreSQL, pg_dump/pg_restore, and the live controller TLS fixture"]
async fn prepared_core_submits_only_for_the_verified_postgres_target()
-> Result<(), Box<dyn Error + Send + Sync>> {
    use rustok_artifact_node_transport::GrpcInstallerController;
    use rustok_installer::InstallDeploymentPort;
    use rustok_installer_persistence::{
        CORE_INSTALL_PREPARATION_CONTRACT, CoreInstallPreparation, CoreInstallPreparationPayload,
        CoreInstallTarget, InstallerDeployment, InstallerOperationsTools, PreparedCoreFiles,
    };
    use rustok_modules::{
        CURRENT_OPERATIONS_TOOL_PROTOCOL, OPERATIONS_TOOL_RELEASE_CONTRACT, OperationsToolRelease,
        OperationsToolReleasePayload,
    };
    use rustok_worker_transport::MutualTlsClientConfig;
    use std::{net::TcpListener, path::PathBuf, process::Stdio, time::Duration as StdDuration};
    use tokio::{
        process::Command,
        time::{sleep, timeout},
    };

    async fn fixture_output(
        fixture: &PostgresDatabase,
        command: &mut Command,
        limit: StdDuration,
    ) -> Result<std::process::Output, Box<dyn Error + Send + Sync>> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = fixture.spawn_child(command)?;
        Ok(timeout(limit, child.wait_with_output_bounded(16 * 1024 * 1024)).await??)
    }

    async fn probe_composition(
        binary: &std::path::Path,
    ) -> Result<rustok_runtime::NativeStartupProbeResponse, Box<dyn Error + Send + Sync>> {
        let nonce = Uuid::new_v4();
        let output = timeout(
            StdDuration::from_secs(15),
            Command::new(binary)
                .env_clear()
                .args([
                    rustok_runtime::NATIVE_STARTUP_PROBE_COMMAND,
                    &nonce.to_string(),
                ])
                .kill_on_drop(true)
                .output(),
        )
        .await??;
        assert!(
            output.status.success(),
            "offline composition identity failed"
        );
        let identity: rustok_runtime::NativeStartupProbeResponse =
            serde_json::from_slice(&output.stdout)?;
        assert!(identity.matches_challenge(nonce));
        Ok(identity)
    }

    let stock_cli = std::env::var_os("RUSTOK_STOCK_INSTALL_CLI_BINARY").map(PathBuf::from);
    let other_server =
        std::env::var_os("RUSTOK_STOCK_INSTALL_OTHER_PROFILE_SERVER").map(PathBuf::from);
    if other_server.is_some() && stock_cli.is_none() {
        return Err("the other profile check requires the stock installer CLI".into());
    }
    let profile = std::env::var("RUSTOK_STOCK_INSTALL_PROFILE").unwrap_or_else(|_| "core".into());
    if !matches!(profile.as_str(), "core" | "digital_case" | "content") {
        return Err("unsupported stock install fixture profile".into());
    }
    let content = profile == "content";
    let digital_case = profile == "digital_case";
    let demo_mode = match std::env::var("RUSTOK_STOCK_INSTALL_DEMO_MODE") {
        Ok(value) if content && stock_cli.is_some() && value == "on" => Some(true),
        Ok(value) if content && stock_cli.is_some() && value == "off" => Some(false),
        Ok(_) => return Err("demo mode requires stock Content with on or off".into()),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => return Err(error.into()),
    };
    let native_image =
        std::env::var_os("RUSTOK_NATIVE_STARTUP_PROBE_TEST_BINARY").map(PathBuf::from);
    let stock = if stock_cli.is_some() {
        let core = native_image.clone().ok_or("Core server binary missing")?;
        let agent = PathBuf::from(
            std::env::var_os("RUSTOK_NATIVE_FIRST_INSTALL_AGENT_BINARY")
                .ok_or("Core agent binary missing")?,
        );
        let fixture = native_handoff::Fixture::from_executable(core.clone())?;
        let identity = probe_composition(&core).await?;
        Some((core, agent, fixture, identity))
    } else {
        None
    };
    // The same image selector supports a bounded prepared-only acceptance.
    // Supplying it without a stock CLI never launches the serving/agent path.
    // Observe the selected executable without modifying the caller's artifact.
    let prepared_image = if stock.is_none() {
        native_image.map(|image| image.canonicalize()).transpose()?
    } else {
        None
    };
    let admin_url = std::env::var("RUSTOK_PREPARED_CORE_TEST_ADMIN_URL")?;
    let pg_bin =
        PathBuf::from(std::env::var_os("RUSTOK_PREPARED_CORE_TEST_PG_BIN").ok_or("PG bins")?);
    let controller = PathBuf::from(
        std::env::var_os("RUSTOK_PREPARED_CORE_TEST_CONTROLLER").ok_or("controller binary")?,
    );
    let tls = PathBuf::from(
        std::env::var_os("RUSTOK_INSTALLER_CONTROLLER_TEST_TLS_DIR").ok_or("TLS fixture")?,
    );
    let tmp = tempfile::tempdir()?;
    let db_name = unique_postgres_database_name("core_prepared");
    let restore_name = unique_postgres_database_name("core_rehearsal");
    let restore_evidence_reference = format!("fixture:successful-restore:{restore_name}");
    with_postgres_databases(&admin_url, [&db_name, &restore_name], move |[source_fixture, restore_fixture]| async move {
        let db_url = source_fixture.url().to_owned();
        let restore_url = restore_fixture.url().to_owned();
        let backup = tmp.path().join("source.dump");
        let dumped = fixture_output(&source_fixture, Command::new(pg_bin.join("pg_dump"))
            .args(["--format=custom", "--dbname", &db_url])
            .arg("--file")
            .arg(&backup), StdDuration::from_secs(120)).await?;
        if !dumped.status.success() {
            return Err("failed to archive the disposable target".into());
        }
        let restored = fixture_output(&restore_fixture, Command::new(pg_bin.join("pg_restore"))
            .args(["--exit-on-error", "--dbname", &restore_url])
            .arg(&backup), StdDuration::from_secs(120)).await?;
        if !restored.status.success() {
            return Err("failed to rehearse recovery into a separate database".into());
        }

        let target_db = source_fixture.connection();
        let wrong_db = restore_fixture.connection();
        assert_postgres_table_missing(&target_db, "users").await?;
        assert_postgres_table_missing(&wrong_db, "users").await?;
        let hash = |bytes: &[u8]| format!("sha256:{}", hex::encode(Sha256::digest(bytes)));
        let signer = SigningKey::from_bytes(&[38; 32]);
        let public_key = signer.verifying_key().to_bytes();
        let signer_digest = hash(&public_key);
        let now = Utc::now();
        let signed = |payload: &serde_json::Value| -> Result<String, Box<dyn Error + Send + Sync>> {
            let bytes = rustok_api::manifest_hash::canonical_json_bytes(payload)?;
            Ok(STANDARD.encode(signer.sign(&bytes).to_bytes()))
        };
        let package = tmp.path().join("ops-package");
        let reconciler = tmp.path().join("ops-reconciler");
        let agent = stock.as_ref().map(|x| x.1.clone()).unwrap_or_else(|| tmp.path().join("ops-agent"));
        let monolith = stock.as_ref().map(|x| x.0.clone()).unwrap_or_else(|| tmp.path().join("core-staged"));
        for (path, value) in [
            (&package, "package identity fixture"),
            (&reconciler, "reconciler identity fixture"),
        ] {
            std::fs::write(path, value)?;
        }
        if stock.is_none() {
            std::fs::write(&agent, "agent identity fixture")?;
            if let Some(image) = &prepared_image {
                std::fs::copy(image, &monolith)?;
            } else {
                // A real test process implements only the bounded startup
                // challenge. It never serves or connects to PostgreSQL.
                std::fs::write(&monolith, br#"#!/bin/sh
test "$1" = native-startup-probe || exit 1
printf '{"nonce":"%s","composition_revision":"rustok-distribution@prepared-core-fixture","composition_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}' "$2"
"#)?;
            }
        }
        let prepared_identity = if prepared_image.is_some() {
            Some(probe_composition(&monolith).await?)
        } else {
            None
        };
        let operations = OperationsToolReleasePayload {
            contract: OPERATIONS_TOOL_RELEASE_CONTRACT.into(),
            release_id: Uuid::new_v4(),
            version: "prepared-core-fixture".into(),
            protocol_revision: CURRENT_OPERATIONS_TOOL_PROTOCOL,
            package_digest: hash(&std::fs::read(&package)?),
            controller_digest: hash(&std::fs::read(&controller)?),
            reconciler_digest: hash(&std::fs::read(&reconciler)?),
            agent_digest: hash(&std::fs::read(&agent)?),
            signer_key_digest: signer_digest.clone(),
            issued_at: now - Duration::minutes(1),
            expires_at: now + Duration::hours(1),
        };
        let operations = OperationsToolRelease {
            signature: signed(&serde_json::to_value(&operations)?)?,
            payload: operations,
        };
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?.to_string();
        drop(listener);
        let fingerprint = std::fs::read_to_string(tls.join("allowed.sha256"))?;
        let identity = serde_json::json!({
            "release": &operations,
            "trusted_signer_public_key": STANDARD.encode(public_key),
            "allowed_certificate_fingerprints": [fingerprint.trim()],
        });
        let mut controller_command = Command::new(&controller);
        controller_command
            .env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_INSTALLER_IDENTITY_JSON",
                identity.to_string(),
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_DATABASE_URL",
                "invalid-ambient-dsn",
            )
            .env_remove("RUSTOK_ARTIFACT_NODE_CONTROLLER_AGENT_IDENTITIES_JSON")
            .env_remove("RUSTOK_ARTIFACT_NODE_CONTROLLER_NATIVE_AGENT_IDENTITIES_JSON")
            .env("RUSTOK_ARTIFACT_NODE_CONTROLLER_LISTEN_ADDR", &address)
            .env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_SERVER_CERT_PEM",
                tls.join("server.crt"),
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_SERVER_KEY_PEM",
                tls.join("server.key"),
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_CLIENT_CA_PEM",
                tls.join("ca.crt"),
            )
            .stdin(Stdio::null());
        let process = source_fixture.spawn_child(&mut controller_command)?;
        let tls_config = MutualTlsClientConfig::new(
            std::fs::read(tls.join("allowed.crt"))?,
            std::fs::read(tls.join("allowed.key"))?,
            std::fs::read(tls.join("ca.crt"))?,
            "localhost",
        )?;
        let client = GrpcInstallerController::new(format!("https://{address}"), &tls_config)?;
        timeout(StdDuration::from_secs(15), async {
            while client.verify_identity(&operations.payload).await.is_err() {
                sleep(StdDuration::from_millis(100)).await;
            }
        })
        .await?;
        let artifact_digest = match &stock {
            Some((_, _, fixture, _)) => fixture.digest.clone(),
            None => native_handoff::executable_digest(&monolith)?,
        };
        let (binding, base_key) = if let Some((_, _, _, identity)) = &stock {
            signed_base_distribution_for(artifact_digest.clone(), &identity.composition_revision, &identity.composition_hash)?
        } else if let Some(identity) = &prepared_identity {
            signed_base_distribution_for(artifact_digest.clone(), &identity.composition_revision, &identity.composition_hash)?
        } else {
            signed_base_distribution_for(
                artifact_digest.clone(), "rustok-distribution@prepared-core-fixture", &"a".repeat(64),
            )?
        };
        let receipt = binding
            .bootstrap_receipt
            .as_ref()
            .ok_or("missing base bundle")?;
        let mut plan = InstallPlan::production_minimal(
            InstancePlacement::new(tmp.path().join("instance").display().to_string()),
            SecretValue::Plaintext {
                value: db_url.clone(),
            },
            TenantBootstrap {
                slug: "installer".into(),
                name: "Installer".into(),
            },
            AdminBootstrap {
                email: "installer@example.invalid".into(),
                password: SecretValue::Plaintext {
                    value: "fixture-only".into(),
                },
            },
            InstallComposition {
                revision: receipt.payload.host_composition_revision.clone(),
                hash: receipt.payload.host_composition_hash.clone(),
            },
            binding.clone(),
        );
        if stock.is_some() {
            plan.database.url = SecretValue::Reference {
                reference: rustok_installer::SecretRef::parse_cli_value("env:RUSTOK_PILOT_TARGET_DSN")?,
            };
            plan.admin.password = SecretValue::Reference {
                reference: rustok_installer::SecretRef::parse_cli_value("env:RUSTOK_PILOT_ADMIN_PASSWORD")?,
            };
        }
        // Both demo cases explicitly select the same installed content owners and
        // their dependencies. Include the intent in the independently signed plan.
        if let Some(import_demo) = demo_mode {
            plan.modules.enable = [
                "blog", "content", "forum", "media", "navigation", "page_builder", "pages",
                "taxonomy",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect();
            plan.import_demo_data = import_demo;
        }
        let request = InstallDistributionPreparationRequest {
            session_id: Uuid::new_v4(),
            placement: plan.placement.clone(),
            topology: plan.topology.clone(),
            plan_checksum: rustok_installer::checksum_json(
                &rustok_installer::redact_install_plan(&plan),
            )?,
            create_database: false,
        };
        let prep = CoreInstallPreparationPayload {
            contract: CORE_INSTALL_PREPARATION_CONTRACT.to_owned(),
            preparation_id: Uuid::new_v4(),
            placement: request.placement.clone(),
            plan_checksum: request.plan_checksum.clone(),
            topology_checksum: rustok_installer::checksum_json(&request.topology)?,
            target: CoreInstallTarget::inspect(&target_db).await?,
            distribution_release_id: binding.distribution_release_id,
            artifact_digest,
            backup_digest: hash(&std::fs::read(&backup)?),
            restore_evidence_reference,
            operations_release_id: operations.payload.release_id,
            signer_key_digest: signer_digest,
            node_id: Uuid::parse_str(FIXTURE_NODE)?,
            actor_id: Uuid::new_v4(),
            policy_revision: "prepared-core-fixture".into(),
            issued_at: now - Duration::minutes(1),
            expires_at: now + Duration::hours(1),
        };
        let actor = prep.actor_id;
        let preparation = CoreInstallPreparation {
            signature: signed(&serde_json::to_value(&prep)?)?,
            payload: prep,
        };
        let files = PreparedCoreFiles {
            monolith,
            recovery_backup: backup,
        };
        let tools = InstallerOperationsTools {
            release: operations,
            trusted_signer_public_key: STANDARD.encode(public_key),
            package,
            controller,
            reconciler,
            agent,
        };
        if let (Some(cli), Some((_, _, native, identity))) = (&stock_cli, &stock) {
            let external_completion = source_fixture.require_external_completion();
            use std::collections::BTreeMap;
            let layout = rustok_runtime::InstanceLayout::resolve(plan.placement.clone(), tmp.path())?;
            rustok_runtime::prepare_instance_layout(&layout)?;
            let preparation_path = tmp.path().join("operator-signed-preparation.json");
            let receipt_path = tmp.path().join("signed-base-receipt.json");
            let config_path = tmp.path().join("installer-configuration.json");
            std::fs::write(&preparation_path, serde_json::to_vec(&preparation)?)?;
            std::fs::write(&receipt_path, serde_json::to_vec(receipt)?)?;
            let config = serde_json::json!({
                "controller_endpoint": format!("https://{address}"),
                "supervisor_public_key": STANDARD.encode(public_key),
                "preparation": preparation,
                "tools": {
                    "release": tools.release, "trusted_signer_public_key": tools.trusted_signer_public_key,
                    "package": tools.package, "controller": tools.controller, "reconciler": tools.reconciler, "agent": tools.agent
                },
                "files": {"monolith": files.monolith, "recovery_backup": files.recovery_backup},
                "rollout_timeout_secs": 55
            });
            std::fs::write(&config_path, serde_json::to_vec(&config)?)?;
            let source = std::env::var_os("RUSTOK_NATIVE_SERVING_TEST_ENV_FILE").ok_or("pilot host env missing")?;
            let mut env: BTreeMap<String, String> = serde_json::from_slice(&std::fs::read(source)?)?;
            env.insert("DATABASE_URL".into(), db_url.clone());
            env.insert("RUSTOK_CORE_INSTALL_PREPARATION_FILE".into(), preparation_path.display().to_string());
            env.insert("RUSTOK_CORE_INSTALL_SUPERVISOR_PUBLIC_KEY".into(), STANDARD.encode(public_key));
            let owner = ModuleControlPlane::new(target_db.clone());
            let password = format!("Pilot-Aa1!{}", Uuid::new_v4());
            let root = layout.root().to_owned();
            let fixture_db = target_db.clone();
            let selected_modules = plan.modules.enable.join(",");
            let apply_command = |instance_root: &std::path::Path,
                                 signed_receipt: &std::path::Path,
                                 signer_key: &str| {
                let mut command = Command::new(cli);
                command.env_clear()
                    .env("RUSTOK_PILOT_TARGET_DSN", &db_url)
                    .env("RUSTOK_PILOT_ADMIN_PASSWORD", &password)
                    .env("RUSTOK_INSTALL_PREPARED_CORE_CONFIG", &config_path)
                    .env("RUSTOK_INSTALL_BASE_DISTRIBUTION_RECEIPT", signed_receipt)
                    .env("RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY", signer_key)
                    .env("RUSTOK_INSTALL_CONTROLLER_CLIENT_CERT_PEM", tls.join("allowed.crt"))
                    .env("RUSTOK_INSTALL_CONTROLLER_CLIENT_KEY_PEM", tls.join("allowed.key"))
                    .env("RUSTOK_INSTALL_CONTROLLER_SERVER_CA_PEM", tls.join("ca.crt"))
                    .env("RUSTOK_INSTALL_CONTROLLER_SERVER_DOMAIN", "localhost")
                    .args(["install", "apply", "--environment", "production", "--profile", "monolith",
                        "--seed-profile", "minimal", "--secrets-mode", "external-secret",
                        "--tenant-slug", "installer", "--tenant-name", "Installer",
                        "--admin-email", "installer@example.invalid",
                        "--database-secret-ref", "env:RUSTOK_PILOT_TARGET_DSN",
                        "--admin-password-ref", "env:RUSTOK_PILOT_ADMIN_PASSWORD", "--root"])
                    .arg(instance_root)
                    .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
                    .kill_on_drop(true);
                if let Some(import_demo) = demo_mode {
                    command.args([
                        "--enable-modules",
                        selected_modules.as_str(),
                        "--import-demo-data",
                        if import_demo { "true" } else { "false" },
                    ]);
                }
                command
            };

            if let Some(other_server) = other_server {
                let other_identity = probe_composition(&other_server).await?;
                assert_ne!(
                    other_identity.composition_hash, identity.composition_hash,
                    "the two fixture binaries must represent distinct compositions"
                );
                let other = native_handoff::Fixture::from_executable(other_server)?;
                let (other_binding, other_key) = signed_base_distribution_for(
                    other.digest,
                    &other_identity.composition_revision,
                    &other_identity.composition_hash,
                )?;
                let other_receipt = other_binding.bootstrap_receipt.ok_or("missing crossed receipt")?;
                let other_receipt_path = tmp.path().join("signed-other-profile-receipt.json");
                std::fs::write(&other_receipt_path, serde_json::to_vec(&other_receipt)?)?;
                let refused_root = tmp.path().join("refused-profile-instance");
                let tables = ["seaql_migrations", "install_sessions", "users"];
                assert!(!refused_root.try_exists()?);
                for table in tables {
                    assert_postgres_table_missing(&target_db, table).await?;
                }
                let refused = fixture_output(&source_fixture, &mut apply_command(&refused_root, &other_receipt_path, &other_key), StdDuration::from_secs(15)).await?;
                assert!(!refused.status.success(), "installer accepted another composition");
                assert!(refused.stdout.is_empty(), "failed apply emitted an installation receipt");
                let diagnostic = String::from_utf8_lossy(&refused.stderr);
                assert!(
                    diagnostic.contains(
                        "signed base-distribution receipt is not compatible with this installer executable"
                    ),
                    "{diagnostic}"
                );
                assert!(!refused_root.try_exists()?, "failed apply created an instance root");
                for table in tables {
                    assert_postgres_table_missing(&target_db, table).await?;
                }
                // The pilot verifier consumes these exact evidence lines from stdout.
                writeln!(std::io::stdout().lock(), "PASS: {profile} rejected the other signed composition before target writes")?;
            }

            let mut command = apply_command(&root, &receipt_path, &base_key);
            let stock_fixture = source_fixture.clone();
            // Do not seed the deployment cache in the managed fixture. Only
            // the real stock installer can publish its admitted monolith.
            let cache_layout = layout.clone();
            let cache = cache_layout.deployment_cache_entry(&native.digest)?;
            assert!(!cache.try_exists()?, "stock installer must start without a pre-seeded artifact cache");
            native.verify_supervised(owner.static_distribution_agent(), layout, &env, tools.agent, |ingress| async move {
                use sea_orm::{ConnectionTrait, DbBackend, Statement};
                let output = fixture_output(&stock_fixture, &mut command, StdDuration::from_secs(65)).await?;
                if !output.status.success() {
                    return Err(format!("stock install apply did not finish: {}", String::from_utf8_lossy(&output.stderr)).into());
                }
                let stdout = String::from_utf8(output.stdout)?;
                assert!(stdout.starts_with("Installer apply completed\n"));
                let result: rustok_installer::InstallApplyOutput =
                    serde_json::from_str(stdout.split_once('\n').ok_or("apply JSON missing")?.1)?;
                assert_eq!(result.status, "completed");
                let deployment_receipt = &result.deployment_receipt;
                let deployment = &deployment_receipt.deployment;
                assert_eq!(deployment.distribution, binding);
                assert_eq!(deployment.composition.revision, identity.composition_revision);
                assert_eq!(deployment.composition.hash, identity.composition_hash);
                let [observation] = deployment.observations.as_slice() else {
                    return Err("stock receipt must contain one monolith observation".into());
                };
                assert_eq!(observation.role, rustok_installer::InstallRole::Monolith);
                assert_eq!(observation.artifact_digest, native.digest);
                assert!(!observation.health_evidence_reference.trim().is_empty());
                native_handoff::Fixture::verify_local_http(ingress).await?;
                native_handoff::Fixture::verify_installed_login(ingress, &password).await
                    .map_err(|error| format!("initial Active installation: {error}"))?;

                // The stock CLI accepts first-install authority only. Attempt
                // another apply while the incumbent is still serving: never
                // use a fresh-install replay as permission for an update.
                let owner = ModuleControlPlane::new(fixture_db.clone())
                    .static_distribution_rollout(FixtureAuthority(actor), MonolithFixtureTopology);
                let installed = owner.state().await?;
                assert_eq!(installed.converged_id(), Some(deployment.rollout_id));
                let rollout = owner.get(deployment.rollout_id).await?;
                assert_eq!(rollout.status, ModuleStaticDistributionRolloutStatus::Converged);
                assert_eq!(rollout.distribution_release_id, binding.distribution_release_id);
                let [assignment] = rollout.assignments.as_slice() else {
                    return Err("stock rollout must contain one monolith assignment".into());
                };
                assert_eq!(assignment.role, ModuleStaticDistributionRole::Monolith);
                assert_eq!(assignment.phase, ModuleReconciliationPhase::Active);
                assert_eq!(assignment.candidate_artifact_digest, observation.artifact_digest);
                let owner_health = assignment.health_evidence.as_ref().ok_or("Active role has no health evidence")?;
                assert_eq!(owner_health.reference, observation.health_evidence_reference);
                let cached_length = std::fs::metadata(&cache)?.len();
                assert_eq!(cached_length, std::fs::metadata(&files.monolith)?.len());
                assert!(rustok_runtime::verified_native_cache_entry(&cache_layout, &native.digest, cached_length)?);
                let materialization = rustok_runtime::RoleMaterializationRequest {
                    operation_id: deployment.rollout_id,
                    role: ModuleStaticDistributionRole::Monolith.as_str().into(),
                    bundle_digest: rollout.bundle_root_digest.clone(),
                    artifact_digest: native.digest.clone(),
                };
                let materialized = rustok_runtime::verify_materialized_role(&cache_layout, &materialization)?;
                assert_eq!(materialized.artifact_digest, native.digest);
                writeln!(std::io::stdout().lock(), "PASS: {profile} stock installer populated an empty cache and the native agent materialized the exact Active image")?;

                let receipts = rustok_installer_persistence::InstallerPersistenceService::new(fixture_db.clone())
                    .list_receipts(result.session_id)
                    .await?;
                let mut deploy_receipts = receipts.iter().filter(|receipt| receipt.step == "deploy");
                let stored = deploy_receipts.next().ok_or("stock deploy receipt was not persisted")?;
                assert!(deploy_receipts.next().is_none(), "stock deploy persisted multiple receipts");
                assert_eq!(stored.id, deployment_receipt.receipt_id);
                assert_eq!(stored.outcome, "success");
                assert_eq!(stored.input_checksum, deployment_receipt.receipt_checksum);
                assert_eq!(stored.diagnostics["rollout_id"], serde_json::to_value(deployment.rollout_id)?);
                assert_eq!(stored.diagnostics["observations"], serde_json::to_value(&deployment.observations)?);
                writeln!(std::io::stdout().lock(), "PASS: {profile} deployment receipt matches the signed bundle and Active role")?;

                if let Some(import_demo) = demo_mode {
                    let demo_receipts: Vec<_> = receipts.iter().filter(|receipt| receipt.step == "demo").collect();
                    if import_demo {
                        let [demo] = demo_receipts.as_slice() else {
                            return Err("expected exactly one durable demo receipt".into());
                        };
                        assert_eq!(result.demo_receipt_id, Some(demo.id));
                        assert_eq!(result.demo_receipt_checksum.as_deref(), Some(demo.input_checksum.as_str()));
                        assert_eq!(demo.outcome, "success");
                        assert_eq!(demo.diagnostics["tenant_id"], serde_json::to_value(result.tenant_id)?);
                        assert_eq!(demo.diagnostics["status"], "applied");
                        assert_eq!(demo.diagnostics["eligible_modules"], serde_json::json!(["pages", "blog", "forum", "navigation"]));
                        for (key, count) in [("pages_created", 1), ("blog_posts_created", 5), ("forum_topics_created", 4)] {
                            assert_eq!(demo.diagnostics["report"][key].as_u64(), Some(count), "{key}");
                        }
                    } else {
                        assert!(demo_receipts.is_empty());
                        assert!(result.demo_receipt_id.is_none());
                        assert!(result.demo_receipt_checksum.is_none());
                    }
                    native_handoff::Fixture::verify_installed_content_demo(ingress, import_demo).await?;
                    writeln!(std::io::stdout().lock(), "PASS: Content demo {} verified through anonymous public homepage, Blog and Forum", if import_demo { "on" } else { "off" })?;
                }

                let snapshot = || async {
                    let row = fixture_db.query_one_raw(Statement::from_string(
                        DbBackend::Postgres,
                        "SELECT
                           (SELECT count(*) FROM public.install_sessions) AS sessions,
                           (SELECT count(*) FROM public.install_step_receipts) AS receipts,
                           (SELECT count(*) FROM public.seaql_migrations) AS migrations",
                    )).await?.ok_or("missing installer snapshot")?;
                    Ok::<_, Box<dyn Error + Send + Sync>>((row.try_get::<i64>("", "sessions")?,
                        row.try_get::<i64>("", "receipts")?,
                        row.try_get::<i64>("", "migrations")?))
                };
                let before = snapshot().await?;
                let refused = fixture_output(&stock_fixture, &mut command, StdDuration::from_secs(15)).await?;
                assert_eq!(refused.status.code(), Some(1), "first-install evidence replaced a live installation");
                // The current CLI renders a redacted, typed refusal to stdout
                // rather than exposing the underlying target/credential error.
                let text = String::from_utf8(refused.stdout)?;
                let (message, json) = text.split_once('\n').ok_or("refused apply JSON missing")?;
                assert!(message.starts_with("Installer apply was refused before the recovery-required boundary."));
                let refusal: serde_json::Value = serde_json::from_str(json)?;
                let requested_session = serde_json::from_value::<Uuid>(refusal["requested_session_id"].clone())?;
                assert!(!requested_session.is_nil());
                assert_ne!(requested_session, result.session_id);
                assert_eq!(refusal, serde_json::json!({
                    "code": "installer_execution_refused",
                    "requires_recovery": false,
                    "requested_session_id": requested_session,
                    "next_action": "review_preflight_and_host_preparation"
                }));
                assert!(refused.stderr.is_empty());
                assert!(rustok_installer_persistence::InstallerPersistenceService::new(fixture_db.clone())
                    .get_session(requested_session).await?.is_none());
                assert_eq!(owner.state().await?, installed);
                assert_eq!(snapshot().await?, before);
                native_handoff::Fixture::verify_local_http(ingress).await?;
                native_handoff::Fixture::verify_installed_login(ingress, &password).await
                    .map_err(|error| format!("after the refused apply: {error}"))?;
                writeln!(std::io::stdout().lock(), "PASS: repeat stock apply refused before writes; existing Active rollout still serves")?;
                native_handoff::Fixture::verify_installed_admin(ingress, &password, &profile).await
                    .map_err(|error| format!("Active module catalog: {error}"))?;
                Ok(())
            }).await?;
            let (absent, present): (&[&str], &[&str]) = if content {
                // Moderation selects historical Checkout migrations, not Checkout runtime.
                (&["accounting_journal_transactions", "scripts", "workflows"],
                 &["forum_categories", "nodes", "taxonomy_terms", "comments", "profiles",
                   "menus", "media_assets", "flex_attached_field_definitions"])
            } else if digital_case {
                (&["forum_categories", "nodes", "carts", "products", "orders", "scripts",
                   "workflows", "taxonomy_terms"],
                 &["media_assets", "accounting_journal_transactions", "flex_attached_field_definitions",
                   "digital_key_units"])
            } else {
                (&["forum_categories", "nodes", "carts", "products", "orders", "scripts",
                   "workflows", "taxonomy_terms", "media_assets", "accounting_journal_transactions"],
                 &[])
            };
            for &table in absent {
                assert_postgres_table_missing(&target_db, table).await?;
            }
            {
                use sea_orm::{ConnectionTrait, DbBackend, Statement};
                for &table in present {
                    let row = target_db.query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "SELECT to_regclass($1) IS NOT NULL AS exists",
                        [format!("public.{table}").into()],
                    )).await?.ok_or("Digital Case relation check returned no row")?;
                    assert!(row.try_get::<bool>("", "exists")?, "stock CLI did not install {table}");
                }
            }
            if content {
                use rustok_migrations::verification::observe_postgres_migration_journal;
                // The real scoped server has already become Active with auto-migration
                // disabled, so these are the CLI's entries verified by the server.
                let versions: Vec<_> = observe_postgres_migration_journal(&target_db)
                    .await?.into_iter().map(|(version, _)| version).collect();
                assert_eq!(versions.iter().filter(|version| version.starts_with(
                    "m20250101_000000_bind_standard_scope_"
                )).count(), 1, "Content must install one scoped Standard journal");
                assert!(!versions.iter().any(|version| version == "m20250101_000000_bind_iggy_installation_schema"));
                writeln!(std::io::stdout().lock(), "Content Standard journal: {}", serde_json::to_string(&versions)?)?;
            }
            process.terminate().await?;
            // verify_supervised returned after graceful agent drain and closed listener checks.
            external_completion.confirm();
            return Ok(());
        }

        let new_deployment = || {
            InstallerDeployment::prepared_core(
                preparation.clone(),
                &STANDARD.encode(public_key),
                files.clone(),
                tools.clone(),
                client.clone(),
                StdDuration::from_millis(350),
            )
        };
        // Independently sign a different composition over the same genuine
        // executable digest, then show that the actual probe refuses it
        // before the existing database reservation or any owner schema.
        let (wrong_binding, _) = signed_base_distribution_for(
            preparation.payload.artifact_digest.clone(),
            "rustok-distribution@prepared-core-fixture", &"b".repeat(64),
        )?;
        let mut wrong_plan = plan.clone();
        wrong_plan.topology = wrong_plan.topology
            .bind_composition("rustok-distribution@prepared-core-fixture".into(), "b".repeat(64))
            .bind_distribution(wrong_binding.clone());
        let wrong_request = InstallDistributionPreparationRequest {
            topology: wrong_plan.topology.clone(),
            plan_checksum: rustok_installer::checksum_json(&rustok_installer::redact_install_plan(&wrong_plan))?,
            ..request.clone()
        };
        let wrong_payload = CoreInstallPreparationPayload {
            topology_checksum: rustok_installer::checksum_json(&wrong_request.topology)?,
            plan_checksum: wrong_request.plan_checksum.clone(),
            distribution_release_id: wrong_binding.distribution_release_id,
            ..preparation.payload.clone()
        };
        let wrong_preparation = CoreInstallPreparation {
            signature: signed(&serde_json::to_value(&wrong_payload)?)?,
            payload: wrong_payload,
        };
        let wrong_deployment = InstallerDeployment::prepared_core(
            wrong_preparation, &STANDARD.encode(public_key), files.clone(), tools.clone(),
            client.clone(), StdDuration::from_millis(350),
        )?;
        let wrong_composition = wrong_deployment.verify_distribution_preparation(&wrong_request, &db_url)
            .await.expect_err("signed topology cannot substitute another linked composition");
        assert!(wrong_composition.to_string().contains("native composition differs"), "{wrong_composition}");
        assert_postgres_table_missing(&target_db, "users").await?;
        assert!(!std::path::Path::new(&plan.placement.root).exists());

        // Expiry while the independently signed child is actually alive
        // forces settlement without entering the target or creating layout.
        let hanging_image = tmp.path().join("hanging-probe");
        let hanging_pid = tmp.path().join("hanging-probe.pid");
        std::fs::write(&hanging_image, format!(r#"#!/bin/sh
printf '%s' "$$" > '{}'
exec /bin/sleep 60
"#, hanging_pid.display()))?;
        let hanging_digest = hash(&std::fs::read(&hanging_image)?);
        let (hanging_binding, _) = signed_base_distribution_for(
            hanging_digest.clone(), &receipt.payload.host_composition_revision, &receipt.payload.host_composition_hash,
        )?;
        let mut hanging_plan = plan.clone();
        hanging_plan.topology = hanging_plan.topology.bind_distribution(hanging_binding.clone());
        let hanging_request = InstallDistributionPreparationRequest {
            topology: hanging_plan.topology.clone(),
            plan_checksum: rustok_installer::checksum_json(&rustok_installer::redact_install_plan(&hanging_plan))?,
            ..request.clone()
        };
        let hanging_payload = CoreInstallPreparationPayload {
            topology_checksum: rustok_installer::checksum_json(&hanging_request.topology)?,
            plan_checksum: hanging_request.plan_checksum.clone(),
            distribution_release_id: hanging_binding.distribution_release_id,
            artifact_digest: hanging_digest,
            expires_at: Utc::now() + Duration::seconds(3),
            ..preparation.payload.clone()
        };
        let hanging_preparation = CoreInstallPreparation {
            signature: signed(&serde_json::to_value(&hanging_payload)?)?,
            payload: hanging_payload.clone(),
        };
        let hanging = InstallerDeployment::prepared_core(
            hanging_preparation, &STANDARD.encode(public_key),
            PreparedCoreFiles { monolith: hanging_image.clone(), recovery_backup: files.recovery_backup.clone() },
            tools.clone(), client.clone(), StdDuration::from_millis(350),
        )?;
        let expired = hanging.verify_distribution_preparation(&hanging_request, &db_url)
            .await.expect_err("signed authority expiry must cancel and settle child");
        assert!(expired.to_string().contains("expired during the native probe"), "{expired}");
        let pid = std::fs::read_to_string(&hanging_pid)?;
        assert!(pid.parse::<u32>().is_ok());
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "expired child still alive");
        assert_postgres_table_missing(&target_db, "users").await?;
        assert!(!std::path::Path::new(&plan.placement.root).exists());

        // A second real controller has a deliberately shorter, independently
        // signed operations release. The supervisor preparation remains valid
        // long after that release expires. The child must still be settled.
        std::fs::remove_file(&hanging_pid)?;
        let short_operations = OperationsToolReleasePayload {
            release_id: Uuid::new_v4(),
            issued_at: Utc::now() - Duration::seconds(1),
            expires_at: Utc::now() + Duration::seconds(12),
            ..tools.release.payload.clone()
        };
        let short_release = OperationsToolRelease {
            signature: signed(&serde_json::to_value(&short_operations)?)?,
            payload: short_operations,
        };
        let short_identity = serde_json::json!({
            "release": &short_release,
            "trusted_signer_public_key": STANDARD.encode(public_key),
            "allowed_certificate_fingerprints": [fingerprint.trim()],
        });
        let short_listener = TcpListener::bind("127.0.0.1:0")?;
        let short_address = short_listener.local_addr()?.to_string();
        drop(short_listener);
        controller_command
            .env("RUSTOK_ARTIFACT_NODE_CONTROLLER_INSTALLER_IDENTITY_JSON", short_identity.to_string())
            .env("RUSTOK_ARTIFACT_NODE_CONTROLLER_LISTEN_ADDR", &short_address);
        let short_process = source_fixture.spawn_child(&mut controller_command)?;
        let short_client = GrpcInstallerController::new(format!("https://{short_address}"), &tls_config)?;
        timeout(StdDuration::from_secs(5), async {
            while short_client.verify_identity(&short_release.payload).await.is_err() {
                sleep(StdDuration::from_millis(100)).await;
            }
        }).await?;
        let short_tools = InstallerOperationsTools {
            release: short_release,
            ..tools.clone()
        };
        let longer_payload = CoreInstallPreparationPayload {
            operations_release_id: short_tools.release.payload.release_id,
            expires_at: preparation.payload.expires_at,
            ..hanging_payload
        };
        let longer_preparation = CoreInstallPreparation {
            signature: signed(&serde_json::to_value(&longer_payload)?)?,
            payload: longer_payload,
        };
        let earlier_deadline = short_tools.release.payload.expires_at;
        let mut untrusted_tools = short_tools.clone();
        untrusted_tools.release.payload.expires_at = preparation.payload.expires_at;
        let bad_release = InstallerDeployment::prepared_core(
            longer_preparation.clone(), &STANDARD.encode(public_key),
            PreparedCoreFiles { monolith: hanging_image.clone(), recovery_backup: files.recovery_backup.clone() },
            untrusted_tools, short_client.clone(), StdDuration::from_millis(350),
        );
        assert!(matches!(bad_release, Err(err) if err.to_string().contains("not trusted or current")));
        let short_deployment = InstallerDeployment::prepared_core(
            longer_preparation.clone(), &STANDARD.encode(public_key),
            PreparedCoreFiles { monolith: hanging_image, recovery_backup: files.recovery_backup.clone() },
            short_tools.clone(), short_client.clone(), StdDuration::from_millis(350),
        )?;
        let stopped = timeout(
            StdDuration::from_secs(16),
            short_deployment.verify_distribution_preparation(&hanging_request, &db_url),
        ).await?.expect_err("operations release expiry must settle the signed child even with a current supervisor");
        assert!(stopped.to_string().contains("expired during the native probe"), "{stopped}");
        assert!(Utc::now() >= earlier_deadline);
        assert!(longer_preparation.verify_trusted_signature(&STANDARD.encode(public_key)).is_ok());
        let pid = std::fs::read_to_string(&hanging_pid)?;
        assert!(pid.parse::<u32>().is_ok());
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "operations-expired child still alive");
        assert!(short_client.verify_identity(&short_tools.release.payload).await.is_err());
        assert_postgres_table_missing(&target_db, "users").await?;
        assert!(!std::path::Path::new(&plan.placement.root).exists());
        short_process.terminate().await?;

        let deployment = new_deployment()?;
        let wrong = deployment
            .verify_distribution_preparation(&request, &restore_url)
            .await
            .expect_err("restore target has a different PostgreSQL identity");
        assert!(
            wrong.to_string().contains("not the independently prepared"),
            "{wrong}"
        );
        let proof = deployment
            .verify_distribution_preparation(&request, &db_url)
            .await?;
        assert_eq!(
            deployment
                .verify_distribution_preparation(&request, &db_url)
                .await?,
            proof
        );
        let competitor = new_deployment()?;
        let mut other_session = request.clone();
        other_session.session_id = Uuid::new_v4();
        let busy = competitor
            .verify_distribution_preparation(&other_session, &db_url)
            .await
            .expect_err("another process must not prepare the same empty target");
        assert!(
            busy.to_string()
                .contains("already holds the Core target reservation"),
            "{busy}"
        );
        // Preserve the private staged image by moving it, never truncate the
        // supplied executable or retain an entire native binary in memory.
        let saved_monolith = tmp.path().join("core-staged-original");
        std::fs::rename(&files.monolith, &saved_monolith)?;
        std::fs::write(&files.monolith, b"changed after private startup probe")?;
        let changed = deployment.confirm_distribution_target(&target_db, &request, &proof)
            .await.expect_err("changed staged bytes must not reach the first migration");
        assert!(changed.to_string().contains("does not match the signed Core preparation"), "{changed}");
        assert_postgres_table_missing(&target_db, "users").await?;
        std::fs::rename(&saved_monolith, &files.monolith)?;

        let wrong = deployment
            .confirm_distribution_target(&wrong_db, &request, &proof)
            .await
            .expect_err("a new target connection cannot switch databases");
        assert!(
            wrong.to_string().contains("not the independently prepared"),
            "{wrong}"
        );
        let unprepared = deployment
            .confirm_distribution_target(&target_db, &request, &proof)
            .await.expect_err("no cache publication in an unprepared layout");
        assert!(unprepared.to_string().contains("exact prepared instance layout"), "{unprepared}");
        assert!(!std::path::Path::new(&plan.placement.root).exists());
        assert_postgres_table_missing(&target_db, "users").await?;
        let layout = rustok_runtime::InstanceLayout::resolve(plan.placement.clone(), tmp.path())?;
        rustok_runtime::prepare_instance_layout(&layout)?;
        let cache = layout.deployment_cache_entry(&preparation.payload.artifact_digest)?;
        // Reject an existing foreign cache entry without repairing or
        // overwriting it, even though the original staged file is exact.
        std::fs::create_dir_all(cache.parent().ok_or("missing cache directory")?)?;
        std::fs::write(&cache, b"foreign preexisting cache entry")?;
        let invalid_cache = deployment
            .confirm_distribution_target(&target_db, &request, &proof)
            .await.expect_err("foreign cached bytes must be refused");
        assert!(invalid_cache.to_string().contains("invalid monolith"), "{invalid_cache}");
        assert_eq!(std::fs::read(&cache)?, b"foreign preexisting cache entry");
        assert_postgres_table_missing(&target_db, "users").await?;
        std::fs::remove_file(&cache)?;
        deployment
            .confirm_distribution_target(&target_db, &request, &proof)
            .await?;
        let bytes = std::fs::metadata(&files.monolith)?.len();
        assert!(rustok_runtime::verified_native_cache_entry(&layout, &preparation.payload.artifact_digest, bytes)?);
        // Exact re-confirmation reuses the cache without writing another image.
        let original = std::fs::metadata(&cache)?;
        deployment.confirm_distribution_target(&target_db, &request, &proof).await?;
        assert_eq!(std::fs::metadata(&cache)?.modified()?, original.modified()?);
        assert!(rustok_runtime::verified_native_cache_entry(&layout, &preparation.payload.artifact_digest, bytes)?);
        let entries = std::fs::read_dir(cache.parent().ok_or("missing cache parent")?)?
            .collect::<Result<Vec<_>, _>>()?;
        assert!(!entries.iter().any(|entry| entry.file_name().to_string_lossy().ends_with(".pending")));

        let ports = SeaOrmInstallerPorts;
        ports.apply_owner_schema_for_plan(&target_db, &plan).await?;
        ports
            .import_base_distribution(&target_db, &plan, Some(&base_key))
            .await?;
        ports.apply_remaining_schema(&target_db).await?;
        let deploy = distribution_deployment_request(&plan, &request, proof, Uuid::new_v4())?;
        let owner = ModuleControlPlane::new(target_db.clone())
            .static_distribution_rollout(FixtureAuthority(actor), MonolithFixtureTopology);
        std::fs::rename(&files.monolith, &saved_monolith)?;
        std::fs::write(&files.monolith, b"changed before rollout")?;
        let changed = deployment.deploy_distribution(&target_db, deploy.clone()).await
            .expect_err("changed staged bytes must not submit rollout");
        assert!(changed.to_string().contains("does not match the signed Core preparation"), "{changed}");
        assert!(owner.state().await?.desired_id.is_none());
        std::fs::rename(&saved_monolith, &files.monolith)?;
        let saved_cache = tmp.path().join("cache-original");
        std::fs::rename(&cache, &saved_cache)?;
        let missing_cache = deployment.deploy_distribution(&target_db, deploy.clone()).await
            .expect_err("an installer cannot submit a rollout without the agent cache");
        assert!(missing_cache.to_string().contains("cache monolith is missing"), "{missing_cache}");
        assert!(owner.state().await?.desired_id.is_none());
        std::fs::write(&cache, b"tampered canonical cache")?;
        let invalid_cache = deployment.deploy_distribution(&target_db, deploy.clone()).await
            .expect_err("tampered canonical cache must not submit rollout");
        assert!(invalid_cache.to_string().contains("invalid monolith"), "{invalid_cache}");
        assert_eq!(std::fs::read(&cache)?, b"tampered canonical cache");
        assert!(owner.state().await?.desired_id.is_none());
        std::fs::rename(&saved_cache, &cache)?;
        let stopped = deployment
            .deploy_distribution(&target_db, deploy.clone())
            .await
            .expect_err("no serving process, so readiness must not be reported");
        assert!(
            stopped
                .to_string()
                .contains("Modules accepted the Core rollout"),
            "{stopped}"
        );
        let state = owner.state().await?;
        let id = state
            .desired_id
            .ok_or("no desired rollout from the production provider")?;
        let rollout = owner.get(id).await?;
        assert_eq!(
            rollout.distribution_release_id,
            binding.distribution_release_id
        );
        assert_eq!(
            rollout.status,
            ModuleStaticDistributionRolloutStatus::Preparing
        );
        assert!(state.observed_id.is_none());
        let [assignment] = rollout.assignments.as_slice() else {
            return Err("prepared Core must have exactly one monolith assignment".into());
        };
        assert_eq!(assignment.role, ModuleStaticDistributionRole::Monolith);
        assert_eq!(assignment.candidate_artifact_digest, preparation.payload.artifact_digest);
        assert!(assignment.health_evidence.is_none());
        let stopped = deployment
            .deploy_distribution(&target_db, deploy)
            .await
            .expect_err("retry may observe, but cannot mark an unstarted process ready");
        assert!(
            stopped
                .to_string()
                .contains("Modules accepted the Core rollout")
        );
        assert_eq!(owner.state().await?.desired_id, Some(id));
        // Now cross the real native agent transport. It must use the cache
        // populated by PreparedCoreDeployment, not a fixture-side copy.
        let agent_fixture = native_handoff::Fixture::from_executable_with_tls(files.monolith.clone(), tls.clone())?;
        let materialization = rustok_runtime::RoleMaterializationRequest {
            operation_id: id,
            role: ModuleStaticDistributionRole::Monolith.as_str().into(),
            bundle_digest: rollout.bundle_root_digest.clone(),
            artifact_digest: preparation.payload.artifact_digest.clone(),
        };
        let prepared_receipt = agent_fixture.prepare_cached(
            ModuleControlPlane::new(target_db.clone()).static_distribution_agent(), layout.clone(), materialization,
        ).await?;
        let after = owner.get(id).await?;
        let [assignment] = after.assignments.as_slice() else {
            return Err("agent must retain exactly one monolith assignment".into());
        };
        assert_eq!(assignment.phase, ModuleReconciliationPhase::Prepared);
        assert_eq!(assignment.observation_revision, prepared_receipt.observation_revision);
        assert_eq!(assignment.candidate_artifact_digest, preparation.payload.artifact_digest);
        assert!(assignment.health_evidence.is_none());
        assert_eq!(owner.state().await?.desired_id, Some(id));
        assert!(owner.state().await?.observed_id.is_none());
        writeln!(std::io::stdout().lock(), "PASS: independent native agent prepared exact installer-cached monolith; no health or serving observation")?;
        if let (Some(image), Some(identity)) = (&prepared_image, &prepared_identity) {
            rustok_runtime::verify_native_artifact_digest(image, &preparation.payload.artifact_digest)?;
            assert_eq!(receipt.payload.host_composition_revision, identity.composition_revision);
            assert_eq!(receipt.payload.host_composition_hash, identity.composition_hash);
            writeln!(std::io::stdout().lock(),
                "PASS: prepared monolith {} {} {} bound to one Preparing rollout; no serving observation",
                preparation.payload.artifact_digest, identity.composition_revision, identity.composition_hash)?;
        }

        process.terminate().await?;
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    }).await?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "only the stock native pilot may initialize its independent disposable Backup control cluster"]
async fn initialize_native_pilot_backup_control() -> Result<(), Box<dyn Error + Send + Sync>> {
    use rustok_backup::{BackupModule, ControlDatabaseConfig, RecoveryLedger};
    use rustok_core::HealthStatus;

    // The pilot supplies a separately created cluster and a non-superuser
    // database owner. Never initialize an ambient control database.
    if std::env::var("RUSTOK_NATIVE_PILOT_BACKUP_CONTROL_INIT").as_deref()
        != Ok("isolated-native-pilot")
    {
        return Err("explicit disposable Backup control fixture required".into());
    }
    let url = url::Url::parse(&std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_URL")?)?;
    if url.scheme() != "postgres"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || url.username() != "backup_control_operator"
        || url.password().is_none_or(str::is_empty)
        || url.path() != "/rustok_backup_control_native_pilot"
        || url.query().is_some()
        || url.fragment().is_some()
        || std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE")? != "rustok_backup_control_native_pilot"
        || std::env::var("RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER")?
            == std::env::var("RUSTOK_NATIVE_PILOT_APPLICATION_SYSTEM_IDENTIFIER")?
    {
        return Err(
            "Backup control fixture is not the independently provisioned loopback target".into(),
        );
    }

    let ledger = RecoveryLedger::initialize(ControlDatabaseConfig::from_env()?).await?;
    let initialized = async {
        ledger.initialize_catalog().await?;
        ledger.initialize_vaults().await?;
        ledger.initialize_retention().await?;
        ledger.initialize_schedule().await?;
        ledger.initialize_capture_publication().await?;
        ledger.initialize_writer_drain().await?;
        ledger.initialize_writer_reconciliation().await
    }
    .await;
    ledger.close().await?;
    initialized?;
    assert!(matches!(
        BackupModule::control_health(Some(ControlDatabaseConfig::from_env()?)).await,
        HealthStatus::Healthy
    ));
    writeln!(
        std::io::stdout().lock(),
        "PASS: independent Backup control cluster initialized and healthy"
    )?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "only the managed Core pilot may supply its disposable PostgreSQL fixture"]
async fn postgres_owner_assignment_launches_real_managed_core()
-> Result<(), Box<dyn Error + Send + Sync>> {
    use rustok_artifact_node_agent::NativeServingStatus;
    use rustok_installer_persistence::{
        CORE_INSTALL_PREPARATION_CONTRACT, CoreInstallPreparation, CoreInstallPreparationPayload,
        CoreInstallTarget,
    };
    use rustok_runtime::{InstanceLayout, prepare_instance_layout};
    use std::{collections::BTreeMap, path::PathBuf};

    let env_file = PathBuf::from(
        std::env::var_os("RUSTOK_NATIVE_SERVING_TEST_ENV_FILE")
            .ok_or("Core pilot environment missing")?,
    );
    let mut env: BTreeMap<String, String> = serde_json::from_slice(&std::fs::read(env_file)?)?;
    let db_url = env
        .get("DATABASE_URL")
        .ok_or("Core pilot database missing")?
        .clone();
    // This test never uses PostgreSQL admin environment variables or the
    // working database. The isolated pilot supplies its dedicated role.
    let target = url::Url::parse(&db_url)?;
    if target.username() != "pilot"
        || target.host_str() != Some("127.0.0.1")
        || target.path() != "/managed_core"
        || target.port().is_none()
        || target.query().is_some()
    {
        return Err("managed owner test requires the disposable pilot Core database".into());
    }
    let journal_path = std::env::var_os("RUSTOK_CORE_PILOT_JOURNAL_FILE")
        .ok_or("Core pilot migration journal missing")?;
    let core_journal: Vec<String> = serde_json::from_slice(&std::fs::read(journal_path)?)?;
    let inventory = rustok_migrations::InstallationSchema::Standard.inventory()?;
    validate_journal(&core_journal, inventory.migrations()).map_err(|error| {
        format!(
            "managed Core fixture migration inventory differs from the Core server; {hint}: {error}",
            hint = "rebuild rustok-installer-persistence with --no-default-features",
        )
    })?;
    let executable = PathBuf::from(
        std::env::var_os("RUSTOK_NATIVE_STARTUP_PROBE_TEST_BINARY").ok_or("Core image missing")?,
    );
    let fixture = native_handoff::Fixture::from_executable(executable.clone())?;
    let (binding, public_key) = signed_base_distribution(fixture.digest.clone())?;
    let receipt = binding
        .bootstrap_receipt
        .as_ref()
        .ok_or("missing signed base bundle")?;
    let release_id = receipt.payload.distribution_release_id;
    let tmp = tempfile::tempdir()?;
    let plan = InstallPlan::production_minimal(
        InstancePlacement::new(tmp.path().join("instance").display().to_string()),
        SecretValue::Plaintext {
            value: db_url.clone(),
        },
        TenantBootstrap {
            slug: "default".into(),
            name: "Core pilot".into(),
        },
        AdminBootstrap {
            email: "fixture@example.invalid".into(),
            password: SecretValue::Plaintext {
                value: "metadata-only".into(),
            },
        },
        InstallComposition {
            revision: receipt.payload.host_composition_revision.clone(),
            hash: receipt.payload.host_composition_hash.clone(),
        },
        binding,
    );
    let db = connect_postgres(&db_url).await?;
    assert_postgres_table_missing(&db, "users").await?;
    let layout = InstanceLayout::resolve(plan.placement.clone(), tmp.path())?;
    prepare_instance_layout(&layout)?;
    let signer = SigningKey::from_bytes(&[41; 32]);
    let key = signer.verifying_key().to_bytes();
    let node_id = Uuid::parse_str(FIXTURE_NODE)?;
    let now = Utc::now();
    let payload = CoreInstallPreparationPayload {
        contract: CORE_INSTALL_PREPARATION_CONTRACT.into(),
        preparation_id: Uuid::new_v4(),
        placement: plan.placement.clone(),
        plan_checksum: rustok_installer::checksum_json(&rustok_installer::redact_install_plan(
            &plan,
        ))?,
        topology_checksum: rustok_installer::checksum_json(&plan.topology)?,
        target: CoreInstallTarget::inspect(&db).await?,
        distribution_release_id: release_id,
        artifact_digest: fixture.digest.clone(),
        // This fixture tests launch binding, not archive provenance. The
        // separately prepared provider test exercises real pg_dump/pg_restore.
        backup_digest: test_digest('3'),
        restore_evidence_reference: "fixture:managed-core-launch".into(),
        operations_release_id: Uuid::new_v4(),
        signer_key_digest: format!("sha256:{}", hex::encode(Sha256::digest(key))),
        node_id,
        actor_id: Uuid::new_v4(),
        policy_revision: "managed-core-pilot".into(),
        issued_at: now - Duration::minutes(1),
        expires_at: now + Duration::minutes(10),
    };
    let signature = signer.sign(&rustok_api::manifest_hash::canonical_json_bytes(&payload)?);
    let evidence = CoreInstallPreparation {
        payload,
        signature: STANDARD.encode(signature.to_bytes()),
    };
    let evidence_path = tmp.path().join("managed-preparation.json");
    std::fs::write(&evidence_path, serde_json::to_vec(&evidence)?)?;
    env.insert(
        "RUSTOK_CORE_INSTALL_PREPARATION_FILE".into(),
        evidence_path.display().to_string(),
    );
    env.insert(
        "RUSTOK_CORE_INSTALL_SUPERVISOR_PUBLIC_KEY".into(),
        STANDARD.encode(key),
    );

    // Same PostgreSQL endpoint, different OID. Test the server's gate itself
    // before allowing the exact target to proceed to assignment readiness.
    let wrong_url = postgres_database_url(&db_url, "managed_wrong");
    fixture
        .verify_wrong_database_rejected(&layout, &env, &wrong_url, release_id, node_id)
        .await?;
    let wrong = connect_postgres(&wrong_url).await?;
    assert_postgres_table_missing(&wrong, "users").await?;
    wrong.close().await?;

    let ports = SeaOrmInstallerPorts;
    ports.apply_owner_schema_for_plan(&db, &plan).await?;
    ports
        .import_base_distribution(&db, &plan, Some(&public_key))
        .await?
        .ok_or("failed to import signed exact Core image")?;
    ports.apply_remaining_schema(&db).await?;
    fixture
        .verify_worker_start_is_fenced(&layout, &env, &db, release_id, node_id)
        .await?;

    let pilot_request = InstallDistributionPreparationRequest {
        session_id: Uuid::new_v4(),
        placement: plan.placement.clone(),
        topology: plan.topology.clone(),
        plan_checksum: rustok_installer::checksum_json(&rustok_installer::redact_install_plan(
            &plan,
        ))?,
        create_database: false,
    };
    // The separate prepared_core integration covers signed recovery. This
    // fixture exercises installer schema, owner admission and serving on the
    // same fresh DB, not the complete stock CLI apply.
    let proof = InstallDistributionPreparation {
        request_checksum: pilot_request.checksum()?,
        staging_reference: "isolated-pilot:exact-managed-core".into(),
        recovery_point_reference: "isolated-pilot:disposable-postgres".into(),
    };
    let request = distribution_deployment_request(&plan, &pilot_request, proof, Uuid::new_v4())?;
    let actor = Uuid::new_v4();
    let command = ModuleStaticDistributionRolloutRequest {
        distribution_release_id: release_id,
        expected_release_state_revision: 1,
        expected_distribution_release_revision: 1,
        expected_rollout_state_revision: 0,
        policy_revision: "managed-core-pilot".into(),
        installer_preparation_digest: None,
        context: ModuleCommandContext {
            actor_id: actor,
            tenant_id: None,
            trace_id: "managed-core-pilot".into(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
    };
    let modules = ModuleControlPlane::new(db.clone());
    let owner =
        modules.static_distribution_rollout(FixtureAuthority(actor), MonolithFixtureTopology);
    let admitted = submit_install_distribution_rollout(&owner, &request, command.clone()).await?;
    if let Some(agent) = std::env::var_os("RUSTOK_NATIVE_FIRST_INSTALL_AGENT_BINARY") {
        // This is an agent-only test over an already admitted owner rollout,
        // not a stock install. Arrange its cache explicitly here.
        let staged = layout.deployment_cache_entry(&fixture.digest)?;
        std::fs::create_dir_all(staged.parent().ok_or("staging parent missing")?)?;
        std::fs::copy(&executable, staged)?;
        let (owner_ref, request_ref, command_ref) = (&owner, &request, &command);
        fixture
            .verify_supervised(
                modules.static_distribution_agent(),
                layout,
                &env,
                agent.into(),
                |ingress| async move {
                    loop {
                        if observe_install_distribution_deployment(
                            owner_ref,
                            request_ref,
                            command_ref.clone(),
                        )
                        .await?
                        .is_some()
                        {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                    let state = owner_ref.get(admitted.rollout_id).await?;
                    assert_eq!(
                        state.status,
                        ModuleStaticDistributionRolloutStatus::Converged
                    );
                    assert_eq!(
                        state.assignments[0].phase,
                        ModuleReconciliationPhase::Active
                    );
                    native_handoff::Fixture::verify_local_http(ingress).await?;
                    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(45);
                    let (claim, expiry) = loop {
                        let state = owner_ref.get(admitted.rollout_id).await?;
                        let assignment = &state.assignments[0];
                        if let (Some(claim), Some(expiry)) =
                            (assignment.active_claim_id, assignment.claim_expires_at)
                        {
                            break (claim, expiry);
                        }
                        assert!(
                            tokio::time::Instant::now() < deadline,
                            "supervisor did not claim Active"
                        );
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    };
                    loop {
                        let state = owner_ref.get(admitted.rollout_id).await?;
                        let assignment = &state.assignments[0];
                        assert_eq!(assignment.active_claim_id, Some(claim));
                        if assignment
                            .claim_expires_at
                            .is_some_and(|current| current > expiry)
                        {
                            break;
                        }
                        assert!(
                            tokio::time::Instant::now() < deadline,
                            "supervisor did not renew Active"
                        );
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    }
                    native_handoff::Fixture::verify_local_http(ingress).await?;
                    assert!(
                        observe_install_distribution_deployment(
                            owner_ref,
                            request_ref,
                            command_ref.clone()
                        )
                        .await?
                        .is_some()
                    );
                    Ok(())
                },
            )
            .await?;
        assert_eq!(
            owner.get(admitted.rollout_id).await?.status,
            ModuleStaticDistributionRolloutStatus::Degraded
        );
        assert!(
            observe_install_distribution_deployment(&owner, &request, command)
                .await?
                .is_none()
        );
    } else {
        let observation = fixture
            .verify_managed(
                modules.static_distribution_agent(),
                admitted.rollout_id,
                layout,
                &env,
                async {
                    let rollout = owner.get(admitted.rollout_id).await?;
                    assert_eq!(
                        rollout.status,
                        ModuleStaticDistributionRolloutStatus::Activating
                    );
                    assert_eq!(
                        rollout.assignments[0].phase,
                        ModuleReconciliationPhase::Healthy
                    );
                    assert!(
                        observe_install_distribution_deployment(&owner, &request, command.clone())
                            .await?
                            .is_none()
                    );
                    Ok(())
                },
            )
            .await?;
        assert_eq!(observation.rollout_id, admitted.rollout_id);
        assert_eq!(observation.artifact_digest, fixture.digest);
        assert_eq!(observation.status, NativeServingStatus::Ok);
        // The fixture drains after the owner's Healthy decision. It never issues
        // a traffic decision or claims that an exited child completed apply.
        assert!(
            observe_install_distribution_deployment(&owner, &request, command)
                .await?
                .is_none()
        );
    }
    db.close().await?;
    Ok(())
}

async fn verify_signed_base_distribution(
    #[cfg(target_os = "linux")] native: Option<native_handoff::Fixture>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let admin_url = std::env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")?;
    #[cfg(target_os = "linux")]
    let artifact_digest = native.as_ref().map(|fixture| fixture.digest.clone());
    #[cfg(not(target_os = "linux"))]
    let artifact_digest = None;
    let (binding, public_key) =
        signed_base_distribution(artifact_digest.unwrap_or_else(|| test_digest('2')))?;
    let receipt = binding
        .bootstrap_receipt
        .as_ref()
        .ok_or("missing signed receipt")?;
    let release_id = receipt.payload.distribution_release_id;
    let digest = receipt.digest()?;
    let composition = InstallComposition {
        revision: receipt.payload.host_composition_revision.clone(),
        hash: receipt.payload.host_composition_hash.clone(),
    };
    let name = unique_postgres_database_name("rustok_signed_base");
    let db_url = postgres_database_url(&admin_url, &name);
    let plan = InstallPlan::production_minimal(
        InstancePlacement::new("."),
        SecretValue::Plaintext {
            value: db_url.clone(),
        },
        TenantBootstrap {
            slug: "installer".into(),
            name: "Installer".into(),
        },
        AdminBootstrap {
            email: "installer@example.com".into(),
            password: SecretValue::Plaintext {
                value: "unused-fixture-password".into(),
            },
        },
        composition,
        binding.clone(),
    );

    with_postgres_database(&admin_url, &name, move |fixture_db| async move {
        let db = fixture_db.connection();
        let ports = SeaOrmInstallerPorts;
        ports.apply_owner_schema(&db).await?;
        assert_postgres_table_missing(&db, "users").await?;

        // A structurally exact acknowledgement and a valid independent
        // signature are not proof that the owner actually imported them.
        let unimported = rustok_modules::ModuleStaticDistributionBootstrapImportReceipt {
            preparation_id: binding.preparation_id,
            distribution_release_id: release_id,
            release_revision: 1,
            receipt_digest: digest.clone(),
            created: true,
        };
        assert!(ports.verify_imported_base_distribution(
            &db, &plan, Some(&public_key), Some(&unimported),
        ).await.is_err());

        let mut tampered = plan.clone();
        tampered
            .topology
            .distribution
            .as_mut()
            .and_then(|distribution| distribution.bootstrap_receipt.as_mut())
            .ok_or("missing receipt to tamper with")?
            .payload
            .data_contract_digest = test_digest('f');
        let error = ports
            .import_base_distribution(&db, &tampered, Some(&public_key))
            .await
            .err()
            .ok_or("owner admitted a tampered signed receipt")?;
        if !error.to_string().contains("verification") {
            return Err(error.into());
        }

        let imported = ports
            .import_base_distribution(&db, &plan, Some(&public_key))
            .await?
            .ok_or("owner did not import the signed release")?;
        if !imported.created
            || imported.receipt_digest != digest
            || imported.preparation_id != binding.preparation_id
            || imported.distribution_release_id != release_id
            || imported.release_revision != 1
        {
            return Err(format!("unexpected base distribution import {imported:?}").into());
        }
        let before = resolve_static_distribution_install_binding(&db, release_id).await?;
        if before.preparation_id != binding.preparation_id
            || before.distribution_release_id != release_id
            || before.bundle_reference != binding.bundle_reference
            || before.bundle_root_digest != binding.bundle_root_digest
            || before.role_set_digest != binding.role_set_digest
            || before.roles != binding.roles
        {
            return Err(
                "owner returned a different binding from the signed base distribution".into(),
            );
        }
        assert_eq!(
            ports
                .verify_imported_base_distribution(&db, &plan, Some(&public_key), Some(&imported))
                .await?,
            Some(before.clone()),
        );
        assert!(
            ports
                .verify_imported_base_distribution(&db, &plan, None, Some(&imported))
                .await
                .is_err()
        );
        assert!(
            ports
                .verify_imported_base_distribution(&db, &plan, Some(&public_key), None)
                .await
                .is_err()
        );
        let mut wrong_import = imported.clone();
        wrong_import.receipt_digest = test_digest('f');
        assert!(
            ports
                .verify_imported_base_distribution(
                    &db,
                    &plan,
                    Some(&public_key),
                    Some(&wrong_import)
                )
                .await
                .is_err()
        );
        let mut wrong_instance = plan.clone();
        wrong_instance.placement.instance_id = Uuid::new_v4();
        assert!(
            ports
                .verify_imported_base_distribution(
                    &db,
                    &wrong_instance,
                    Some(&public_key),
                    Some(&imported)
                )
                .await
                .is_err()
        );
        assert_postgres_table_missing(&db, "users").await?;

        ports.apply_remaining_schema(&db).await?;
        // Same durable binding across the actual owner migration sequence.
        assert_eq!(
            ports
                .verify_imported_base_distribution(&db, &plan, Some(&public_key), Some(&imported))
                .await?,
            Some(before.clone()),
        );
        let journal: Vec<_> = Migrator::get_migration_models(&db)
            .await?
            .into_iter()
            .map(|row| row.version)
            .collect();
        validate_journal(&journal, Migrator::inventory()?.migrations())?;
        let preflight = InstallDistributionPreparationRequest {
            session_id: Uuid::new_v4(),
            placement: plan.placement.clone(),
            topology: plan.topology.clone(),
            create_database: plan.database.create_if_missing,
            plan_checksum: rustok_installer::checksum_json(
                &rustok_installer::redact_install_plan(&plan),
            )?,
        };
        let preparation = InstallDistributionPreparation {
            request_checksum: preflight.checksum()?,
            staging_reference: "fixture:staged".into(),
            recovery_point_reference: "fixture:recovery".into(),
        };
        let install_request =
            distribution_deployment_request(&plan, &preflight, preparation, Uuid::new_v4())?;
        let command = ModuleStaticDistributionRolloutRequest {
            distribution_release_id: release_id,
            expected_release_state_revision: 1,
            expected_distribution_release_revision: 1,
            expected_rollout_state_revision: 0,
            policy_revision: "fixture".into(),
            installer_preparation_digest: None,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "fixture-install".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        };
        let command =
            rustok_installer_persistence::bind_install_rollout_command(&install_request, command)?;
        let modules = ModuleControlPlane::new(db.clone());
        let agent = modules.static_distribution_agent();
        let owner = modules.static_distribution_rollout(
            FixtureAuthority(command.context.actor_id),
            MonolithFixtureTopology,
        );
        let mut different_preparation = install_request.clone();
        different_preparation.preparation.recovery_point_reference =
            "fixture:different-recovery".into();
        let mismatched = observe_install_distribution_deployment(
            &owner,
            &different_preparation,
            command.clone(),
        )
        .await
        .expect_err("a bound command cannot be redirected to another recovery point");
        assert!(
            mismatched
                .to_string()
                .contains("different staging or recovery evidence")
        );
        let missing_rollout =
            observe_install_distribution_deployment(&owner, &install_request, command.clone())
                .await
                .expect_err("a signed and admitted release is not observed rollout evidence");
        assert!(
            missing_rollout
                .to_string()
                .contains("rollout command has not been recorded")
        );

        let replay = ports
            .import_base_distribution(&db, &plan, Some(&public_key))
            .await?
            .ok_or("missing signed import replay")?;
        if replay
            != (rustok_modules::ModuleStaticDistributionBootstrapImportReceipt {
                created: false,
                ..imported
            })
            || resolve_static_distribution_install_binding(&db, release_id).await? != before
        {
            return Err("schema completion changed the signed import or its binding".into());
        }
        let submitted =
            submit_install_distribution_rollout(&owner, &install_request, command.clone()).await?;
        assert!(submitted.created);
        // Discard the bound copy to exercise the durable replay check as well
        // as the adapter's early rejection of a changed bound command.
        let mut retry = command.clone();
        retry.installer_preparation_digest = None;
        let mismatch = submit_install_distribution_rollout(&owner, &different_preparation, retry)
            .await
            .expect_err("the recorded operation must reject changed recovery evidence");
        assert!(
            mismatch.to_string().contains("idempotency"),
            "changed evidence must fail as an idempotency conflict, got: {mismatch}"
        );
        let in_flight_replay =
            submit_install_distribution_rollout(&owner, &install_request, command.clone()).await?;
        assert_eq!(
            in_flight_replay,
            ModuleStaticDistributionRolloutReceipt {
                created: false,
                ..submitted.clone()
            }
        );
        for (phase, status) in [
            (
                ModuleReconciliationPhase::Prepared,
                ModuleStaticDistributionRolloutStatus::Preparing,
            ),
            (
                ModuleReconciliationPhase::Healthy,
                ModuleStaticDistributionRolloutStatus::Preparing,
            ),
            (
                ModuleReconciliationPhase::Active,
                ModuleStaticDistributionRolloutStatus::Activating,
            ),
        ] {
            assert!(
                observe_install_distribution_deployment(&owner, &install_request, command.clone())
                    .await?
                    .is_none()
            );
            #[cfg(target_os = "linux")]
            if phase == ModuleReconciliationPhase::Healthy
                && let Some(fixture) = native.as_ref()
            {
                let completion = fixture_db.require_external_completion();
                let (claim_id, receipt) =
                    fixture.verify(agent.clone(), submitted.rollout_id).await?;
                let rollout = owner.get(submitted.rollout_id).await?;
                assert_eq!(
                    rollout.status,
                    ModuleStaticDistributionRolloutStatus::Activating
                );
                assert_eq!(receipt.rollout_status, rollout.status);
                let [assignment] = rollout.assignments.as_slice() else {
                    return Err("expected one monolith from owner".into());
                };
                assert_eq!(assignment.phase, ModuleReconciliationPhase::Healthy);
                assert_eq!(
                    assignment.observation_revision,
                    receipt.observation_revision
                );
                assert!(assignment.active_claim_id.is_none());
                let evidence = assignment
                    .health_evidence
                    .as_ref()
                    .ok_or("missing health evidence")?;
                assert_eq!(
                    evidence.reference,
                    format!("native-serving-readiness:v1:{claim_id}")
                );
                assert!(evidence.digest.starts_with("sha256:"));
                // A durable Healthy report is deliberately insufficient for an
                // installer receipt. No workers or traffic were switched.
                assert!(
                    observe_install_distribution_deployment(
                        &owner,
                        &install_request,
                        command.clone()
                    )
                    .await?
                    .is_none()
                );
                completion.confirm();
                return Ok(());
            }

            let claim = ModuleStaticDistributionAssignmentClaimCommand {
                node_id: FIXTURE_NODE.into(),
                agent_id: FIXTURE_AGENT.into(),
            };
            let work = if phase == ModuleReconciliationPhase::Prepared {
                let work = agent
                    .claim_preparation(claim.clone())
                    .await?
                    .ok_or("owner did not give the pending role to the preparer")?;
                assert_eq!(agent.claim_preparation(claim).await?.as_ref(), Some(&work));
                work
            } else {
                assert!(
                    agent.claim_preparation(claim.clone()).await?.is_none(),
                    "the preparer must not claim a role once its bytes are prepared"
                );
                let work = agent
                    .claim_assignment(claim.clone())
                    .await?
                    .ok_or("owner did not issue the next role action")?;
                assert_eq!(agent.claim_assignment(claim).await?.as_ref(), Some(&work));
                work
            };
            let heartbeat = ModuleStaticDistributionAssignmentHeartbeatCommand {
                claim_id: work.claim_id,
                agent_id: FIXTURE_AGENT.into(),
            };
            assert!(matches!(
                agent
                    .heartbeat_assignment(ModuleStaticDistributionAssignmentHeartbeatCommand {
                        agent_id: "different-agent".into(),
                        ..heartbeat.clone()
                    })
                    .await,
                Err(ModuleStaticDistributionRolloutError::ClaimConflict)
            ));
            let renewed = agent.heartbeat_assignment(heartbeat).await?;
            assert_eq!(renewed.claim_id, work.claim_id);
            assert!(renewed.lease_expires_at >= work.lease_expires_at);
            assert!(renewed.lease_checked_at < renewed.lease_expires_at);
            assert!(
                renewed
                    .remaining_window()
                    .is_some_and(|window| { window > std::time::Duration::from_secs(290) })
            );
            assert_eq!(work.rollout.status, status);
            assert_eq!(work.assignment.role, ModuleStaticDistributionRole::Monolith);
            let report = ModuleStaticDistributionAssignmentReport {
                claim_id: work.claim_id,
                rollout_id: work.rollout.rollout_id,
                node_id: work.assignment.node_id,
                role: work.assignment.role,
                candidate_artifact_digest: work.assignment.candidate_artifact_digest,
                expected_observation_revision: work.expected_observation_revision,
                phase,
                distribution_release_id: work.rollout.distribution_release_id,
                distribution_release_revision: work.rollout.distribution_release_revision,
                composition_revision: work.rollout.composition_revision,
                composition_digest: work.rollout.composition_digest,
                bundle_root_digest: work.rollout.bundle_root_digest,
                role_set_digest: work.rollout.role_set_digest,
                policy_revision: work.rollout.policy_revision,
                executor_mode: work.rollout.executor_mode,
                health_evidence: (phase != ModuleReconciliationPhase::Prepared).then(|| {
                    ModuleReconciliationEvidence {
                        reference: "fixture:monolith-observation".into(),
                        digest: test_digest('e'),
                    }
                }),
                failure: None,
                agent_id: FIXTURE_AGENT.into(),
                idempotency_key: Uuid::new_v4(),
            };
            if phase == ModuleReconciliationPhase::Healthy {
                let unrelated_claim = ModuleStaticDistributionAssignmentReport {
                    claim_id: Uuid::new_v4(),
                    idempotency_key: Uuid::new_v4(),
                    ..report.clone()
                };
                assert!(matches!(
                    agent.report_assignment(unrelated_claim).await,
                    Err(ModuleStaticDistributionRolloutError::ClaimConflict)
                ));
                let premature_active = ModuleStaticDistributionAssignmentReport {
                    phase: ModuleReconciliationPhase::Active,
                    idempotency_key: Uuid::new_v4(),
                    ..report.clone()
                };
                assert!(matches!(
                    agent.report_assignment(premature_active).await,
                    Err(ModuleStaticDistributionRolloutError::InvalidTransition)
                ));
            }
            let mut first_report = agent.report_assignment(report.clone()).await?;
            assert!(first_report.created);
            let replayed_report = agent.report_assignment(report).await?;
            first_report.created = false;
            assert_eq!(replayed_report, first_report);
        }
        let observed =
            observe_install_distribution_deployment(&owner, &install_request, command.clone())
                .await?
                .ok_or("active monolith was not projected into the installer receipt")?;
        assert_eq!(observed.rollout_id, submitted.rollout_id);
        assert_eq!(observed.distribution, install_request.distribution);
        assert_eq!(observed.observations.len(), 1);
        assert_eq!(
            observed.observations[0].health_evidence_reference,
            "fixture:monolith-observation"
        );
        let retry = submit_install_distribution_rollout(&owner, &install_request, command).await?;
        assert!(!retry.created);
        assert_eq!(retry.rollout_id, submitted.rollout_id);

        Ok::<(), Box<dyn Error + Send + Sync>>(())
    })
    .await?;
    Ok(())
}

const FIXTURE_NODE: &str = "b87f44ff-02ab-4dd7-b686-b4022d36c0dd";
const FIXTURE_AGENT: &str = "fixture-monolith-agent";

struct FixtureAuthority(Uuid);

fn fixture_scope(authorized: bool) -> Result<(), ModuleStaticDistributionRolloutError> {
    if authorized {
        Ok(())
    } else {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "outside fixture scope".into(),
        ))
    }
}

#[async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for FixtureAuthority {
    async fn authorize_request(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        command: &ModuleStaticDistributionRolloutRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        fixture_scope(command.context.actor_id == self.0)
    }

    async fn authorize_report(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        command: &ModuleStaticDistributionAssignmentReport,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        fixture_scope(command.node_id == FIXTURE_NODE && command.agent_id == FIXTURE_AGENT)
    }

    async fn authorize_assignment_claim(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        command: &ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        fixture_scope(command.node_id == FIXTURE_NODE && command.agent_id == FIXTURE_AGENT)
    }

    async fn authorize_assignment_heartbeat(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _: &ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        fixture_scope(false)
    }

    async fn authorize_recovery(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _: &ModuleStaticDistributionRecoveryRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        fixture_scope(false)
    }
}

struct MonolithFixtureTopology;

#[async_trait]
impl ModuleStaticDistributionTopologyResolver for MonolithFixtureTopology {
    async fn resolve(
        &self,
        release: &ModuleStaticDistributionRelease,
        _: &str,
    ) -> Result<
        ModuleStaticDistributionTopologySnapshot,
        ModuleStaticDistributionTopologyResolveError,
    > {
        let roles = &release.evidence.roles;
        let [role] = roles.as_slice() else {
            return Err(ModuleStaticDistributionTopologyResolveError::Unavailable(
                "expected exactly one fixture role".into(),
            ));
        };
        let topology_reference = "fixture:monolith".to_string();
        let assignments = vec![ModuleStaticDistributionAssignment {
            node_id: FIXTURE_NODE.into(),
            role: role.role,
            candidate_artifact_digest: role.artifact_digest.clone(),
        }];
        let topology_digest =
            module_static_distribution_topology_digest(&topology_reference, &assignments).map_err(
                |error| ModuleStaticDistributionTopologyResolveError::Store(error.to_string()),
            )?;
        Ok(ModuleStaticDistributionTopologySnapshot {
            topology_reference,
            topology_digest,
            assignments,
        })
    }
}

fn signed_base_distribution(
    artifact_digest: String,
) -> Result<(InstallDistributionBinding, String), Box<dyn Error + Send + Sync>> {
    signed_base_distribution_for(artifact_digest, "test-distribution@1", &"a".repeat(64))
}

fn signed_base_distribution_for(
    artifact_digest: String,
    host_revision: &str,
    host_hash: &str,
) -> Result<(InstallDistributionBinding, String), Box<dyn Error + Send + Sync>> {
    let key = SigningKey::from_bytes(&[7; 32]);
    let public_key = key.verifying_key().to_bytes();
    let platform_source_digest = test_digest('1');
    let platform_source_reference = format!("cas://{platform_source_digest}");
    let toolchain_digest = test_digest('3');
    let build_target = "x86_64-unknown-linux-gnu";
    let source_digest = test_digest('9');
    let items = vec![ModuleStaticDistributionItem {
        promotion_id: Uuid::new_v4(),
        promotion_revision: 1,
        release_id: "fixture@0.1.0".into(),
        module_slug: "fixture".into(),
        module_version: "0.1.0".into(),
        cargo_package: "rustok-fixture".into(),
        entry_type: "FixtureModule".into(),
        source_reference: format!("cas://{source_digest}"),
        source_digest,
        dependency_lock_digest: test_digest('a'),
        executor_mode: ModuleStaticDistributionExecutorMode::StaticNative,
    }];
    let roles = vec![ModuleStaticDistributionRoleArtifact {
        role: ModuleStaticDistributionRole::Monolith,
        artifact_digest,
    }];
    let bundle_root_digest = test_digest('b');
    let now = Utc::now();
    let payload = ModuleStaticDistributionBootstrapReceiptPayload {
        contract: MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT.into(),
        preparation_id: Uuid::new_v4(),
        distribution_release_id: Uuid::new_v4(),
        host_composition_revision: host_revision.into(),
        host_composition_hash: host_hash.into(),
        preparation: ModuleStaticDistributionBootstrapPreparation {
            composition_revision: 1,
            composition_digest: module_static_distribution_composition_digest(
                &platform_source_reference,
                &platform_source_digest,
                &toolchain_digest,
                build_target,
                &items,
            )?,
            platform_source_reference,
            platform_source_digest,
            toolchain_digest,
            build_target: build_target.into(),
            items,
            evidence: ModuleStaticDistributionBuildEvidence {
                bundle_reference: format!("registry.example/rustok/base@{bundle_root_digest}"),
                bundle_root_digest,
                role_set_digest: ModuleStaticDistributionBuildEvidence::role_set_digest(&roles)?,
                roles,
                sbom_reference: "oci://base/sbom".into(),
                sbom_digest: test_digest('4'),
                provenance_reference: "oci://base/provenance".into(),
                provenance_digest: test_digest('5'),
                signature_reference: "oci://base/signature".into(),
                signature_digest: test_digest('6'),
                test_evidence_reference: "oci://base/tests".into(),
                test_evidence_digest: test_digest('7'),
            },
            admission: ModuleStaticDistributionReleaseAdmission {
                verifier_identity: "bootstrap-signer-fixture".into(),
                policy_revision: "policy@1".into(),
                evidence_reference: "oci://base/admission".into(),
                evidence_digest: test_digest('8'),
                signature_verified: true,
                provenance_verified: true,
                sbom_verified: true,
                test_evidence_verified: true,
                dependency_policy_verified: true,
            },
        },
        migration_plan_digest: test_digest('d'),
        data_contract_digest: test_digest('e'),
        signer_key_digest: format!("sha256:{}", hex::encode(Sha256::digest(public_key))),
        issued_at: now - Duration::minutes(1),
        expires_at: now + Duration::hours(1),
    };
    let signature = key.sign(&rustok_api::manifest_hash::canonical_json_bytes(&payload)?);
    let receipt = ModuleStaticDistributionBootstrapReceipt {
        payload,
        signature: STANDARD.encode(signature.to_bytes()),
    };
    let public_key = STANDARD.encode(public_key);
    let bytes = serde_json::to_vec(&receipt)?;
    let path = std::env::temp_dir().join(format!("rustok-signed-base-{}.json", Uuid::new_v4()));
    let mut file = std::fs::File::create_new(&path)?;
    let written = file.write_all(&bytes);
    drop(file);
    let loaded = written
        .map_err(Into::<Box<dyn Error + Send + Sync>>::into)
        .and_then(
            |()| Ok(load_base_distribution_receipt(&path, &public_key, now)?.into_binding()?),
        );
    std::fs::remove_file(&path)?;
    Ok((loaded?, public_key))
}

fn test_digest(digit: char) -> String {
    format!("sha256:{}", digit.to_string().repeat(64))
}
