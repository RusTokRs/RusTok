use super::*;

#[derive(Debug, Serialize)]
pub(crate) struct ModulePublishGovernanceDryRunPreview {
    pub(crate) action: String,
    pub(crate) request_id: String,
    pub(crate) actor: Option<String>,
    pub(crate) reason: Option<String>,
    pub(crate) reason_code: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ModuleYankDryRunPreview {
    pub(crate) action: String,
    pub(crate) slug: String,
    pub(crate) version: String,
    pub(crate) crate_name: String,
    pub(crate) current_local_version: String,
    pub(crate) matches_local_version: bool,
    pub(crate) package_manifest_path: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct ModuleOwnerTransferDryRunPreview {
    pub(crate) action: String,
    pub(crate) slug: String,
    pub(crate) crate_name: String,
    pub(crate) current_local_version: String,
    pub(crate) package_manifest_path: String,
    pub(crate) new_owner_user_id: String,
    pub(crate) reason: Option<String>,
    pub(crate) reason_code: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ModuleValidationStageDryRunPreview {
    pub(crate) action: String,
    pub(crate) request_id: String,
    pub(crate) stage: String,
    pub(crate) status: String,
    pub(crate) detail: Option<String>,
    pub(crate) reason_code: Option<String>,
    pub(crate) requeue: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct ModuleValidationStageRunPreview {
    pub(crate) action: String,
    pub(crate) slug: String,
    pub(crate) request_id: String,
    pub(crate) stage: String,
    pub(crate) requires_manual_confirmation: bool,
    pub(crate) running_detail: String,
    pub(crate) success_detail: String,
    pub(crate) failure_detail_prefix: String,
    pub(crate) commands: Vec<ModuleCommandPreview>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ModuleTestPlanPreview {
    pub(crate) slug: String,
    pub(crate) version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) scope: Option<ModuleTestScopePreview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) unit_case: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) integration_case: Option<ModuleIntegrationCasePreview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) database_case: Option<ModuleDatabaseCasePreview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cargo_graphs: Option<Vec<ModuleCargoGraphPreview>>,
    pub(crate) commands: Vec<ModuleCommandPreview>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ModuleIntegrationCasePreview {
    pub(crate) case: String,
    pub(crate) fixture: ModuleIntegrationFixture,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModuleIntegrationFixture {
    pub(crate) transport: String,
    pub(crate) database: String,
    #[serde(rename(deserialize = "migration-owners"))]
    pub(crate) migration_owners: Vec<String>,
    #[serde(rename(deserialize = "fixture-providers"))]
    pub(crate) fixture_providers: Vec<String>,
    #[serde(rename(deserialize = "external-services"))]
    pub(crate) external_services: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ModuleDatabaseCasePreview {
    pub(crate) case: String,
    pub(crate) fixture: ModuleDatabaseFixture,
    pub(crate) disposable_postgres_url_env: &'static str,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModuleDatabaseFixture {
    #[serde(rename(deserialize = "test-target"))]
    pub(crate) test_target: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) features: Vec<String>,
    #[serde(rename(deserialize = "owner-url-env"))]
    pub(crate) owner_url_env: String,
    #[serde(rename(deserialize = "migration-selections"))]
    pub(crate) migration_selections: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(rename(deserialize = "foundation-migrations"))]
    pub(crate) foundation_migrations: Vec<String>,
    #[serde(rename(deserialize = "fixture-providers"))]
    pub(crate) fixture_providers: Vec<String>,
    pub(crate) supervisor: String,
}

/// A Cargo tree observation, not a compiled artifact or linker graph.
#[derive(Debug, Serialize)]
pub(crate) struct ModuleCargoGraphPreview {
    pub(crate) command_index: usize,
    pub(crate) package: String,
    pub(crate) dependency_edges: &'static str,
    pub(crate) resolution_command: Vec<String>,
    pub(crate) unique_package_instances: usize,
    pub(crate) feature_variants: usize,
    pub(crate) elapsed_ms: u128,
    pub(crate) additional_project_owners: Vec<String>,
    pub(crate) packages: Vec<ModuleCargoGraphPackage>,
}

#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ModuleCargoGraphPackage {
    pub(crate) package: String,
    pub(crate) package_id_display: String,
    pub(crate) enabled_features: Vec<String>,
}

/// Declared source and command facts; not a resolved Cargo graph or a
/// mounted deployment. Unknown runtime prerequisites remain explicit.
#[derive(Debug, Serialize)]
pub(crate) struct ModuleTestScopePreview {
    pub(crate) selected_owners: Vec<ModuleTestOwnerPreview>,
    pub(crate) required_edges: Vec<ModuleTestOwnerEdge>,
    pub(crate) cargo_targets: Vec<ModuleTestCargoTarget>,
    pub(crate) starts_host: bool,
    pub(crate) starts_services: bool,
    pub(crate) explicit_wasm_target: bool,
    pub(crate) unresolved: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ModuleTestOwnerPreview {
    pub(crate) slug: String,
    pub(crate) crate_name: String,
    pub(crate) version: String,
    pub(crate) migration_sources: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ModuleTestOwnerEdge {
    pub(crate) consumer: String,
    pub(crate) provider: String,
    pub(crate) kind: &'static str,
    pub(crate) version_requirement: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ModuleTestCargoTarget {
    pub(crate) package: String,
    pub(crate) role: String,
    pub(crate) manifest_path: String,
    pub(crate) declared_default_features: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ModuleCommandPreview {
    pub(crate) label: String,
    pub(crate) argv: Vec<String>,
}
