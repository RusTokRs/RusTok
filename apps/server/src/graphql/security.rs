use std::collections::BTreeSet;
use std::sync::Arc;

use async_graphql::extensions::{
    Extension, ExtensionContext, ExtensionFactory, NextExecute, NextPrepareRequest, NextResolve,
    ResolveInfo,
};
use async_graphql::parser::types::{ExecutableDocument, OperationType, SelectionSet};
use async_graphql::{FieldError, PathSegment, Pos, Request, Response, ServerResult, Value};
use rustok_api::Permission;

use crate::context::AuthContext;
use crate::services::rbac_request_scope::{
    RbacRequestScope, ensure_graphql_scope_binding, ensure_scope_authority,
};
use rustok_api::graphql::GraphQLError;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum SensitiveGraphqlField {
    User,
    Users,
    DashboardStats,
    RecentActivity,
    CreateUser,
    UpdateUser,
    DisableUser,
    DeleteUser,
}

impl SensitiveGraphqlField {
    fn from_root_field(operation_type: OperationType, field_name: &str) -> Option<Self> {
        match (operation_type, field_name) {
            (OperationType::Query, "user") => Some(Self::User),
            (OperationType::Query, "users") => Some(Self::Users),
            (OperationType::Query, "dashboardStats") => Some(Self::DashboardStats),
            (OperationType::Query, "recentActivity") => Some(Self::RecentActivity),
            (OperationType::Mutation, "createUser") => Some(Self::CreateUser),
            (OperationType::Mutation, "updateUser") => Some(Self::UpdateUser),
            (OperationType::Mutation, "disableUser") => Some(Self::DisableUser),
            (OperationType::Mutation, "deleteUser") => Some(Self::DeleteUser),
            _ => None,
        }
    }

    fn field_name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Users => "users",
            Self::DashboardStats => "dashboardStats",
            Self::RecentActivity => "recentActivity",
            Self::CreateUser => "createUser",
            Self::UpdateUser => "updateUser",
            Self::DisableUser => "disableUser",
            Self::DeleteUser => "deleteUser",
        }
    }

    fn permission_hint(self) -> &'static str {
        match self {
            Self::User => "users:read (or users:manage)",
            Self::Users => "users:list (or users:manage)",
            Self::DashboardStats => "analytics:read (or analytics:manage)",
            Self::RecentActivity => "users:list (or users:manage)",
            Self::CreateUser => "users:create (or users:manage)",
            Self::UpdateUser => "users:update (or users:manage)",
            Self::DisableUser | Self::DeleteUser => "users:manage",
        }
    }

    fn allows(self, permissions: &[Permission]) -> bool {
        let required_permission = match self {
            Self::User => Permission::USERS_READ,
            Self::Users => Permission::USERS_LIST,
            Self::DashboardStats => Permission::ANALYTICS_READ,
            Self::RecentActivity => Permission::USERS_LIST,
            Self::CreateUser => Permission::USERS_CREATE,
            Self::UpdateUser => Permission::USERS_UPDATE,
            Self::DisableUser | Self::DeleteUser => Permission::USERS_MANAGE,
        };

        rustok_api::has_effective_permission(permissions, &required_permission)
    }
}

#[derive(Clone, Debug)]
struct SensitiveGraphqlDocumentPolicy(Vec<SensitiveGraphqlField>);

/// Only the selected mutation retains the admitted receipt exception.
struct SelectedMutationOperation;

struct SelectedQueryOperation;

/// Set only by authenticated HTTP admission. WebSocket delivery has its own
/// authority lease and response fence.
pub(crate) struct AuthenticatedHttpQueryDelivery;

fn collect_sensitive_fields_from_selection_set(
    operation_type: OperationType,
    selection_set: &SelectionSet,
    document: &ExecutableDocument,
    fields: &mut BTreeSet<SensitiveGraphqlField>,
) {
    let _completed = super::visit_selection_fields(document, selection_set, (), |field, ()| {
        if let Some(field) =
            SensitiveGraphqlField::from_root_field(operation_type, field.name.node.as_str())
        {
            fields.insert(field);
        }
        std::ops::ControlFlow::Continue(None)
    });
}

fn sensitive_graphql_fields(
    document: &ExecutableDocument,
    operation_name: Option<&str>,
) -> Vec<SensitiveGraphqlField> {
    let mut fields = BTreeSet::new();

    for operation in super::selected_operations(document, operation_name) {
        collect_sensitive_fields_from_selection_set(
            operation.node.ty,
            &operation.node.selection_set.node,
            document,
            &mut fields,
        );
    }

    fields.into_iter().collect()
}

