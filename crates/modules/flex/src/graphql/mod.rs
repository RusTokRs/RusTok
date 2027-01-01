//! Owner-owned GraphQL surface for the Flex capability.

mod mutation;
mod query;
mod runtime;
mod types;

use std::time::Duration;

use async_graphql::{Context, ErrorExtensions, FieldError, Result};
use rustok_api::{
    Action, AuthContext, Permission, PortContext, PortErrorKind, Resource, TenantContext,
    graphql::GraphQLError, has_effective_permission,
};

pub use mutation::FlexMutation;
pub use query::FlexQuery;
pub use runtime::{AttachedValuesCommandError, AttachedValuesGraphqlPort, FlexGraphqlRuntime};
pub use types::*;

fn standalone_locale(
    ctx: &Context<'_>,
    explicit: Option<&str>,
) -> Result<rustok_api::RuntimeLocale> {
    crate::standalone_operation_locale(
        explicit,
        ctx.data_opt::<rustok_api::RequestContext>()
            .map(|request| request.locale.as_str()),
    )
    .map_err(map_flex_error)
}

fn require_authenticated_access(
    ctx: &Context<'_>,
    permission: Permission,
) -> Result<(TenantContext, AuthContext)> {
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    if !has_effective_permission(&auth.permissions, &permission) {
        return Err(<FieldError as GraphQLError>::permission_denied(&format!(
            "{permission} required"
        )));
    }

    let tenant = ctx.data::<TenantContext>()?;
    if auth.tenant_id != tenant.id {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Authenticated tenant does not match request tenant",
        ));
    }

    Ok((tenant.clone(), auth.clone()))
}

async fn require_access(
    ctx: &Context<'_>,
    permission: Permission,
) -> Result<(TenantContext, AuthContext)> {
    let access = require_authenticated_access(ctx, permission)?;
    rustok_api::graphql::require_module_enabled(ctx, "flex").await?;
    Ok(access)
}

/// Administering attached fields requires both the capability and the donor.
/// Neither historical storage nor a registered adapter grants tenant access.
async fn require_attached_access(
    ctx: &Context<'_>,
    permission: Permission,
    entity_type: Option<String>,
) -> Result<(TenantContext, AuthContext, String)> {
    let (tenant, auth) = require_authenticated_access(ctx, permission)?;
    let entity_type = resolve_entity_type(entity_type)?;
    // The selected module hook publishes identity and access policy. No
    // consumer-specific lookup or permission rule belongs in the capability.
    let descriptor = ctx
        .data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
        .and_then(|inputs| inputs.shared_get::<flex_ports::FlexDonorRegistry>())
        .and_then(|donors| donors.get(&entity_type))
        .or_else(|| {
            ctx.data_opt::<runtime::FlexGraphqlRuntime>()
                .and_then(|runtime| runtime.field_registry().donor_descriptor(&entity_type))
        })
        .ok_or_else(|| {
            map_flex_error(rustok_core::field_schema::FlexError::UnknownEntityType(
                entity_type.clone(),
            ))
        })?;
    if let Some(resource) = descriptor.resource {
        let owner_action = if matches!(permission.action, Action::Read | Action::List) {
            Action::Read
        } else if permission.resource == Resource::FlexEntries {
            Action::Update
        } else {
            Action::Manage
        };
        let owner_permission = Permission::new(resource, owner_action);
        if !has_effective_permission(&auth.permissions, &owner_permission)
            || (!matches!(owner_action, Action::Read) && auth.is_service_principal())
        {
            return Err(<FieldError as GraphQLError>::permission_denied(&format!(
                "{owner_permission} and an authorized principal required"
            )));
        }
    }
    rustok_api::graphql::require_modules_enabled(ctx, &["flex", descriptor.owner]).await?;
    runtime::runtime(ctx)?
        .field_registry()
        .get(&entity_type)
        .map_err(map_flex_error)?;
    Ok((tenant, auth, entity_type))
}

fn map_flex_error(error: rustok_core::field_schema::FlexError) -> FieldError {
    let mapped = crate::map_flex_error(error);
    match mapped.kind {
        crate::FlexMappedErrorKind::Internal => {
            <FieldError as GraphQLError>::internal_error(&mapped.message)
        }
        crate::FlexMappedErrorKind::NotFound => {
            <FieldError as GraphQLError>::not_found(&mapped.message)
        }
        crate::FlexMappedErrorKind::BadUserInput => {
            <FieldError as GraphQLError>::bad_user_input(&mapped.message)
        }
    }
}

fn attached_values_context(
    auth: &AuthContext,
    locale: String,
    idempotency_key: Option<String>,
) -> PortContext {
    let mut context = PortContext::new(
        auth.tenant_id.to_string(),
        auth.port_actor(),
        locale,
        uuid::Uuid::new_v4().to_string(),
    )
    .with_deadline(Duration::from_secs(5));
    context.idempotency_key = idempotency_key;
    context
}

