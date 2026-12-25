use std::collections::BTreeSet;
use std::sync::Arc;

use async_graphql::extensions::{
    Extension, ExtensionContext, ExtensionFactory, NextExecute, NextPrepareRequest,
};
use async_graphql::parser::types::{ExecutableDocument, OperationType, SelectionSet};
use async_graphql::{FieldError, Pos, Request, Response, ServerResult};
use rustok_api::{Permission, graphql::GraphQLError, has_effective_permission};

use crate::context::{AuthContext, TenantContext};
use crate::services::rbac_service::RbacService;
use sea_orm::DatabaseConnection;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum ModuleAuthority {
    Read,
    Manage,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ModuleGraphqlField {
    name: &'static str,
    authority: ModuleAuthority,
}

// This table describes the base Modules permission floor of protected root
// fields, not stronger host/direct-principal or transaction-bound owner
// authorization. Public/shell availability projections intentionally remain
// outside this list. Keep the actual field name and authority together.
const READ_QUERIES: &[&str] = &[
    "moduleEffectivePolicy",
    "moduleRegistry",
    "tenantModules",
    "artifactTenantLifecycle",
    "artifactUiContributions",
    "artifactUiActionAudit",
    "previewTenantArtifactSettingsPurge",
    "previewTenantArtifactDataPurge",
    "installedModules",
    "moduleCompositionSnapshot",
    "marketplace",
    "marketplaceModule",
    "moduleOperationRecoveryPlan",
    "failedModuleOperationRecoveryPlans",
    "moduleTransitionCheckpoint",
    "activeModuleTransitions",
    "moduleRetentionHolds",
];
const MANAGE_QUERIES: &[&str] = &[
    "tenantModuleSettings",
    "moduleDeployment",
    "marketplaceRegistryFreshness",
    "moduleArtifactSecurity",
    "tenantArtifactInstallations",
    "moduleDependencyPreview",
];
const READ_MUTATIONS: &[&str] = &["executeArtifactUiAction"];
const MANAGE_MUTATIONS: &[&str] = &[
    "installModule",
    "uninstallModule",
    "upgradeModule",
    "toggleModule",
    "setArtifactTenantEnabled",
    "activateTenantArtifact",
    "deactivateTenantArtifact",
    "uninstallTenantArtifact",
    "rollbackTenantArtifact",
    "rollbackModuleTransition",
    "startGovernedTenantArtifactTransition",
    "finalizeModuleTransition",
    "createTenantArtifactSettingsRecoveryPoint",
    "purgeTenantArtifactSettings",
    "restoreTenantArtifactSettings",
    "purgeTenantArtifactData",
    "retryFailedModuleOperationPostHook",
    "compensateFailedModuleOperation",
    "updateModuleSettings",
    "compareAndSwapModuleSettings",
    "quarantineModuleArtifact",
    "clearModuleArtifactQuarantine",
    "revokeModuleArtifact",
];

impl ModuleAuthority {
    fn permissions(self) -> &'static [Permission] {
        match self {
            Self::Read => &[
                Permission::MODULES_READ,
                Permission::MODULES_LIST,
                Permission::MODULES_MANAGE,
            ],
            Self::Manage => &[Permission::MODULES_MANAGE],
        }
    }

    fn permission_hint(self) -> &'static str {
        match self {
            Self::Read => "modules:read, modules:list, or modules:manage",
            Self::Manage => "modules:manage",
        }
    }

    fn allowed(self, permissions: &[Permission]) -> bool {
        self.permissions()
            .iter()
            .any(|required| has_effective_permission(permissions, required))
    }
}