fn classify_sensitive_graphql_document(request: &mut Request) -> ServerResult<()> {
    let operation_name = request.operation_name.clone();
    let document = request.parsed_query()?;
    let selected = super::selected_operations(document, operation_name.as_deref());
    let selected_type = match selected.as_slice() {
        [operation] => Some(operation.node.ty),
        _ => None,
    };
    let sensitive_fields = sensitive_graphql_fields(document, operation_name.as_deref());
    match selected_type {
        Some(OperationType::Mutation) => request.data.insert(SelectedMutationOperation),
        Some(OperationType::Query) => request.data.insert(SelectedQueryOperation),
        _ => {}
    }
    if !sensitive_fields.is_empty() {
        request
            .data
            .insert(SensitiveGraphqlDocumentPolicy(sensitive_fields));
    }

    Ok(())
}

fn unauthorized_sensitive_fields(
    fields: &[SensitiveGraphqlField],
    auth: Option<&AuthContext>,
) -> Vec<SensitiveGraphqlField> {
    let Some(auth) = auth else {
        return fields.to_vec();
    };

    fields
        .iter()
        .copied()
        .filter(|field| !field.allows(&auth.permissions))
        .collect()
}

fn forbidden_sensitive_response(fields: &[SensitiveGraphqlField]) -> Response {
    let required_permissions = fields
        .iter()
        .map(|field| format!("{} -> {}", field.field_name(), field.permission_hint()))
        .collect::<Vec<_>>()
        .join(", ");
    Response::from_errors(vec![
        <FieldError as GraphQLError>::permission_denied(&format!(
            "Forbidden admin GraphQL operation. Required permissions: {required_permissions}"
        ))
        .into_server_error(Pos::default()),
    ])
}

#[derive(Default)]
pub struct GraphqlSecurityPolicy;

impl ExtensionFactory for GraphqlSecurityPolicy {
    fn create(&self) -> Arc<dyn Extension> {
        Arc::new(GraphqlSecurityPolicyExtension)
    }
}

struct GraphqlSecurityPolicyExtension;

/// Reuse the same host binding and durable static revision check at an
/// explicitly protected nested read boundary, including mutation payloads.
pub(crate) struct HostGraphqlReadAuthority;

#[async_trait::async_trait]
impl rustok_api::graphql::GraphqlReadAuthority for HostGraphqlReadAuthority {
    async fn revalidate(&self, ctx: &async_graphql::Context<'_>) -> async_graphql::Result<()> {
        revalidate_graphql_scope(
            ctx.data_opt::<AuthContext>(),
            ctx.data_opt::<RbacRequestScope>(),
            ctx.data_opt::<rustok_api::AuthPrincipalContext>(),
            ctx.data_opt::<sea_orm::DatabaseConnection>(),
        )
        .await
    }
}

async fn revalidate_graphql_scope(
    auth: Option<&AuthContext>,
    expected: Option<&RbacRequestScope>,
    principal: Option<&rustok_api::AuthPrincipalContext>,
    db: Option<&sea_orm::DatabaseConnection>,
) -> async_graphql::Result<()> {
    let unavailable = || {
        <FieldError as GraphQLError>::internal_error("Request authority is temporarily unavailable")
    };
    let auth = auth.ok_or_else(unavailable)?;
    let expected = expected.ok_or_else(unavailable)?;
    let principal = principal.map(|context| context.kind);
    ensure_graphql_scope_binding(expected, Some(auth), principal).map_err(|_| unavailable())?;
    ensure_scope_authority(db, &auth.tenant_id, &auth.user_id)
        .await
        .map_err(|_| unavailable())?;
    ensure_graphql_scope_binding(expected, Some(auth), principal).map_err(|_| unavailable())?;
    Ok(())
}