fn map_attached_values_command_error(error: AttachedValuesCommandError) -> FieldError {
    let error = match error {
        AttachedValuesCommandError::Flex(error) => return map_flex_error(error),
        AttachedValuesCommandError::Owner(error) => error,
    };
    let field_error = match error.kind {
        PortErrorKind::Validation => <FieldError as GraphQLError>::bad_user_input(&error.message),
        PortErrorKind::NotFound => <FieldError as GraphQLError>::not_found(&error.message),
        PortErrorKind::Conflict => <FieldError as GraphQLError>::conflict(&error.message),
        PortErrorKind::Forbidden => <FieldError as GraphQLError>::permission_denied(&error.message),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => {
            <FieldError as GraphQLError>::internal_error(
                "Attached values are temporarily unavailable",
            )
        }
        PortErrorKind::InvariantViolation => <FieldError as GraphQLError>::internal_error(
            "Attached values could not be saved safely",
        ),
    };
    field_error.extend_with(|_, extensions| {
        extensions.set("ownerCode", error.code);
        extensions.set("retryable", error.retryable);
    })
}

fn map_attached_field_policy_error(error: crate::FlexAttachedFieldPolicyError) -> FieldError {
    match error {
        crate::FlexAttachedFieldPolicyError::Invalid(message) => {
            <FieldError as GraphQLError>::bad_user_input(&message)
        }
        crate::FlexAttachedFieldPolicyError::Storage(_) => {
            <FieldError as GraphQLError>::internal_error(
                "Flex attached field policy storage failed",
            )
        }
    }
}

fn map_flex_definition_command_error(error: rustok_api::PortError) -> FieldError {
    let field_error = match error.kind {
        PortErrorKind::Validation => <FieldError as GraphQLError>::bad_user_input(&error.message),
        PortErrorKind::Forbidden => <FieldError as GraphQLError>::permission_denied(&error.message),
        PortErrorKind::NotFound => <FieldError as GraphQLError>::not_found(&error.message),
        PortErrorKind::Conflict => <FieldError as GraphQLError>::conflict(&error.message),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => {
            <FieldError as GraphQLError>::internal_error(&error.message)
        }
        PortErrorKind::InvariantViolation => <FieldError as GraphQLError>::internal_error(
            "Flex definition command could not be confirmed safely",
        ),
    };
    field_error.extend_with(|_, extensions| {
        extensions.set("ownerCode", error.code);
        extensions.set("retryable", error.retryable);
    })
}

fn map_flex_definition_read_error(error: rustok_api::PortError) -> FieldError {
    let field_error = match error.kind {
        PortErrorKind::Validation => <FieldError as GraphQLError>::bad_user_input(&error.message),
        PortErrorKind::Forbidden => <FieldError as GraphQLError>::permission_denied(&error.message),
        _ => <FieldError as GraphQLError>::internal_error(
            "Flex definition directory could not be read",
        ),
    };
    field_error.extend_with(|_, extensions| {
        extensions.set("ownerCode", error.code);
        extensions.set("retryable", error.retryable);
    })
}

fn map_flex_attached_policy_read_error(error: rustok_api::PortError) -> FieldError {
    match error.kind {
        PortErrorKind::Validation => <FieldError as GraphQLError>::bad_user_input(&error.message),
        _ => <FieldError as GraphQLError>::internal_error("Flex attached field policy read failed"),
    }
}

fn map_standalone_field_policy_error(error: crate::FlexStandaloneFieldPolicyError) -> FieldError {
    match error {
        crate::FlexStandaloneFieldPolicyError::Invalid(message) => {
            <FieldError as GraphQLError>::bad_user_input(&message)
        }
        crate::FlexStandaloneFieldPolicyError::Storage(_) => {
            <FieldError as GraphQLError>::internal_error(
                "Flex standalone field policy storage failed",
            )
        }
    }
}

fn bad_user_input(message: impl AsRef<str>) -> FieldError {
    <FieldError as GraphQLError>::bad_user_input(message.as_ref())
}

fn resolve_entity_type(entity_type: Option<String>) -> Result<String> {
    let raw =
        entity_type.ok_or_else(|| bad_user_input("entity_type is required for attached fields"))?;
    crate::normalize_flex_entity_type(&raw).ok_or_else(|| {
        bad_user_input("entity_type must be a dot-namespaced identifier such as example.record")
    })
}

#[cfg(test)]
mod tests {
    use async_graphql::ErrorExtensions;

    use super::resolve_entity_type;

