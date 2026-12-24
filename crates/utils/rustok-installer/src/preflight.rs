use serde::{Deserialize, Serialize};

use crate::plan::{
    DatabaseEngine, InstallEnvironment, InstallEventDelivery, InstallPlan, SeedProfile,
};
use crate::secrets::SecretMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightSeverity {
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightIssue {
    pub severity: PreflightSeverity,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightReport {
    pub issues: Vec<PreflightIssue>,
}

impl PreflightReport {
    pub fn passed(&self) -> bool {
        !self
            .issues
            .iter()
            .any(|issue| issue.severity == PreflightSeverity::Error)
    }
}

pub const DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_CODE: &str = "distribution_deployment_unavailable";
pub const DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_MESSAGE: &str = "Installation requires the owner-controlled distribution rollout adapter for the exact role bundle.";

pub const EVENT_DELIVERY_UNAVAILABLE_CODE: &str = "event_delivery_unavailable";
pub const EVENT_DELIVERY_UNAVAILABLE_MESSAGE: &str =
    "The selected event delivery installation schema is not available in this build.";

pub fn evaluate_preflight(plan: &InstallPlan) -> PreflightReport {
    evaluate_preflight_with_deployment(plan, true)
}

/// Evaluate host capability as well as plan policy. The delivery capability
/// is for the requested profile, not a claim that its database is prepared.
pub fn evaluate_preflight_with_host_capabilities(
    plan: &InstallPlan,
    distribution_deployment_available: bool,
    event_delivery_available: bool,
) -> PreflightReport {
    let mut report = evaluate_preflight_with_deployment(plan, distribution_deployment_available);
    if !event_delivery_available {
        report.issues.push(error(
            EVENT_DELIVERY_UNAVAILABLE_CODE,
            EVENT_DELIVERY_UNAVAILABLE_MESSAGE,
        ));
    }
    report
}

/// Evaluates installer policy with the deployment capability selected by a host.
///
/// A plan alone cannot prove whether a host can reconcile and observe the
/// exact admitted distribution bundle, so CLI and HTTP adapters must supply
/// that capability explicitly.
pub fn evaluate_preflight_with_deployment(
    plan: &InstallPlan,
    distribution_deployment_available: bool,
) -> PreflightReport {
    let mut issues = Vec::new();

    if let Err(layout_error) = plan.placement.validate() {
        issues.push(error("invalid_instance_root", &layout_error.to_string()));
    }

    if plan.environment == InstallEnvironment::Production
        && plan.database.engine != DatabaseEngine::Postgres
    {
        issues.push(error(
            "production_database_engine",
            "Production installer runs must use PostgreSQL explicitly.",
        ));
    }

    if plan.database.engine == DatabaseEngine::Sqlite && plan.environment.is_production() {
        issues.push(error(
            "sqlite_production",
            "SQLite is allowed only for local, demo, and test installer runs.",
        ));
    }

    if plan.topology.event_delivery == InstallEventDelivery::Iggy {
        if plan.database.engine != DatabaseEngine::Postgres {
            issues.push(error(
                "iggy_requires_postgres",
                "Standalone Iggy installation requires PostgreSQL.",
            ));
        }
        if plan.database.create_if_missing {
            issues.push(error(
                "iggy_requires_prepared_database",
                "Iggy installation requires an existing database with an admitted journal and subscription inventory; automatic provisioning is not available.",
            ));
        }
        issues.push(warning(
            "iggy_prepared_delivery_required",
            "Apply verifies the prepared Iggy schema and writer before installer mutations. Plan/preflight cannot verify live database admission.",
        ));
    }

    if let Err(message) = plan.topology.validate() {
        issues.push(error("invalid_topology", &message));
    }
    if !distribution_deployment_available {
        issues.push(error(
            DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_CODE,
            DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_MESSAGE,
        ));
    }

    if plan.environment.is_production() && plan.secrets_mode == SecretMode::DotenvFile {
        issues.push(error(
            "dotenv_production",
            "dotenv-file secret mode is local/dev only and cannot be used for production installs.",
        ));
    }

    if plan.environment.is_production() && plan.seed_profile == SeedProfile::Dev {
        issues.push(error(
            "dev_seed_production",
            "development seed profile is not allowed for production installs.",
        ));
    }

    if plan.environment.is_production() && plan.import_demo_data {
        issues.push(warning(
            "demo_content_production",
            "Explicit sample content will be imported into the verified enabled owners. No demo principals are created.",
        ));
    }

    for (name, secret) in [
        ("database.url", &plan.database.url),
        ("admin.password", &plan.admin.password),
    ] {
        if let Some(value) = secret.as_plaintext() {
            if plan.environment.is_production() {
                issues.push(error(
                    "plaintext_secret_production",
                    &format!(
                        "{name} is plaintext; production installs must use a secret reference."
                    ),
                ));
            }

            if let Some(issue) = check_install_secret_value(name, value, plan.environment) {
                issues.push(issue);
            }
        }
    }

    if !plan.modules.disable.is_empty() {
        issues.push(warning(
            "schema_disable_not_supported",
            "Disabled modules affect tenant enablement intent only; v1 does not remove module-owned schema from the global migrator.",
        ));
    }

    PreflightReport { issues }
}

fn error(code: &str, message: &str) -> PreflightIssue {
    PreflightIssue {
        severity: PreflightSeverity::Error,
        code: code.to_string(),
        message: message.to_string(),
    }
}

fn warning(code: &str, message: &str) -> PreflightIssue {
    PreflightIssue {
        severity: PreflightSeverity::Warning,
        code: code.to_string(),
        message: message.to_string(),
    }
}

/// Apply the same value policy to direct values and resolved references.
pub(crate) fn check_install_secret_value(
    name: &str,
    value: &str,
    environment: InstallEnvironment,
) -> Option<PreflightIssue> {
    if value.trim().is_empty() {
        return Some(error("empty_secret", &format!("{name} is empty.")));
    }
    if known_sample_secret(value).is_some() {
        let message = format!("{name} contains a known sample secret.");
        return Some(if environment.is_production() {
            error("sample_secret", &message)
        } else {
            warning("sample_secret", &message)
        });
    }
    None
}

fn known_sample_secret(value: &str) -> Option<&'static str> {
    const SAMPLES: &[&str] = &[
        "admin12345",
        "change-me-in-production",
        "dev-password-123",
        "rustok:rustok",
        "postgres:postgres",
        "dev_secret_change_in_production",
    ];

    SAMPLES
        .iter()
        .copied()
        .find(|sample| value.contains(sample))
}

#[cfg(all(test, feature = "host-runtime"))]
mod tests {
    use super::*;
    use crate::{
        AdminBootstrap, DatabaseConfig, InstallDistributionBinding, InstallProfile,
        InstallTopology, InstallTopologyMode, ModuleSelection, SecretRef, SecretValue, SeedProfile,
        TenantBootstrap,
    };

    fn production_plan(
        database_engine: DatabaseEngine,
        admin_password: SecretValue,
    ) -> InstallPlan {
        InstallPlan {
            placement: crate::InstancePlacement::new("."),
            environment: InstallEnvironment::Production,
            profile: InstallProfile::Monolith,
            database: DatabaseConfig {
                engine: database_engine,
                url: SecretValue::Reference {
                    reference: SecretRef {
                        backend: "vault".to_string(),
                        key: "db".to_string(),
                    },
                },
                create_if_missing: false,
            },
            tenant: TenantBootstrap {
                slug: "default".to_string(),
                name: "Default".to_string(),
            },
            admin: AdminBootstrap {
                email: "admin@example.com".to_string(),
                password: admin_password,
            },
            modules: ModuleSelection::default(),
            topology: bound_topology(),
            seed_profile: SeedProfile::Minimal,
            import_demo_data: false,
            secrets_mode: SecretMode::ExternalSecret,
        }
    }

    fn bound_topology() -> InstallTopology {
        InstallTopology::for_mode(InstallTopologyMode::Monolith)
            .bind_composition("test".to_string(), "a".repeat(64))
            .bind_distribution(distribution())
    }

    #[test]
    fn iggy_install_requires_prepared_postgres_and_is_recorded_in_snapshot() {
        let mut plan = production_plan(
            DatabaseEngine::Sqlite,
            SecretValue::Reference {
                reference: SecretRef {
                    backend: "vault".into(),
                    key: "admin".into(),
                },
            },
        );
        plan.topology = plan
            .topology
            .with_event_delivery(InstallEventDelivery::Iggy);
        plan.database.create_if_missing = true;
        let report = evaluate_preflight(&plan);
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.code == "iggy_requires_postgres")
        );
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.code == "iggy_requires_prepared_database")
        );
        plan.database.engine = DatabaseEngine::Postgres;
        plan.database.create_if_missing = false;
        let report = evaluate_preflight(&plan);
        assert!(
            !report
                .issues
                .iter()
                .any(|i| i.code == "iggy_requires_postgres"
                    || i.code == "iggy_requires_prepared_database")
        );
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.code == "iggy_prepared_delivery_required")
        );
        assert_eq!(crate::redact_install_plan(&plan)["event_delivery"], "iggy");
        assert!(InstallEventDelivery::parse_cli_value("outbox_iggy").is_err());
        let unavailable = evaluate_preflight_with_host_capabilities(&plan, true, false);
        assert!(!unavailable.passed());
        assert!(
            unavailable
                .issues
                .iter()
                .any(|i| i.code == EVENT_DELIVERY_UNAVAILABLE_CODE)
        );
    }

    #[test]
    fn production_sqlite_fails_preflight() {
        let report = evaluate_preflight(&production_plan(
            DatabaseEngine::Sqlite,
            SecretValue::Reference {
                reference: SecretRef {
                    backend: "vault".to_string(),
                    key: "admin".to_string(),
                },
            },
        ));

        assert!(!report.passed());
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.code == "production_database_engine")
        );
    }

    #[test]
    fn production_demo_content_requires_opt_in_not_dev_seed() {
        let mut plan = production_plan(
            DatabaseEngine::Postgres,
            SecretValue::Reference {
                reference: SecretRef {
                    backend: "vault".to_owned(),
                    key: "admin".to_owned(),
                },
            },
        );
        let legacy_json = serde_json::to_value(&plan).unwrap();
        assert!(legacy_json.get("import_demo_data").is_none());
        let decoded: InstallPlan = serde_json::from_value(legacy_json).unwrap();
        assert!(!decoded.requests_demo_data());
        assert!(!plan.requests_demo_data());
        assert!(
            !evaluate_preflight(&plan)
                .issues
                .iter()
                .any(|issue| issue.code == "demo_content_production")
        );
        let clean_checksum = crate::checksum_json(&crate::redact_install_plan(&plan)).unwrap();

        plan.import_demo_data = true;
        assert!(plan.requests_demo_data());
        assert_eq!(plan.seed_profile, SeedProfile::Minimal);
        let report = evaluate_preflight(&plan);
        assert!(report.passed());
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.code == "demo_content_production")
        );
        assert_ne!(
            clean_checksum,
            crate::checksum_json(&crate::redact_install_plan(&plan)).unwrap()
        );

        plan.seed_profile = SeedProfile::Dev;
        assert!(!evaluate_preflight(&plan).passed());
        assert!(
            evaluate_preflight(&plan)
                .issues
                .iter()
                .any(|issue| issue.code == "dev_seed_production")
        );
    }

    #[test]
    fn production_plaintext_secret_fails_preflight() {
        let report = evaluate_preflight(&production_plan(
            DatabaseEngine::Postgres,
            SecretValue::Plaintext {
                value: "strong-but-plaintext".to_string(),
            },
        ));

        assert!(!report.passed());
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.code == "plaintext_secret_production")
        );
    }

    #[test]
    fn module_disable_warns_without_failing() {
        let mut plan = production_plan(
            DatabaseEngine::Postgres,
            SecretValue::Reference {
                reference: SecretRef {
                    backend: "vault".to_string(),
                    key: "admin".to_string(),
                },
            },
        );
        plan.modules.disable.push("commerce".to_string());

        let report = evaluate_preflight(&plan);

        assert!(report.passed());
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.code == "schema_disable_not_supported"
                    && issue.severity == PreflightSeverity::Warning)
        );
    }

    #[test]
    fn every_topology_requires_a_deployment_adapter() {
        let mut plan = production_plan(
            DatabaseEngine::Postgres,
            SecretValue::Reference {
                reference: SecretRef {
                    backend: "vault".to_string(),
                    key: "admin".to_string(),
                },
            },
        );
        plan.topology = InstallTopology::for_mode(InstallTopologyMode::Distributed)
            .bind_composition("distribution@1".to_string(), "a".repeat(64))
            .bind_distribution(distributed_distribution());

        let report = evaluate_preflight_with_deployment(&plan, false);

        assert!(!report.passed());
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.code == "distribution_deployment_unavailable")
        );

        let adapter_report = evaluate_preflight_with_deployment(&plan, true);
        assert!(adapter_report.passed());

        plan.topology = bound_topology();
        let monolith_report = evaluate_preflight_with_deployment(&plan, false);
        assert!(
            monolith_report
                .issues
                .iter()
                .any(|issue| issue.code == "distribution_deployment_unavailable")
        );
    }

    fn distribution() -> InstallDistributionBinding {
        let roles = vec![rustok_modules::ModuleStaticDistributionRoleArtifact {
            role: rustok_modules::ModuleStaticDistributionRole::Monolith,
            artifact_digest: format!("sha256:{}", "d".repeat(64)),
        }];
        InstallDistributionBinding {
            preparation_id: uuid::Uuid::from_u128(1),
            distribution_release_id: uuid::Uuid::from_u128(2),
            bundle_reference: format!("registry.example/rustok/base@sha256:{}", "b".repeat(64)),
            bundle_root_digest: format!("sha256:{}", "b".repeat(64)),
            role_set_digest:
                rustok_modules::ModuleStaticDistributionBuildEvidence::role_set_digest(&roles)
                    .unwrap(),
            roles,
            bootstrap_receipt: None,
        }
    }

    fn distributed_distribution() -> InstallDistributionBinding {
        let roles = [
            rustok_modules::ModuleStaticDistributionRole::Api,
            rustok_modules::ModuleStaticDistributionRole::AdminSsr,
            rustok_modules::ModuleStaticDistributionRole::StorefrontSsr,
            rustok_modules::ModuleStaticDistributionRole::Worker,
        ]
        .into_iter()
        .enumerate()
        .map(
            |(index, role)| rustok_modules::ModuleStaticDistributionRoleArtifact {
                role,
                artifact_digest: format!("sha256:{:064x}", index + 1),
            },
        )
        .collect::<Vec<_>>();
        InstallDistributionBinding {
            preparation_id: uuid::Uuid::from_u128(1),
            distribution_release_id: uuid::Uuid::from_u128(2),
            bundle_reference: format!("registry.example/rustok/base@sha256:{}", "b".repeat(64)),
            bundle_root_digest: format!("sha256:{}", "b".repeat(64)),
            role_set_digest:
                rustok_modules::ModuleStaticDistributionBuildEvidence::role_set_digest(&roles)
                    .unwrap(),
            roles,
            bootstrap_receipt: None,
        }
    }

    #[test]
    fn local_sample_secret_warns_without_failing() {
        let plan = InstallPlan {
            placement: crate::InstancePlacement::new("."),
            environment: InstallEnvironment::Local,
            profile: InstallProfile::DevLocal,
            database: DatabaseConfig {
                engine: DatabaseEngine::Postgres,
                url: SecretValue::Plaintext {
                    value: "postgres://rustok:rustok@localhost/rustok".to_string(),
                },
                create_if_missing: true,
            },
            tenant: TenantBootstrap {
                slug: "demo".to_string(),
                name: "Demo".to_string(),
            },
            admin: AdminBootstrap {
                email: "admin@local".to_string(),
                password: SecretValue::Plaintext {
                    value: "admin12345".to_string(),
                },
            },
            modules: ModuleSelection::default(),
            topology: bound_topology(),
            seed_profile: SeedProfile::Dev,
            import_demo_data: false,
            secrets_mode: SecretMode::DotenvFile,
        };

        let report = evaluate_preflight(&plan);

        assert!(report.passed());
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.code == "sample_secret"
                    && issue.severity == PreflightSeverity::Warning)
        );
    }
}
