use async_graphql::{EmptySubscription, Schema};
use rustok_core::ModuleRegistry;
use rustok_server::graphql::mutations::RootMutation;
use rustok_server::graphql::queries::RootQuery;
use sea_orm::{ConnectOptions, Database};
use uuid::Uuid;

async fn module_schema_contract() -> String {
    let url = format!(
        "sqlite:file:module_transition_schema_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await.expect("test database");
    let schema = Schema::build(RootQuery, RootMutation, EmptySubscription)
        .data(db)
        .data(ModuleRegistry::new())
        .finish();
    schema.sdl()
}

#[tokio::test]
async fn settings_recovery_mutations_fail_closed_without_host_policy_and_cipher() {
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use rustok_server::context::{AuthContext, TenantContext};
    use rustok_server::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};

    let db = Database::connect("sqlite::memory:")
        .await
        .expect("test database");
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let schema = Schema::build(RootQuery, RootMutation, EmptySubscription)
        .data(db)
        .data(AuthContext {
            user_id,
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions: vec![Permission::MODULES_MANAGE],
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        })
        .data(TenantContext {
            id: tenant_id,
            name: "Recovery policy test".to_string(),
            slug: "recovery-policy-test".to_string(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".to_string(),
            is_active: true,
        })
        .finish();
    let installation_id = Uuid::new_v4();
    let recovery_point_id = Uuid::new_v4();
    let idempotency_key = Uuid::new_v4();
    for fields in [
        format!(
            "createTenantArtifactSettingsRecoveryPoint(installationId: \"{installation_id}\", expectedInstallationRevision: 1, expectedSettingsRevision: 1, reason: \"Retain settings\", idempotencyKey: \"{idempotency_key}\") {{ recoveryPointId }}"
        ),
        format!(
            "purgeTenantArtifactSettings(installationId: \"{installation_id}\", recoveryPointId: \"{recovery_point_id}\", expectedInstallationRevision: 1, expectedSettingsRevision: 1, reason: \"Retire settings\", idempotencyKey: \"{idempotency_key}\") {{ purgeOperationId }}"
        ),
        format!(
            "restoreTenantArtifactSettings(recoveryPointId: \"{recovery_point_id}\", reason: \"Restore retained settings\", idempotencyKey: \"{idempotency_key}\") {{ restoreOperationId }}"
        ),
    ] {
        let scope = RbacRequestScope::new(
            tenant_id,
            user_id,
            vec![Permission::MODULES_MANAGE],
            UserRole::SuperAdmin,
        );
        let response = with_rbac_request_scope(
            Some(scope),
            schema.execute(format!("mutation {{ {fields} }}")),
        )
        .await;
        assert_eq!(response.errors.len(), 1, "{response:?}");
        assert_eq!(
            response.errors[0].message,
            "Artifact settings recovery is unavailable"
        );
    }
}

#[tokio::test]
async fn transition_graphql_contract_matches_the_owner_command_shape() {
    let contract = module_schema_contract().await;

    assert!(contract.contains("moduleTransitionCheckpoint(operationId: UUID!)"));
    assert!(contract.contains("activeModuleTransitions"));
    assert!(contract.contains("moduleRetentionHolds"));
    assert!(contract.contains("revision: Int!"));
    assert!(contract.contains("finalizeModuleTransition"));
    assert!(contract.contains("expectedRevision: Int!"));
    assert!(contract.contains("idempotencyKey: UUID!"));
    assert!(!contract.contains("triggerModuleRecovery"));
}

#[tokio::test]
async fn effective_policy_graphql_contract_is_the_redacted_owner_projection() {
    let contract = module_schema_contract().await;

    assert!(contract.contains("moduleEffectivePolicy: ModuleEffectivePolicy!"));
    assert!(contract.contains("type ModuleEffectivePolicy {"));
    assert!(contract.contains("policyRevision: String!"));
    assert!(contract.contains("type ModuleEffectivePolicyDecision {"));
    assert!(contract.contains("denialReasons: [ModuleEffectivePolicyDenialReason!]!"));
    assert!(contract.contains("type ModuleEffectivePolicyDenialReason {"));
    assert!(contract.contains("moduleSlug: String"));
    assert!(!contract.contains("ModuleEffectivePolicyFact"));
}

#[tokio::test]
async fn installed_modules_graphql_contract_is_the_browser_safe_projection() {
    let contract = module_schema_contract().await;
    let installed_module_block = contract
        .split_once("type InstalledModule {")
        .expect("InstalledModule type is present in GraphQL SDL")
        .1
        .split_once("\n}")
        .expect("InstalledModule type closes in GraphQL SDL")
        .0;
    let fields = installed_module_block
        .lines()
        .filter_map(|line| line.trim().split_once(':').map(|(name, _)| name.trim()))
        .collect::<Vec<_>>();

    assert_eq!(
        fields,
        [
            "slug",
            "source",
            "crateName",
            "version",
            "required",
            "dependencies",
        ]
    );
    assert!(contract.contains(
        "installedModules(limit: Int, offset: Int, snapshot: String): InstalledModulePage!"
    ));
    assert!(contract.contains("rows: [InstalledModule!]!"));
    assert!(!installed_module_block.contains("git:"));
    assert!(!installed_module_block.contains("rev:"));
    assert!(!installed_module_block.contains("path:"));
}

#[tokio::test]
async fn tenant_modules_graphql_contract_is_the_owner_static_lifecycle_projection() {
    let contract = module_schema_contract().await;
    let tenant_module_block = contract
        .split_once("type TenantModule {")
        .expect("TenantModule type is present in GraphQL SDL")
        .1
        .split_once("\n}")
        .expect("TenantModule type closes in GraphQL SDL")
        .0;
    let fields = tenant_module_block
        .lines()
        .filter_map(|line| line.trim().split_once(':').map(|(name, _)| name.trim()))
        .collect::<Vec<_>>();

    assert_eq!(fields, ["moduleSlug", "enabled", "settings", "revision"]);
    assert!(
        contract.contains(
            "tenantModules(limit: Int, offset: Int, snapshot: String): TenantModulePage!"
        )
    );
    assert!(contract.contains("rows: [TenantModule!]!"));
    assert!(contract.contains("tenantModuleSettings(moduleSlug: String!): TenantModule!"));
    assert!(!tenant_module_block.contains("activeIdempotencyKey"));
}

#[tokio::test]
async fn exact_settings_read_rejects_an_actor_from_another_tenant() {
    use rustok_server::context::{AuthContext, TenantContext};

    let tenant_id = Uuid::new_v4();
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let query = "{ tenantModuleSettings(moduleSlug: \"blog\") { revision } }";
    let schema = Schema::build(RootQuery, RootMutation, EmptySubscription)
        .data(db)
        .data(ModuleRegistry::new())
        .data(TenantContext {
            id: tenant_id,
            name: "Settings request".into(),
            slug: "settings-request".into(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".into(),
            is_active: true,
        })
        .finish();
    for (request, code) in [
        (async_graphql::Request::new(query), "UNAUTHENTICATED"),
        (
            async_graphql::Request::new(query).data(AuthContext {
                user_id: Uuid::new_v4(),
                session_id: Uuid::new_v4(),
                tenant_id: Uuid::new_v4(),
                permissions: vec![rustok_api::Permission::MODULES_MANAGE],
                client_id: None,
                scopes: vec![],
                grant_type: "direct".into(),
            }),
            "PERMISSION_DENIED",
        ),
    ] {
        let result = schema.execute(request).await;
        let [error] = result.errors.as_slice() else {
            panic!("expected one authorization error: {result:?}");
        };
        assert_eq!(
            error
                .extensions
                .as_ref()
                .and_then(|extensions| extensions.get("code")),
            Some(&async_graphql::Value::String(code.to_owned())),
        );
    }
}

#[tokio::test]
async fn module_registry_graphql_contract_is_the_canonical_static_projection() {
    let contract = module_schema_contract().await;
    let module_registry_block = contract
        .split_once("type ModuleRegistryItem {")
        .expect("ModuleRegistryItem type is present in GraphQL SDL")
        .1
        .split_once("\n}")
        .expect("ModuleRegistryItem type closes in GraphQL SDL")
        .0;
    let fields = module_registry_block
        .lines()
        .filter_map(|line| line.trim().split_once(':').map(|(name, _)| name.trim()))
        .collect::<Vec<_>>();

    assert_eq!(
        fields,
        [
            "moduleSlug",
            "name",
            "description",
            "version",
            "kind",
            "enabled",
            "lifecycleRevision",
            "dependencies",
            "ownership",
            "trustLevel",
            "hasAdminUi",
            "hasStorefrontUi",
            "uiClassification",
            "recommendedAdminSurfaces",
            "showcaseAdminSurfaces",
        ]
    );
    assert!(contract.contains(
        "moduleRegistry(limit: Int, offset: Int, snapshot: String): ModuleRegistryPage!"
    ));
    assert!(contract.contains("rows: [ModuleRegistryItem!]!"));
    assert!(!module_registry_block.contains("settingsSchema"));
}

#[tokio::test]
async fn marketplace_graphql_contract_uses_the_browser_safe_catalog_projection() {
    let contract = module_schema_contract().await;
    let marketplace_block = contract
        .split_once("type MarketplaceModule {")
        .expect("MarketplaceModule type is present in GraphQL SDL")
        .1
        .split_once("\n}")
        .expect("MarketplaceModule type closes in GraphQL SDL")
        .0;
    let fields = marketplace_block
        .lines()
        .filter_map(|line| line.trim().split_once(':').map(|(name, _)| name.trim()))
        .collect::<Vec<_>>();

    assert_eq!(
        fields,
        [
            "slug",
            "name",
            "latestVersion",
            "description",
            "source",
            "kind",
            "category",
            "tags",
            "iconUrl",
            "bannerUrl",
            "screenshots",
            "crateName",
            "dependencies",
            "ownership",
            "trustLevel",
            "rustokMinVersion",
            "rustokMaxVersion",
            "publisher",
            "checksumSha256",
            "signaturePresent",
            "versions",
            "hasAdminUi",
            "hasStorefrontUi",
            "uiClassification",
            "registryLifecycle",
            "compatible",
            "recommendedAdminSurfaces",
            "showcaseAdminSurfaces",
            "settingsSchema",
            "installed",
            "installedVersion",
            "updateAvailable",
        ]
    );

    let lifecycle_block = contract
        .split_once("type RegistryModuleLifecycle {")
        .expect("RegistryModuleLifecycle type is present in GraphQL SDL")
        .1
        .split_once("\n}")
        .expect("RegistryModuleLifecycle type closes in GraphQL SDL")
        .0;
    assert!(lifecycle_block.contains("ownerBinding: RegistryOwnerLifecycle"));
    assert!(contract.contains("owner: String!"));
    assert!(contract.contains("requestedBy: String!"));
    assert!(contract.contains("actor: String!"));
    let event_payload_block = contract
        .split_once("type RegistryGovernanceEventPayloadLifecycle {")
        .expect("RegistryGovernanceEventPayloadLifecycle type is present in GraphQL SDL")
        .1
        .split_once("\n}")
        .expect("RegistryGovernanceEventPayloadLifecycle type closes in GraphQL SDL")
        .0;
    assert!(event_payload_block.contains("automatedChecks: [RegistryAutomatedCheckLifecycle!]!"));
    let automated_check_block = contract
        .split_once("type RegistryAutomatedCheckLifecycle {")
        .expect("RegistryAutomatedCheckLifecycle type is present in GraphQL SDL")
        .1
        .split_once("\n}")
        .expect("RegistryAutomatedCheckLifecycle type closes in GraphQL SDL")
        .0;
    assert!(automated_check_block.contains("key: String!"));
    assert!(automated_check_block.contains("status: String!"));
    assert!(automated_check_block.contains("detail: String"));
    assert!(!contract.contains("type RegistryPrincipal {"));
}