#[async_trait::async_trait]
impl Extension for GraphqlSecurityPolicyExtension {
    async fn resolve(
        &self,
        ctx: &ExtensionContext<'_>,
        info: ResolveInfo<'_>,
        next: NextResolve<'_>,
    ) -> ServerResult<Option<Value>> {
        use crate::services::rbac_request_scope::ensure_scope_not_invalidated;

        let root = info.path_node.parent.is_none();
        // Preserve the receipt of an already admitted mutation. Nested query
        // fields can start new reads, so recheck local authority without a
        // database query per scalar field.
        if root || ctx.data_opt::<SelectedMutationOperation>().is_none() {
            let auth = ctx.data_opt::<AuthContext>();
            let expected = ctx.data_opt::<RbacRequestScope>();
            let principal = ctx
                .data_opt::<rustok_api::AuthPrincipalContext>()
                .map(|context| context.kind);
            let binding_invalid = expected
                .is_some_and(|scope| ensure_graphql_scope_binding(scope, auth, principal).is_err());
            let authority_invalid = if binding_invalid {
                true
            } else if let Some(auth) = auth {
                if root {
                    ensure_scope_authority(
                        ctx.data_opt::<sea_orm::DatabaseConnection>(),
                        &auth.tenant_id,
                        &auth.user_id,
                    )
                    .await
                    .is_err()
                        || expected.is_some_and(|scope| {
                            ensure_graphql_scope_binding(scope, Some(auth), principal).is_err()
                        })
                } else {
                    ensure_scope_not_invalidated(&auth.tenant_id, &auth.user_id).is_err()
                }
            } else {
                false
            };
            if authority_invalid {
                let mut error = <FieldError as GraphQLError>::internal_error(
                    "Request authority is temporarily unavailable",
                )
                .into_server_error(Pos::default());
                error.locations.clear();
                // A GraphQL name/alias cannot be numeric. Preserve list
                // indices and every enclosing response field in the path.
                error.path = info
                    .path_node
                    .to_string_vec()
                    .into_iter()
                    .map(|segment| match segment.parse::<usize>() {
                        Ok(index) => PathSegment::Index(index),
                        Err(_) => PathSegment::Field(segment),
                    })
                    .collect();
                return Err(error);
            }
        }
        next.run(ctx, info).await
    }

    async fn prepare_request(
        &self,
        ctx: &ExtensionContext<'_>,
        request: Request,
        next: NextPrepareRequest<'_>,
    ) -> ServerResult<Request> {
        let mut request = next.run(ctx, request).await?;
        classify_sensitive_graphql_document(&mut request)?;
        Ok(request)
    }