/// Resolve the same permission floor at the resolver boundary (including
/// schema embeddings without document middleware). Intersect the original
/// credential-limited request snapshot with canonical RBAC; a later durable
/// grant cannot enlarge a narrower admitted OAuth credential.
pub(super) async fn require_module_authority(
    ctx: &async_graphql::Context<'_>,
    authority: ModuleAuthority,
) -> async_graphql::Result<()> {
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| FieldError::unauthenticated())?;
    let tenant = ctx.data::<TenantContext>()?;
    let denied = || {
        FieldError::permission_denied(&format!(
            "Permission denied: {} required",
            authority.permission_hint()
        ))
    };
    if auth.user_id.is_nil()
        || tenant.id.is_nil()
        || auth.tenant_id != tenant.id
        || !tenant.is_active
    {
        return Err(denied());
    }
    let requested = authority
        .permissions()
        .iter()
        .copied()
        .filter(|required| has_effective_permission(&auth.permissions, required))
        .collect::<Vec<_>>();
    if requested.is_empty() {
        return Err(denied());
    }
    let db = ctx.data::<DatabaseConnection>()?;
    let allowed = RbacService::has_any_permission(db, &tenant.id, &auth.user_id, &requested)
        .await
        .map_err(|_| {
            tracing::warn!(
                error_code = "module_authorization_unavailable",
                ?authority,
                "Module authorization is unavailable"
            );
            FieldError::internal_error("Module authorization is unavailable")
        })?;
    if !allowed {
        return Err(denied());
    }
    Ok(())
}

impl ModuleGraphqlField {
    fn classify(operation_type: OperationType, field_name: &str) -> Option<Self> {
        let (reads, manages) = match operation_type {
            OperationType::Query => (READ_QUERIES, MANAGE_QUERIES),
            OperationType::Mutation => (READ_MUTATIONS, MANAGE_MUTATIONS),
            OperationType::Subscription => return None,
        };
        reads
            .iter()
            .find(|name| **name == field_name)
            .map(|name| Self {
                name,
                authority: ModuleAuthority::Read,
            })
            .or_else(|| {
                manages
                    .iter()
                    .find(|name| **name == field_name)
                    .map(|name| Self {
                        name,
                        authority: ModuleAuthority::Manage,
                    })
            })
    }

    fn allowed(self, permissions: &[Permission]) -> bool {
        self.authority.allowed(permissions)
    }

    fn permission_hint(self) -> &'static str {
        self.authority.permission_hint()
    }
}

#[derive(Clone, Debug)]
struct ModuleGraphqlDocumentPolicy(Vec<ModuleGraphqlField>);

fn collect_fields(
    operation_type: OperationType,
    selection_set: &SelectionSet,
    document: &ExecutableDocument,
    fields: &mut BTreeSet<ModuleGraphqlField>,
) {
    let _completed = super::visit_selection_fields(document, selection_set, (), |field, ()| {
        if let Some(field) = ModuleGraphqlField::classify(operation_type, field.name.node.as_str())
        {
            fields.insert(field);
        }
        std::ops::ControlFlow::Continue(None)
    });
}

fn classify_document(request: &mut Request) -> ServerResult<()> {
    let operation_name = request.operation_name.clone();
    let document = request.parsed_query()?;
    let mut fields = BTreeSet::new();
    for operation in super::selected_operations(document, operation_name.as_deref()) {
        collect_fields(
            operation.node.ty,
            &operation.node.selection_set.node,
            document,
            &mut fields,
        );
    }
    if !fields.is_empty() {
        request
            .data
            .insert(ModuleGraphqlDocumentPolicy(fields.into_iter().collect()));
    }
    Ok(())
}

#[derive(Default)]
pub struct GraphqlModuleSecurityPolicy;

impl ExtensionFactory for GraphqlModuleSecurityPolicy {
    fn create(&self) -> Arc<dyn Extension> {
        Arc::new(GraphqlModuleSecurityPolicyExtension)
    }
}

struct GraphqlModuleSecurityPolicyExtension;