    fn error_code(error: &async_graphql::Error) -> Option<String> {
        error
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get("code"))
            .cloned()
            .and_then(|value| value.into_json().ok())
            .and_then(|value| value.as_str().map(ToOwned::to_owned))
    }

    #[tokio::test]
    async fn every_attached_graphql_operation_requires_both_modules_in_one_policy() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        use async_graphql::{EmptySubscription, Schema, Value};
        use rustok_api::{
            AuthContext, HostRuntimeContext, Permission, TenantContext,
            graphql::GraphqlRuntimeInputs,
            module_policy::{
                ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
                ModuleEffectivePolicyReaderError, ModuleEffectivePolicyView,
                SharedModuleEffectivePolicyReader,
            },
        };
        use uuid::Uuid;

        struct Policy {
            tenant_id: Uuid,
            flex: bool,
            product: bool,
            calls: Arc<AtomicUsize>,
        }

        #[async_trait::async_trait]
        impl ModuleEffectivePolicyReader for Policy {
            async fn resolve(
                &self,
                tenant_id: Uuid,
            ) -> std::result::Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError>
            {
                assert_eq!(tenant_id, self.tenant_id);
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(ModuleEffectivePolicyView {
                    policy_revision: "test".into(),
                    decisions: [("flex", self.flex), ("product", self.product)]
                        .into_iter()
                        .map(|(slug, enabled)| ModuleEffectivePolicyDecisionView {
                            module_slug: slug.into(),
                            enabled,
                            selection_source:
                                rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault,
                            policy_revision: "test".into(),
                            denial_reasons: vec![],
                        })
                        .collect(),
                })
            }
        }

        let tenant_id = Uuid::new_v4();
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("database fixture");
        let documents = [
            r#"{ fieldDefinitions(entityType: "product") { id } }"#,
            r#"{ fieldDefinition(entityType: "product", id: "00000000-0000-4000-8000-000000000001") { id } }"#,
            r#"{ attachedFieldPolicies(entityType: "product") { fieldKey } }"#,
            r#"{ attachedValues(entityType: "product", entityId: "00000000-0000-4000-8000-000000000001", preferredLocale: "en") { entityId } }"#,
            r#"mutation { createFieldDefinition(input: {idempotencyKey: "test-create-definition", entityType: "product", fieldKey: "test", fieldType: "text", label: {en: "Test"}}) { id } }"#,
            r#"mutation { updateFieldDefinition(id: "00000000-0000-4000-8000-000000000001", input: {entityType: "product", idempotencyKey: "test-update-definition", expectedRevision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}) { id } }"#,
            r#"mutation { deleteFieldDefinition(entityType: "product", id: "00000000-0000-4000-8000-000000000001", idempotencyKey: "test-deactivate-definition", expectedRevision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa") { success } }"#,
            r#"mutation { reorderFieldDefinitions(entityType: "product", items: [], idempotencyKey: "test-reorder-definition") { id } }"#,
            r#"mutation { setAttachedFieldPolicy(input: {entityType: "product", fieldKey: "test", classification: PUBLIC, aiExportAllowed: false}) { fieldKey } }"#,
            r#"mutation { resetAttachedFieldPolicy(input: {entityType: "product", fieldKey: "test"}) { fieldKey } }"#,
            r#"mutation { updateAttachedValues(input: {entityType: "product", entityId: "00000000-0000-4000-8000-000000000001", locale: "en"}) { entityId } }"#,
            r#"mutation { deleteAttachedValues(entityType: "product", entityId: "00000000-0000-4000-8000-000000000001") { success } }"#,
        ];
        for (flex, product, denied) in [(true, false, "product"), (false, true, "flex")] {
            let calls = Arc::new(AtomicUsize::new(0));
            let mut donors = flex_ports::FlexDonorRegistry::default();
            donors
                .declare(flex_ports::FlexDonorDescriptor {
                    owner: "product",
                    entity_type: "product",
                    resource: None,
                    storage: flex_ports::FlexDonorStorage::OwnerValues,
                    versioned: None,
                })
                .unwrap();
            let host = HostRuntimeContext::new(db.clone())
                .with_shared_value(donors)
                .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(Policy {
                    tenant_id,
                    flex,
                    product,
                    calls: calls.clone(),
                })));
            // No Flex runtime or donor tables: denial must precede all adapter access.
            let schema = Schema::build(super::FlexQuery, super::FlexMutation, EmptySubscription)
                .data(GraphqlRuntimeInputs::new(host))
                .data(TenantContext {
                    id: tenant_id,
                    name: "Tenant".into(),
                    slug: "tenant".into(),
                    domain: None,
                    settings: serde_json::json!({}),
                    default_locale: "en".into(),
                    is_active: true,
                })
                .data(AuthContext {
                    user_id: Uuid::new_v4(),
                    session_id: Uuid::new_v4(),
                    tenant_id,
                    permissions: vec![
                        Permission::FLEX_SCHEMAS_LIST,
                        Permission::FLEX_SCHEMAS_READ,
                        Permission::FLEX_SCHEMAS_CREATE,
                        Permission::FLEX_SCHEMAS_UPDATE,
                        Permission::FLEX_SCHEMAS_DELETE,
                        Permission::FLEX_ENTRIES_READ,
                        Permission::FLEX_ENTRIES_UPDATE,
                        Permission::FLEX_ENTRIES_DELETE,
                    ],
                    client_id: None,
                    scopes: vec![],
                    grant_type: "direct".into(),
                })
                .finish();
            for document in documents {
                let before = calls.load(Ordering::SeqCst);
                let response = schema.execute(document).await;
                assert_eq!(
                    response.errors.len(),
                    1,
                    "{document}: {:?}",
                    response.errors
                );
                let error = &response.errors[0];
                assert_eq!(
                    error.extensions.as_ref().and_then(|ext| ext.get("code")),
                    Some(&Value::from("MODULE_NOT_ENABLED")),
                    "{document}: {error:?}",
                );
                assert_eq!(
                    error.message,
                    format!("Module '{denied}' is not enabled for this tenant"),
                );
                assert_eq!(calls.load(Ordering::SeqCst), before + 1);
            }
        }
    }

    #[tokio::test]
    async fn accounting_fields_need_owner_permissions_in_addition_to_flex_permissions() {
        use async_graphql::{EmptySubscription, Schema};
        use uuid::Uuid;

        use super::{AuthContext, Permission, TenantContext};

        let tenant_id = Uuid::new_v4();
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let mut donors = flex_ports::FlexDonorRegistry::default();
        donors
            .declare(flex_ports::FlexDonorDescriptor {
                owner: "accounting",
                entity_type: "accounting.document",
                resource: Some(rustok_api::Resource::Accounting),
                storage: flex_ports::FlexDonorStorage::OwnerAnnotations,
                versioned: None,
            })
            .unwrap();
        let host = rustok_api::HostRuntimeContext::new(db).with_shared_value(donors);
        let schema = Schema::build(super::FlexQuery, super::FlexMutation, EmptySubscription)
            .data(rustok_api::graphql::GraphqlRuntimeInputs::new(host))
            .data(TenantContext {
                id: tenant_id,
                name: "Tenant".into(),
                slug: "tenant".into(),
                domain: None,
                settings: serde_json::json!({}),
                default_locale: "en".into(),
                is_active: true,
            })
            .data(AuthContext {
                user_id: Uuid::new_v4(),
                session_id: Uuid::new_v4(),
                tenant_id,
                permissions: vec![
                    Permission::FLEX_ENTRIES_READ,
                    Permission::FLEX_ENTRIES_UPDATE,
                    Permission::FLEX_SCHEMAS_CREATE,
                ],
                client_id: None,
                scopes: vec![],
                grant_type: "direct".into(),
            })
            .finish();

        for (request, missing_permission) in [
            (
                r#"{ attachedValues(entityType: "accounting.document", entityId: "00000000-0000-4000-8000-000000000001", preferredLocale: "en") { entityId } }"#,
                "accounting:read",
            ),
            (
                r#"mutation { updateAttachedValues(input: {entityType: "accounting.document", entityId: "00000000-0000-4000-8000-000000000001", locale: "en"}) { entityId } }"#,
                "accounting:update",
            ),
            (
                r#"mutation { createFieldDefinition(input: {idempotencyKey: "test-create-definition", entityType: "accounting.document", fieldKey: "test", fieldType: "text", label: {en: "Test"}}) { id } }"#,
                "accounting:manage",
            ),
        ] {
            let response = schema.execute(request).await;
            assert_eq!(response.errors.len(), 1);
            let error = &response.errors[0];
            assert_eq!(
                error.extensions.as_ref().and_then(|ext| ext.get("code")),
                Some(&async_graphql::Value::from("PERMISSION_DENIED")),
            );
            assert!(error.message.contains(missing_permission), "{error:?}");
        }
    }

    #[test]
    fn resolve_entity_type_requires_explicit_identity() {
        assert!(resolve_entity_type(None).is_err());
    }

    #[test]
    fn resolve_entity_type_normalizes_input() {
        assert_eq!(
            resolve_entity_type(Some(" Product ".to_string())).expect("normalize"),
            "product"
        );
        assert_eq!(
            resolve_entity_type(Some(" Taxonomy.Category ".to_string())).expect("namespace"),
            "taxonomy.category"
        );
    }

    #[test]
    fn resolve_entity_type_rejects_invalid_format() {
        for invalid in ["product-type", "taxonomy..category", ".category"] {
            let gql = resolve_entity_type(Some(invalid.to_string()))
                .expect_err("invalid entity type should fail")
                .extend();
            assert_eq!(error_code(&gql).as_deref(), Some("BAD_USER_INPUT"));
        }
    }
}