    async fn execute(
        &self,
        ctx: &ExtensionContext<'_>,
        operation_name: Option<&str>,
        next: NextExecute<'_>,
    ) -> Response {
        if let Some(policy) = ctx.data_opt::<SensitiveGraphqlDocumentPolicy>() {
            let denied_fields = unauthorized_sensitive_fields(&policy.0, ctx.data_opt());
            if !denied_fields.is_empty() {
                tracing::warn!(
                    denied_fields = ?denied_fields
                        .iter()
                        .map(|field| field.field_name())
                        .collect::<Vec<_>>(),
                    operation_name_present = operation_name.is_some(),
                    "Rejected sensitive GraphQL document before resolver execution"
                );
                return forbidden_sensitive_response(&denied_fields);
            }
        }

        let response = next.run(ctx, operation_name).await;
        // A read started under valid authority may finish after another host
        // revokes it. Revalidate before returning any materialized data or
        // resolver headers. Never erase the receipt of a committed mutation.
        if ctx.data_opt::<AuthenticatedHttpQueryDelivery>().is_some()
            && ctx.data_opt::<SelectedQueryOperation>().is_some()
            && let Err(error) = revalidate_graphql_scope(
                ctx.data_opt::<AuthContext>(),
                ctx.data_opt::<RbacRequestScope>(),
                ctx.data_opt::<rustok_api::AuthPrincipalContext>(),
                ctx.data_opt::<sea_orm::DatabaseConnection>(),
            )
            .await
        {
            return Response::from_errors(vec![error.into_server_error(Pos::default())]);
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AuthenticatedHttpQueryDelivery, GraphqlSecurityPolicy, SensitiveGraphqlDocumentPolicy,
        SensitiveGraphqlField, classify_sensitive_graphql_document, sensitive_graphql_fields,
    };
    use crate::context::AuthContext;
    use crate::services::rbac_request_scope::{
        RbacRequestScope, invalidate_current_rbac_request_scope, with_rbac_request_scope,
    };
    use async_graphql::{
        Context, EmptySubscription, Object, PathSegment, Request, Schema, SimpleObject,
    };
    use rustok_api::Permission;
    use rustok_core::UserRole;
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use uuid::Uuid;

    struct QueryRoot;

    #[derive(SimpleObject)]
    struct UserView {
        id: i32,
    }

    #[Object]
    impl QueryRoot {
        async fn ping(&self) -> &str {
            "pong"
        }

        async fn user(&self) -> UserView {
            UserView { id: 1 }
        }

        async fn users(&self) -> Vec<i32> {
            vec![1, 2, 3]
        }

        async fn dashboard_stats(&self) -> i32 {
            42
        }

        async fn recent_activity(&self) -> Vec<i32> {
            vec![1, 2]
        }

        async fn invalidate_before_returning(&self, ctx: &Context<'_>) -> &str {
            let auth = ctx.data_unchecked::<AuthContext>();
            ctx.insert_http_header("x-test-delivery", "pending");
            invalidate_current_rbac_request_scope(&auth.tenant_id, &auth.user_id);
            "captured value"
        }

        async fn invalidate_then_read(&self, ctx: &Context<'_>) -> NestedRead {
            let auth = ctx.data_unchecked::<AuthContext>();
            invalidate_current_rbac_request_scope(&auth.tenant_id, &auth.user_id);
            NestedRead
        }
    }

    struct NestedRead;

    #[Object]
    impl NestedRead {
        async fn protected(&self, ctx: &Context<'_>) -> Option<bool> {
            ctx.data_unchecked::<Arc<AtomicUsize>>()
                .fetch_add(1, Ordering::SeqCst);
            Some(true)
        }
    }

    struct MutationRoot;

    struct ReadReceipt {
        committed: bool,
        tenant_id: Uuid,
    }

    #[Object]
    impl ReadReceipt {
        async fn committed(&self) -> bool {
            self.committed
        }

        async fn fresh_read(&self, ctx: &Context<'_>) -> async_graphql::Result<Option<bool>> {
            rustok_api::graphql::require_live_graphql_read(ctx, self.tenant_id).await?;
            ctx.data_unchecked::<Arc<AtomicUsize>>()
                .fetch_add(1, Ordering::SeqCst);
            Ok(Some(true))
        }
    }

    #[derive(SimpleObject)]
    struct MutationReceipt {
        committed: bool,
    }

    #[Object]
    impl MutationRoot {
        async fn create_user(&self) -> bool {
            true
        }

        async fn change_own_authority(&self, ctx: &Context<'_>) -> MutationReceipt {
            let auth = ctx.data_unchecked::<AuthContext>();
            invalidate_current_rbac_request_scope(&auth.tenant_id, &auth.user_id);
            MutationReceipt { committed: true }
        }

        async fn change_then_read(&self, ctx: &Context<'_>) -> ReadReceipt {
            let auth = ctx.data_unchecked::<AuthContext>();
            invalidate_current_rbac_request_scope(&auth.tenant_id, &auth.user_id);
            ReadReceipt {
                committed: true,
                tenant_id: auth.tenant_id,
            }
        }

        async fn read_without_change(&self, ctx: &Context<'_>) -> ReadReceipt {
            ReadReceipt {
                committed: true,
                tenant_id: ctx.data_unchecked::<AuthContext>().tenant_id,
            }
        }

        async fn change_other_authority(&self, ctx: &Context<'_>) -> MutationReceipt {
            let auth = ctx.data_unchecked::<AuthContext>();
            invalidate_current_rbac_request_scope(&auth.tenant_id, &Uuid::new_v4());
            MutationReceipt { committed: true }
        }

        async fn use_original_authority(&self, ctx: &Context<'_>) -> bool {
            let auth = ctx.data_unchecked::<AuthContext>();
            // Simulate an owner resolver that checks only its immutable auth data.
            if rustok_api::has_effective_permission(&auth.permissions, &Permission::USERS_MANAGE) {
                ctx.data_unchecked::<Arc<AtomicUsize>>()
                    .fetch_add(1, Ordering::SeqCst);
                true
            } else {
                false
            }
        }
    }

    fn auth_context(permissions: Vec<Permission>) -> AuthContext {
        AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            permissions,
            client_id: None,
            scopes: Vec::new(),
            grant_type: "password".to_string(),
        }
    }