#[async_trait::async_trait]
impl Extension for GraphqlModuleSecurityPolicyExtension {
    async fn prepare_request(
        &self,
        ctx: &ExtensionContext<'_>,
        request: Request,
        next: NextPrepareRequest<'_>,
    ) -> ServerResult<Request> {
        let mut request = next.run(ctx, request).await?;
        classify_document(&mut request)?;
        Ok(request)
    }

    async fn execute(
        &self,
        ctx: &ExtensionContext<'_>,
        operation_name: Option<&str>,
        next: NextExecute<'_>,
    ) -> Response {
        if let Some(policy) = ctx.data_opt::<ModuleGraphqlDocumentPolicy>() {
            let auth = ctx.data_opt::<AuthContext>();
            let denied = policy
                .0
                .iter()
                .copied()
                .filter(|field| auth.is_none_or(|auth| !field.allowed(&auth.permissions)))
                .collect::<Vec<_>>();

            if !denied.is_empty() {
                tracing::warn!(
                    denied_fields = ?denied.iter().map(|field| field.name).collect::<Vec<_>>(),
                    operation_name_present = operation_name.is_some(),
                    "Rejected module GraphQL document before resolver execution"
                );
                let required = denied
                    .iter()
                    .map(|field| format!("{} -> {}", field.name, field.permission_hint()))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Response::from_errors(vec![
                    <FieldError as GraphQLError>::permission_denied(&format!(
                        "Forbidden module GraphQL operation. Required permissions: {required}"
                    ))
                    .into_server_error(Pos::default()),
                ]);
            }
        }

        next.run(ctx, operation_name).await
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ModuleAuthority, ModuleGraphqlDocumentPolicy, ModuleGraphqlField, classify_document,
    };
    use async_graphql::Request;
    use rustok_api::Permission;