    #[tokio::test]
    async fn fresh_mutation_read_requires_live_authority_but_receipt_survives() {
        use rustok_api::graphql::GraphqlReadAuthorityHandle;

        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .data(GraphqlReadAuthorityHandle(Arc::new(
                super::HostGraphqlReadAuthority,
            )))
            .finish();
        let auth = auth_context(vec![Permission::USERS_READ]);
        let tenant = rustok_api::TenantContext {
            id: auth.tenant_id,
            name: "Test".into(),
            slug: "test".into(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".into(),
            is_active: true,
        };
        let scope = RbacRequestScope::new(
            auth.tenant_id,
            auth.user_id,
            auth.permissions.clone(),
            UserRole::Admin,
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let request = |query| {
            Request::new(query)
                .data(auth.clone())
                .data(tenant.clone())
                .data(scope.clone())
                .data(calls.clone())
        };

        let allowed = with_rbac_request_scope(
            Some(scope.clone()),
            schema.execute(request(
                "mutation { readWithoutChange { committed freshRead } }",
            )),
        )
        .await;
        assert!(allowed.errors.is_empty(), "{:?}", allowed.errors);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let denied = with_rbac_request_scope(
            Some(scope.clone()),
            schema.execute(request(
                "mutation { changeThenRead { committed freshRead } }",
            )),
        )
        .await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(denied.errors.len(), 1);
        assert_eq!(
            denied.data.into_json().unwrap()["changeThenRead"],
            json!({"committed": true, "freshRead": null})
        );
    }

    #[tokio::test]
    async fn invalidated_scope_blocks_later_root_but_keeps_committed_receipt() {
        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .finish();
        let auth = auth_context(vec![Permission::USERS_MANAGE]);
        let scope = RbacRequestScope::new(
            auth.tenant_id,
            auth.user_id,
            auth.permissions.clone(),
            UserRole::Admin,
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let request = Request::new(
            "mutation { first: changeOwnAuthority { committed } ...Next } fragment Next on MutationRoot { second: useOriginalAuthority }",
        ).data(auth).data(scope.clone()).data(calls.clone()).data(AuthenticatedHttpQueryDelivery);
        let response = with_rbac_request_scope(Some(scope), schema.execute(request)).await;

        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(response.errors.len(), 1);
        assert_eq!(
            response.errors[0].path,
            vec![PathSegment::Field("second".to_string())]
        );
        let error = serde_json::to_value(&response.errors[0]).unwrap();
        assert_eq!(error["extensions"]["code"], "INTERNAL_ERROR");
        assert!(!response.errors[0].message.contains("invalidat"));
        let data = response.data.into_json().unwrap();
        assert_eq!(data["first"], json!({"committed": true}));
    }

    #[tokio::test]
    async fn unrelated_invalidation_does_not_block_later_root() {
        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .finish();
        let auth = auth_context(vec![Permission::USERS_MANAGE]);
        let scope = RbacRequestScope::new(
            auth.tenant_id,
            auth.user_id,
            auth.permissions.clone(),
            UserRole::Admin,
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let request =
            Request::new("mutation { changeOtherAuthority { committed } useOriginalAuthority }")
                .data(auth)
                .data(calls.clone());
        let response = with_rbac_request_scope(Some(scope), schema.execute(request)).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn invalidated_scope_blocks_new_query_root_but_not_unscoped_requests() {
        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .finish();
        let auth = auth_context(vec![]);
        let scope = RbacRequestScope::new(
            auth.tenant_id,
            auth.user_id,
            auth.permissions.clone(),
            UserRole::Admin,
        );
        let request = Request::new("{ ping }").data(auth.clone());
        let response = with_rbac_request_scope(Some(scope), async {
            invalidate_current_rbac_request_scope(&auth.tenant_id, &auth.user_id);
            schema.execute(request).await
        })
        .await;
        assert_eq!(response.errors.len(), 1);
        assert_eq!(
            response.errors[0].path,
            vec![PathSegment::Field("ping".to_string())]
        );
        let unscoped = schema.execute(Request::new("{ ping }").data(auth)).await;
        assert!(unscoped.errors.is_empty());
    }

    #[tokio::test]
    async fn attached_scope_requires_matching_live_task_authority() {
        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .finish();
        let auth = auth_context(vec![Permission::USERS_READ]);
        let scope = RbacRequestScope::new(
            auth.tenant_id,
            auth.user_id,
            auth.permissions.clone(),
            UserRole::Admin,
        );
        let request = || {
            Request::new("{ ping }")
                .data(auth.clone())
                .data(scope.clone())
        };
        assert_eq!(schema.execute(request()).await.errors.len(), 1);
        let wrong = RbacRequestScope::new(
            auth.tenant_id,
            auth.user_id,
            vec![Permission::USERS_MANAGE],
            UserRole::Admin,
        );
        let substituted = with_rbac_request_scope(Some(wrong), schema.execute(request())).await;
        assert_eq!(substituted.errors.len(), 1);

        let mut widened = auth.clone();
        widened.permissions.push(Permission::USERS_MANAGE);
        let widened = Request::new("{ ping }").data(widened).data(scope.clone());
        let response = with_rbac_request_scope(Some(scope.clone()), schema.execute(widened)).await;
        assert_eq!(response.errors.len(), 1);

        let missing_auth = Request::new("{ ping }").data(scope.clone());
        let response =
            with_rbac_request_scope(Some(scope.clone()), schema.execute(missing_auth)).await;
        assert_eq!(response.errors.len(), 1);

        let response =
            with_rbac_request_scope(Some(scope.clone()), schema.execute(request())).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
    }

    #[tokio::test]
    async fn authenticated_http_queries_recheck_authority_after_root_resolution() {
        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .finish();
        let auth = auth_context(vec![]);
        let scope = RbacRequestScope::new(
            auth.tenant_id,
            auth.user_id,
            auth.permissions.clone(),
            UserRole::Admin,
        );
        let request = |document: &str| {
            Request::new(document)
                .data(auth.clone())
                .data(scope.clone())
                .data(AuthenticatedHttpQueryDelivery)
        };
        let valid =
            with_rbac_request_scope(Some(scope.clone()), schema.execute(request("{ ping }"))).await;
        assert!(valid.errors.is_empty());
        assert_eq!(valid.data.into_json().unwrap(), json!({"ping": "pong"}));

        let denied = with_rbac_request_scope(
            Some(scope.clone()),
            schema.execute(
                request(
                    "query Read { invalidateBeforeReturning } mutation Unselected { createUser }",
                )
                .operation_name("Read"),
            ),
        )
        .await;
        assert_eq!(denied.data, async_graphql::Value::Null);
        assert!(denied.http_headers.get("x-test-delivery").is_none());
        assert_eq!(denied.errors.len(), 1);
        assert_eq!(
            denied.errors[0].message,
            "Request authority is temporarily unavailable"
        );
    }

    #[tokio::test]
    async fn invalidated_query_blocks_nested_read_even_with_immutable_auth_context() {
        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .finish();
        let auth = auth_context(vec![Permission::USERS_MANAGE]);
        let scope = RbacRequestScope::new(
            auth.tenant_id,
            auth.user_id,
            auth.permissions.clone(),
            UserRole::Admin,
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let request = Request::new(
            "query Read { item: invalidateThenRead { ...Fields } } fragment Fields on NestedRead { secret: protected } mutation Unselected { createUser }",
        ).operation_name("Read").data(auth).data(scope.clone()).data(calls.clone());
        let response = with_rbac_request_scope(Some(scope), schema.execute(request)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(response.errors.len(), 1);
        assert_eq!(
            response.errors[0].path,
            vec![
                PathSegment::Field("item".to_string()),
                PathSegment::Field("secret".to_string()),
            ]
        );
    }

    #[test]
    fn classifies_sensitive_fields_inside_root_fragments() {
        let mut request = Request::new(
            r#"
                query UserAdmin {
                    ...RootFields
                }

                fragment RootFields on Query {
                    user {
                        id
                    }
                }
            "#,
        );

        classify_sensitive_graphql_document(&mut request).expect("query should parse");

        let policy = request
            .data
            .get(&std::any::TypeId::of::<SensitiveGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<SensitiveGraphqlDocumentPolicy>())
            .expect("sensitive policy should be attached");

        assert_eq!(policy.0, vec![SensitiveGraphqlField::User]);
    }

    #[test]
    fn classifies_only_the_selected_operation_in_a_multi_operation_document() {
        let mut request = Request::new(
            r#"
                query PublicInfo {
                    ping
                }

                query SensitiveUsers {
                    users
                }
            "#,
        )
        .operation_name("PublicInfo");

        classify_sensitive_graphql_document(&mut request).expect("query should parse");

        assert!(
            request
                .data
                .get(&std::any::TypeId::of::<SensitiveGraphqlDocumentPolicy>())
                .is_none(),
            "an unselected sensitive operation must not affect the public operation"
        );

        let mut sensitive_request = Request::new(
            r#"
                query PublicInfo { ping }
                query SensitiveUsers { users }
            "#,
        )
        .operation_name("SensitiveUsers");
        classify_sensitive_graphql_document(&mut sensitive_request).expect("query should parse");
        let policy = sensitive_request
            .data
            .get(&std::any::TypeId::of::<SensitiveGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<SensitiveGraphqlDocumentPolicy>())
            .expect("selected sensitive policy should be attached");
        assert_eq!(policy.0, vec![SensitiveGraphqlField::Users]);
    }

    #[test]
    fn collects_only_the_selected_sensitive_operation() {
        let document = async_graphql::parser::parse_query(
            r#"
                mutation CreateAccount {
                    createUser
                }

                query ListUsers {
                    users
                }
            "#,
        )
        .expect("query should parse");

        assert_eq!(
            sensitive_graphql_fields(&document, Some("ListUsers")),
            vec![SensitiveGraphqlField::Users]
        );
        assert_eq!(
            sensitive_graphql_fields(&document, Some("CreateAccount")),
            vec![SensitiveGraphqlField::CreateUser]
        );
        assert!(sensitive_graphql_fields(&document, None).is_empty());
    }

    #[test]
    fn manage_permission_is_effective_for_user_read_and_list_fields() {
        assert!(SensitiveGraphqlField::User.allows(&[Permission::USERS_MANAGE]));
        assert!(SensitiveGraphqlField::Users.allows(&[Permission::USERS_MANAGE]));
        assert!(SensitiveGraphqlField::CreateUser.allows(&[Permission::USERS_MANAGE]));
        assert!(SensitiveGraphqlField::UpdateUser.allows(&[Permission::USERS_MANAGE]));
        assert!(SensitiveGraphqlField::DisableUser.allows(&[Permission::USERS_MANAGE]));
        assert!(SensitiveGraphqlField::DeleteUser.allows(&[Permission::USERS_MANAGE]));
    }

    #[test]
    fn cyclic_fragments_are_classified_without_unbounded_recursion() {
        let mut request = Request::new(
            r#"
                query Cyclic {
                    ...RootFields
                }

                fragment RootFields on Query {
                    ...RootFields
                    user {
                        id
                    }
                }
            "#,
        );

        classify_sensitive_graphql_document(&mut request).expect("query should parse");

        let policy = request
            .data
            .get(&std::any::TypeId::of::<SensitiveGraphqlDocumentPolicy>())
            .and_then(|value| value.downcast_ref::<SensitiveGraphqlDocumentPolicy>())
            .expect("sensitive policy should be attached");

        assert_eq!(policy.0, vec![SensitiveGraphqlField::User]);
    }

    #[test]
    fn sensitive_user_fields_map_to_auth_module_permission_surface() {
        let auth_permissions = rustok_auth::AUTH_USER_PERMISSIONS;

        for (field, required_permission) in [
            (SensitiveGraphqlField::User, Permission::USERS_READ),
            (SensitiveGraphqlField::Users, Permission::USERS_LIST),
            (SensitiveGraphqlField::CreateUser, Permission::USERS_CREATE),
            (SensitiveGraphqlField::UpdateUser, Permission::USERS_UPDATE),
            (SensitiveGraphqlField::DisableUser, Permission::USERS_MANAGE),
            (SensitiveGraphqlField::DeleteUser, Permission::USERS_MANAGE),
        ] {
            assert!(
                auth_permissions.contains(&required_permission),
                "auth module must publish {} for {:?}",
                required_permission,
                field
            );
            assert!(
                field.allows(&[required_permission]),
                "{:?} should allow {}",
                field,
                required_permission
            );
        }
    }

    #[test]
    fn reports_and_user_activity_are_classified_as_sensitive_root_fields() {
        let document =
            async_graphql::parser::parse_query("query { dashboardStats recentActivity }")
                .expect("reporting query should parse");

        assert_eq!(
            sensitive_graphql_fields(&document, None),
            vec![
                SensitiveGraphqlField::DashboardStats,
                SensitiveGraphqlField::RecentActivity,
            ]
        );
        assert!(!SensitiveGraphqlField::DashboardStats.allows(&[]));
        assert!(!SensitiveGraphqlField::RecentActivity.allows(&[]));
        assert!(SensitiveGraphqlField::DashboardStats.allows(&[Permission::ANALYTICS_READ]));
        assert!(SensitiveGraphqlField::RecentActivity.allows(&[Permission::USERS_LIST]));
    }

    #[tokio::test]
    async fn blocks_reporting_fields_before_execution_without_correct_permissions() {
        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .finish();

        for (field, hint) in [
            ("dashboardStats", "analytics:read"),
            ("recentActivity", "users:list"),
        ] {
            let query = format!("query {{ {field} }}");
            let anonymous = schema.execute(Request::new(&query)).await;
            assert_eq!(anonymous.errors.len(), 1, "anonymous {field}");
            assert!(anonymous.errors[0].message.contains(hint), "{field}");

            let wrong_role = schema
                .execute(Request::new(&query).data(auth_context(vec![Permission::MODULES_READ])))
                .await;
            assert_eq!(wrong_role.errors.len(), 1, "unauthorized {field}");
            assert!(wrong_role.errors[0].message.contains(hint), "{field}");
        }
    }

    #[test]
    fn reporting_fragments_are_classified_once_even_when_cyclic() {
        let document = async_graphql::parser::parse_query(
            "query Reporting { ...A } fragment A on QueryRoot { ...B } fragment B on QueryRoot { ...A dashboardStats recentActivity }",
        )
        .expect("reporting query should parse");

        assert_eq!(
            sensitive_graphql_fields(&document, Some("Reporting")),
            vec![
                SensitiveGraphqlField::DashboardStats,
                SensitiveGraphqlField::RecentActivity
            ],
        );
    }

    #[tokio::test]
    async fn reporting_fields_require_their_own_permissions() {
        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .finish();

        for (permission, allowed, denied, hint) in [
            (
                Permission::ANALYTICS_READ,
                "{ dashboardStats }",
                "{ recentActivity }",
                "users:list",
            ),
            (
                Permission::USERS_LIST,
                "{ recentActivity }",
                "{ dashboardStats }",
                "analytics:read",
            ),
            (
                Permission::USERS_MANAGE,
                "{ recentActivity }",
                "{ dashboardStats }",
                "analytics:read",
            ),
        ] {
            let auth = auth_context(vec![permission]);
            let response = schema
                .execute(Request::new(allowed).data(auth.clone()))
                .await;
            assert!(
                response.errors.is_empty(),
                "{allowed}: {:?}",
                response.errors
            );
            let response = schema
                .execute(Request::new(denied).data(auth.clone()))
                .await;
            assert_eq!(response.errors.len(), 1, "{denied}");
            assert!(response.errors[0].message.contains(hint));

            let response = schema
                .execute(Request::new("{ dashboardStats recentActivity }").data(auth))
                .await;
            assert_eq!(response.errors.len(), 1);
            assert!(response.errors[0].message.contains(hint));
        }

        let response = schema
            .execute(
                Request::new("query Reporting { ...Report } fragment Report on QueryRoot { stats: dashboardStats activity: recentActivity }")
                    .data(auth_context(vec![Permission::ANALYTICS_READ, Permission::USERS_LIST])),
            )
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(
            response.data.into_json().expect("reporting data"),
            json!({"stats": 42, "activity": [1, 2]})
        );
    }

    #[tokio::test]
    async fn blocks_sensitive_query_without_auth_context() {
        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .finish();

        let response = schema.execute(Request::new("query { users }")).await;

        assert_eq!(response.errors.len(), 1);
        assert!(response.errors[0].message.contains("users:list"));
    }

    #[tokio::test]
    async fn allows_sensitive_query_with_matching_permissions() {
        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .finish();

        let response = schema
            .execute(
                Request::new("query { users }").data(auth_context(vec![Permission::USERS_LIST])),
            )
            .await;

        assert!(response.errors.is_empty());
        assert_eq!(
            response
                .data
                .into_json()
                .expect("response should serialize"),
            json!({
                "users": [1, 2, 3]
            })
        );
    }

    #[tokio::test]
    async fn allows_public_operation_when_unselected_operation_is_sensitive() {
        let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .extension(GraphqlSecurityPolicy)
            .finish();

        let response = schema
            .execute(
                Request::new(
                    r#"
                        query PublicInfo {
                            ping
                        }

                        query SensitiveUsers {
                            users
                        }
                    "#,
                )
                .operation_name("PublicInfo"),
            )
            .await;

        assert!(response.errors.is_empty());
        assert_eq!(
            response
                .data
                .into_json()
                .expect("response should serialize"),
            json!({"ping": "pong"})
        );

        let denied = schema
            .execute(
                Request::new(
                    r#"
                        query PublicInfo { ping }
                        query SensitiveUsers { users }
                    "#,
                )
                .operation_name("SensitiveUsers"),
            )
            .await;
        assert_eq!(denied.errors.len(), 1);
        assert!(denied.errors[0].message.contains("users:list"));
    }
}