    #[test]
    fn classifies_module_fields_inside_fragments_and_subscriptions() {
        let mut request = Request::new(
            r#"
                query ModuleState { ...ModuleFields }
                fragment ModuleFields on Query {
                    enabledModules
                    moduleEffectivePolicy { policyRevision }
                    moduleRegistry { rows { moduleSlug } }
                    artifactTenantLifecycle(
                        installationId: "00000000-0000-0000-0000-000000000000"
                    ) { expectedRevision }
                    artifactUiContributions(installationId: "00000000-0000-0000-0000-000000000000") { id }
                    artifactUiActionAudit(
                        installationId: "00000000-0000-0000-0000-000000000000"
                        contributionId: "apply"
                    ) { executionId }
                    moduleCompositionSnapshot { revision }
                    activeBuild { buildId }
                    buildHistory { buildId }
                }
            "#,
        );

        classify_document(&mut request).expect("document should parse");
        let policy = request
            .data
            .get(&std::any::TypeId::of::<ModuleGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<ModuleGraphqlDocumentPolicy>())
            .expect("module policy should be attached");

        assert!(!policy.0.iter().any(|field| field.name == "enabledModules"));
        assert!(
            policy
                .0
                .iter()
                .any(|field| field.name == "moduleEffectivePolicy"
                    && field.authority == ModuleAuthority::Read)
        );
        assert!(policy.0.iter().any(
            |field| field.name == "moduleRegistry" && field.authority == ModuleAuthority::Read
        ));
        assert!(
            policy
                .0
                .iter()
                .any(|field| field.name == "artifactTenantLifecycle"
                    && field.authority == ModuleAuthority::Read)
        );
        assert!(
            policy
                .0
                .iter()
                .any(|field| field.name == "artifactUiContributions"
                    && field.authority == ModuleAuthority::Read)
        );
        assert!(
            policy
                .0
                .iter()
                .any(|field| field.name == "artifactUiActionAudit"
                    && field.authority == ModuleAuthority::Read)
        );
        assert!(
            policy
                .0
                .iter()
                .any(|field| field.name == "moduleCompositionSnapshot"
                    && field.authority == ModuleAuthority::Read)
        );
        assert!(
            !policy
                .0
                .iter()
                .any(|field| { matches!(field.name, "activeBuild" | "buildHistory") })
        );

        let mut sub_request =
            Request::new(r#"subscription BuildState { buildProgress { buildId } }"#);
        classify_document(&mut sub_request).expect("subscription document should parse");
        assert!(
            sub_request
                .data
                .get(&std::any::TypeId::of::<ModuleGraphqlDocumentPolicy>())
                .is_none(),
            "buildProgress is guarded by host authority in its resolver, not tenant module permissions"
        );
    }

    #[test]
    fn ignores_module_fields_in_unselected_operations() {
        let query = r#"
            query PublicInfo { ping }
            query ModuleState { moduleRegistry { rows { moduleSlug } } }
        "#;

        let mut public = Request::new(query).operation_name("PublicInfo");
        classify_document(&mut public).expect("document should parse");
        assert!(
            public
                .data
                .get(&std::any::TypeId::of::<ModuleGraphqlDocumentPolicy>())
                .is_none()
        );

        let mut admin = Request::new(query).operation_name("ModuleState");
        classify_document(&mut admin).expect("document should parse");
        let policy = admin
            .data
            .get(&std::any::TypeId::of::<ModuleGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<ModuleGraphqlDocumentPolicy>())
            .expect("selected module policy should be attached");
        assert_eq!(policy.0.len(), 1);
        assert_eq!(policy.0[0].name, "moduleRegistry");
    }

    #[test]
    fn cyclic_fragments_are_bounded_and_module_fields_are_still_detected() {
        let mut request = Request::new(
            r#"
                query ModuleState { ...A }
                fragment A on Query { ...B }
                fragment B on Query {
                    ...A
                    moduleRegistry { rows { moduleSlug } }
                }
            "#,
        );

        classify_document(&mut request).expect("cyclic document should parse");
        let policy = request
            .data
            .get(&std::any::TypeId::of::<ModuleGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<ModuleGraphqlDocumentPolicy>())
            .expect("module policy should be attached");
        assert!(policy.0.iter().any(|field| field.name == "moduleRegistry"));
    }

    #[test]
    fn classifies_module_mutations_as_manage() {
        let mut request = Request::new(
            r#"mutation ChangeModules { toggleModule(moduleSlug: "blog", enabled: true) { moduleSlug } }"#,
        );

        classify_document(&mut request).expect("document should parse");
        let policy = request
            .data
            .get(&std::any::TypeId::of::<ModuleGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<ModuleGraphqlDocumentPolicy>())
            .expect("module policy should be attached");

        assert_eq!(policy.0.len(), 1);
        assert_eq!(policy.0[0].authority, ModuleAuthority::Manage);
    }

    #[test]
    fn classifies_marketplace_registry_freshness_as_manage() {
        let mut request = Request::new(
            r#"
                query MarketplaceRegistryFreshness {
                    marketplaceRegistryFreshness { registryId }
                }
            "#,
        );

        classify_document(&mut request).expect("document should parse");
        let policy = request
            .data
            .get(&std::any::TypeId::of::<ModuleGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<ModuleGraphqlDocumentPolicy>())
            .expect("module policy should be attached");

        assert_eq!(policy.0.len(), 1);
        assert_eq!(policy.0[0].name, "marketplaceRegistryFreshness");
        assert_eq!(policy.0[0].authority, ModuleAuthority::Manage);
    }

    #[test]
    fn classifies_artifact_ui_actions_as_read_before_dynamic_rbac() {
        let mut request = Request::new(
            r#"
                mutation ExecuteArtifactUiAction {
                    executeArtifactUiAction(
                        installationId: "00000000-0000-0000-0000-000000000000"
                        contributionId: "apply"
                        input: {}
                        idempotencyKey: "00000000-0000-0000-0000-000000000000"
                    )
                }
            "#,
        );

        classify_document(&mut request).expect("document should parse");
        let policy = request
            .data
            .get(&std::any::TypeId::of::<ModuleGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<ModuleGraphqlDocumentPolicy>())
            .expect("module policy should be attached");

        assert_eq!(policy.0.len(), 1);
        assert_eq!(policy.0[0].name, "executeArtifactUiAction");
        assert_eq!(policy.0[0].authority, ModuleAuthority::Read);
    }

    #[test]
    fn classifies_tenant_artifact_lifecycle_mutations_as_manage() {
        let mut request = Request::new(
            r#"
                mutation TenantArtifactLifecycle {
                    setArtifactTenantEnabled(
                        installationId: "00000000-0000-0000-0000-000000000000"
                        enabled: true
                        expectedRevision: 1
                        reason: "enable"
                        idempotencyKey: "00000000-0000-0000-0000-000000000001"
                    ) { revision }
                    activateTenantArtifact(
                        installationId: "00000000-0000-0000-0000-000000000000"
                        expectedRevision: 1
                        reason: "activate"
                        idempotencyKey: "11111111-1111-1111-1111-111111111111"
                    ) { operationId }
                    deactivateTenantArtifact(
                        installationId: "00000000-0000-0000-0000-000000000000"
                        expectedRevision: 2
                        reason: "deactivate"
                        idempotencyKey: "22222222-2222-2222-2222-222222222222"
                    ) { operationId }
                    uninstallTenantArtifact(
                        installationId: "00000000-0000-0000-0000-000000000000"
                        expectedRevision: 3
                        reason: "uninstall"
                        idempotencyKey: "33333333-3333-3333-3333-333333333333"
                    ) { operationId }
                    rollbackTenantArtifact(
                        installationId: "00000000-0000-0000-0000-000000000000"
                        expectedRevision: 4
                        reason: "rollback"
                        idempotencyKey: "44444444-4444-4444-4444-444444444444"
                        targetCapabilityGrantRevision: 1
                        migrationRollbackMode: REVERSIBLE
                    ) { targetInstallationId }
                }
            "#,
        );

        classify_document(&mut request).expect("document should parse");
        let policy = request
            .data
            .get(&std::any::TypeId::of::<ModuleGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<ModuleGraphqlDocumentPolicy>())
            .expect("module policy should be attached");

        assert_eq!(policy.0.len(), 5);
        assert!(policy.0.iter().all(|field| {
            field.authority == ModuleAuthority::Manage
                && matches!(
                    field.name,
                    "setArtifactTenantEnabled"
                        | "activateTenantArtifact"
                        | "deactivateTenantArtifact"
                        | "uninstallTenantArtifact"
                        | "rollbackTenantArtifact"
                )
        }));
    }

    #[test]
    fn classifies_global_artifact_security_query_and_mutations_as_manage() {
        let mut query_request = Request::new(
            r#"
                query ReadReleaseSecurity {
                    moduleArtifactSecurity(
                        moduleSlug: "example"
                        version: "1.2.3"
                        payloadDigest: "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    ) { revision status }
                }
            "#,
        );
        classify_document(&mut query_request).expect("query should parse");
        let query_policy = query_request
            .data
            .get(&std::any::TypeId::of::<ModuleGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<ModuleGraphqlDocumentPolicy>())
            .expect("artifact security query policy should be attached");
        assert_eq!(query_policy.0.len(), 1);
        assert_eq!(query_policy.0[0].name, "moduleArtifactSecurity");
        assert_eq!(query_policy.0[0].authority, ModuleAuthority::Manage);

        let mut mutation_request = Request::new(
            r#"
                mutation ChangeReleaseSecurity {
                    quarantineModuleArtifact(
                        moduleSlug: "example"
                        version: "1.2.3"
                        payloadDigest: "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                        expectedRevision: "0"
                        policyRevision: "policy-r1"
                        reasonCode: "security-review"
                        reasonDetail: "reviewed"
                        idempotencyKey: "00000000-0000-0000-0000-000000000001"
                    ) { created }
                    clearModuleArtifactQuarantine(
                        moduleSlug: "example"
                        version: "1.2.3"
                        payloadDigest: "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                        expectedRevision: "1"
                        policyRevision: "policy-r2"
                        reasonCode: "security-review"
                        reasonDetail: "cleared"
                        idempotencyKey: "00000000-0000-0000-0000-000000000002"
                    ) { created }
                    revokeModuleArtifact(
                        moduleSlug: "example"
                        version: "1.2.3"
                        payloadDigest: "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                        expectedRevision: "2"
                        policyRevision: "policy-r3"
                        reasonCode: "security-review"
                        reasonDetail: "revoked"
                        idempotencyKey: "00000000-0000-0000-0000-000000000003"
                    ) { created }
                }
            "#,
        );
        classify_document(&mut mutation_request).expect("mutations should parse");
        let mutation_policy = mutation_request
            .data
            .get(&std::any::TypeId::of::<ModuleGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<ModuleGraphqlDocumentPolicy>())
            .expect("artifact security mutation policy should be attached");

        assert_eq!(mutation_policy.0.len(), 3);
        assert!(
            mutation_policy
                .0
                .iter()
                .all(|field| field.authority == ModuleAuthority::Manage)
        );
        for name in [
            "quarantineModuleArtifact",
            "clearModuleArtifactQuarantine",
            "revokeModuleArtifact",
        ] {
            assert!(mutation_policy.0.iter().any(|field| field.name == name));
        }
    }

    #[test]
    fn classifies_previews_transition_recovery_and_reviewed_settings_fields() {
        use async_graphql::parser::types::OperationType::{Mutation, Query};
        for name in [
            "previewTenantArtifactSettingsPurge",
            "previewTenantArtifactDataPurge",
            "moduleTransitionCheckpoint",
            "activeModuleTransitions",
            "moduleRetentionHolds",
        ] {
            assert_eq!(
                ModuleGraphqlField::classify(Query, name).unwrap().authority,
                ModuleAuthority::Read
            );
        }
        for name in [
            "tenantModuleSettings",
            "moduleDeployment",
            "tenantArtifactInstallations",
        ] {
            assert_eq!(
                ModuleGraphqlField::classify(Query, name).unwrap().authority,
                ModuleAuthority::Manage
            );
        }
        for name in [
            "compareAndSwapModuleSettings",
            "rollbackModuleTransition",
            "startGovernedTenantArtifactTransition",
            "finalizeModuleTransition",
            "createTenantArtifactSettingsRecoveryPoint",
            "purgeTenantArtifactSettings",
            "restoreTenantArtifactSettings",
            "purgeTenantArtifactData",
        ] {
            assert_eq!(
                ModuleGraphqlField::classify(Mutation, name)
                    .unwrap()
                    .authority,
                ModuleAuthority::Manage
            );
        }
        for name in [
            "enabledModules",
            "storefrontEnabledModules",
            "moduleNavigation",
        ] {
            assert!(ModuleGraphqlField::classify(Query, name).is_none());
        }
    }

    fn scoped_auth(
        tenant_id: uuid::Uuid,
        permissions: Vec<Permission>,
    ) -> crate::context::AuthContext {
        crate::context::AuthContext {
            user_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::nil(),
            tenant_id,
            client_id: Some(uuid::Uuid::new_v4()),
            grant_type: "client_credentials".into(),
            scopes: permissions.iter().map(ToString::to_string).collect(),
            permissions,
        }
    }

    #[tokio::test]
    async fn omitted_manage_field_in_mixed_document_cannot_run_earlier_mutation() {
        use async_graphql::{EmptySubscription, Object, Schema};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        struct QueryRoot;
        #[Object]
        impl QueryRoot {
            async fn ping(&self) -> bool {
                true
            }
        }
        struct MutationRoot(Arc<AtomicUsize>);
        #[Object]
        impl MutationRoot {
            async fn execute_artifact_ui_action(&self) -> bool {
                self.0.fetch_add(1, Ordering::SeqCst);
                true
            }
            async fn compare_and_swap_module_settings(&self) -> bool {
                self.0.fetch_add(1, Ordering::SeqCst);
                true
            }
        }
        let executions = Arc::new(AtomicUsize::new(0));
        let schema = Schema::build(
            QueryRoot,
            MutationRoot(executions.clone()),
            EmptySubscription,
        )
        .extension(super::GraphqlModuleSecurityPolicy)
        .finish();
        let auth = scoped_auth(uuid::Uuid::new_v4(), vec![Permission::MODULES_READ]);
        let response = schema.execute(Request::new(
            "mutation Mixed { allowed: executeArtifactUiAction ...Protected } fragment Protected on MutationRoot { hidden: compareAndSwapModuleSettings }"
        ).data(auth)).await;
        assert_eq!(response.errors.len(), 1, "{response:?}");
        assert!(
            response.errors[0]
                .message
                .contains("compareAndSwapModuleSettings"),
            "{response:?}"
        );
        assert_eq!(executions.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn real_resolvers_reject_narrow_or_mismatched_context_without_document_extension() {
        use crate::graphql::{
            module_rollback::ModuleRollbackMutation,
            module_settings_cas::ModuleSettingsCasMutation, mutations::RootMutation,
            queries::RootQuery,
        };
        use async_graphql::{EmptySubscription, MergedObject, Schema};
        #[derive(Default, MergedObject)]
        struct MutationRoot(
            RootMutation,
            ModuleSettingsCasMutation,
            ModuleRollbackMutation,
        );
        let tenant_id = uuid::Uuid::new_v4();
        let tenant = crate::context::TenantContext {
            id: tenant_id,
            name: "Tenant".into(),
            slug: "tenant".into(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".into(),
            is_active: true,
        };
        // No DB in the schema: denied requests must fail at the credential
        // ceiling or tenant check before consulting live owner state.
        let schema = Schema::build(RootQuery, MutationRoot::default(), EmptySubscription)
            .data(tenant)
            .finish();
        let id = uuid::Uuid::new_v4();
        let denied_commands = [
            format!(
                "mutation {{ finalizeModuleTransition(operationId: \"{id}\", expectedRevision: 1, idempotencyKey: \"{id}\") {{ revision }} }}"
            ),
            format!(
                "mutation {{ compareAndSwapModuleSettings(moduleSlug: \"blog\", expectedEnabled: true, expectedSettings: \"{{}}\", settings: \"{{}}\", expectedRevision: 1, idempotencyKey: \"{id}\") {{ revision }} }}"
            ),
            format!(
                "mutation {{ rollbackModuleTransition(operationId: \"{id}\", expectedRevision: 1, reason: \"rollback\", idempotencyKey: \"{id}\") {{ operationId }} }}"
            ),
        ];
        for command in denied_commands {
            let response = schema
                .execute(
                    Request::new(command)
                        .data(scoped_auth(tenant_id, vec![Permission::MODULES_READ])),
                )
                .await;
            assert_eq!(response.errors.len(), 1, "{response:?}");
            assert_eq!(
                response.errors[0].message,
                "Permission denied: modules:manage required"
            );
        }
        let response = schema
            .execute(
                Request::new("{ moduleRetentionHolds { holdId } }").data(scoped_auth(
                    uuid::Uuid::new_v4(),
                    vec![Permission::MODULES_MANAGE],
                )),
            )
            .await;
        assert_eq!(response.errors.len(), 1, "{response:?}");
        assert!(
            response.errors[0].message.starts_with("Permission denied:"),
            "{response:?}"
        );
    }

    #[tokio::test]
    async fn exact_static_settings_shared_reader_denies_read_only_credential() {
        use crate::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};
        use rustok_api::{PortErrorKind, StaticModuleSettingsAdminReader};
        let tenant_id = uuid::Uuid::new_v4();
        let tenant = crate::context::TenantContext {
            id: tenant_id,
            name: "Tenant".into(),
            slug: "tenant".into(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".into(),
            is_active: true,
        };
        let auth = scoped_auth(tenant_id, vec![Permission::MODULES_READ]);
        let reader = crate::services::static_module_settings_admin::ServerStaticModuleSettingsAdminReader::new(
            sea_orm::Database::connect("sqlite::memory:").await.unwrap(),
            rustok_core::ModuleRegistry::new(),
        );
        // Even a broader available role/permission resolution cannot elevate
        // this admitted credential. The empty DB must never reach owner reads.
        let scope = RbacRequestScope::new(
            tenant_id,
            auth.user_id,
            vec![Permission::MODULES_MANAGE],
            rustok_core::UserRole::SuperAdmin,
        );
        let result =
            with_rbac_request_scope(Some(scope), reader.read(&tenant, &auth, "blog")).await;
        assert_eq!(result.unwrap_err().kind, PortErrorKind::Forbidden);
    }

    #[tokio::test]
    async fn resolver_permission_is_the_intersection_of_admitted_and_live_scope() {
        use crate::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};
        use async_graphql::{Context, EmptyMutation, EmptySubscription, Object, Schema};
        use rustok_core::UserRole;
        struct QueryRoot;
        #[Object]
        impl QueryRoot {
            async fn read_gate(&self, ctx: &Context<'_>) -> async_graphql::Result<bool> {
                super::require_module_authority(ctx, ModuleAuthority::Read).await?;
                Ok(true)
            }
            async fn manage_gate(&self, ctx: &Context<'_>) -> async_graphql::Result<bool> {
                super::require_module_authority(ctx, ModuleAuthority::Manage).await?;
                Ok(true)
            }
        }
        let tenant_id = uuid::Uuid::new_v4();
        let schema = Schema::build(QueryRoot, EmptyMutation, EmptySubscription)
            .data(sea_orm::Database::connect("sqlite::memory:").await.unwrap())
            .data(crate::context::TenantContext {
                id: tenant_id,
                name: "Tenant".into(),
                slug: "tenant".into(),
                domain: None,
                settings: serde_json::json!({}),
                default_locale: "en".into(),
                is_active: true,
            })
            .finish();
        for (admitted, live, field, allowed) in [
            (
                Permission::MODULES_READ,
                Permission::MODULES_MANAGE,
                "readGate",
                true,
            ),
            (
                Permission::MODULES_READ,
                Permission::MODULES_MANAGE,
                "manageGate",
                false,
            ),
            (
                Permission::MODULES_MANAGE,
                Permission::MODULES_READ,
                "manageGate",
                false,
            ),
            (
                Permission::MODULES_READ,
                Permission::MODULES_LIST,
                "readGate",
                false,
            ),
            (
                Permission::MODULES_MANAGE,
                Permission::MODULES_MANAGE,
                "manageGate",
                true,
            ),
        ] {
            let auth = scoped_auth(tenant_id, vec![admitted]);
            let scope =
                RbacRequestScope::new(tenant_id, auth.user_id, vec![live], UserRole::SuperAdmin);
            let response = with_rbac_request_scope(
                Some(scope),
                schema.execute(Request::new(format!("{{ {field} }}")).data(auth)),
            )
            .await;
            assert_eq!(
                response.errors.is_empty(),
                allowed,
                "{admitted:?} & {live:?}: {response:?}"
            );
        }
    }

    #[test]
    fn module_manage_permission_includes_module_reads() {
        assert!(
            ModuleGraphqlField {
                name: "artifactUiContributions",
                authority: ModuleAuthority::Read,
            }
            .allowed(&[Permission::MODULES_MANAGE])
        );
    }
}
