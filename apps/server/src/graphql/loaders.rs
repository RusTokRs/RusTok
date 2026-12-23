use std::{any::TypeId, collections::HashMap, fmt::Display, sync::Arc};

use async_graphql::dataloader::{DataLoader, Loader};
use async_graphql::extensions::{
    Extension, ExtensionContext, ExtensionFactory, NextPrepareRequest,
};
use async_graphql::{Request, ServerResult};
use rustok_api::TenantContext;
use rustok_api::graphql::GraphQLError;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, QueryFilter,
};
use uuid::Uuid;

use rustok_tenant::{TenantError, TenantService, entities::tenant as tenants};

use crate::services::rbac_service::RbacService;

/// Install a fresh, uncached role loader on each GraphQL operation. Scope is
/// fixed by the resolved tenant, never by a user-supplied key. A resolver must
/// still admit and revalidate the caller around each role read.
pub(super) struct PrimaryUserRoleBatching;

impl ExtensionFactory for PrimaryUserRoleBatching {
    fn create(&self) -> Arc<dyn Extension> {
        Arc::new(Self)
    }
}

#[async_trait::async_trait]
impl Extension for PrimaryUserRoleBatching {
    async fn prepare_request(
        &self,
        ctx: &ExtensionContext<'_>,
        request: Request,
        next: NextPrepareRequest<'_>,
    ) -> ServerResult<Request> {
        let mut request = next.run(ctx, request).await?;
        let request_tenant = request
            .data
            .get(&TypeId::of::<TenantContext>())
            .and_then(|value| value.downcast_ref::<TenantContext>())
            .or_else(|| ctx.data_opt::<TenantContext>());
        let request_db = request
            .data
            .get(&TypeId::of::<DatabaseConnection>())
            .and_then(|value| value.downcast_ref::<DatabaseConnection>())
            .or_else(|| ctx.data_opt::<DatabaseConnection>());
        if let (Some(tenant), Some(db)) = (request_tenant, request_db) {
            let loader = PrimaryUserRoleLoader {
                tenant_id: tenant.id,
                db: db.clone(),
            };
            request.data.insert(
                DataLoader::new(loader, tokio::spawn)
                    .max_batch_size(rustok_rbac::MAX_ROLE_PROJECTION_USERS),
            );
        }
        Ok(request)
    }
}

pub(super) struct PrimaryUserRoleLoader {
    tenant_id: Uuid,
    db: DatabaseConnection,
}

impl PrimaryUserRoleLoader {
    pub(super) fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }
}

impl Loader<Uuid> for PrimaryUserRoleLoader {
    type Value = String;
    type Error = async_graphql::Error;

    async fn load(&self, keys: &[Uuid]) -> Result<HashMap<Uuid, Self::Value>, Self::Error> {
        let mut roles = HashMap::with_capacity(keys.len());
        // The DataLoader size is a dispatch threshold, not a hard upper bound.
        for batch in keys.chunks(rustok_rbac::MAX_ROLE_PROJECTION_USERS) {
            let resolved = RbacService::get_user_role_slugs(&self.db, self.tenant_id, batch)
                .await
                .map_err(|_| primary_user_role_loader_error(batch.len()))?;
            roles.extend(resolved);
        }
        Ok(roles)
    }
}

fn primary_user_role_loader_error(batch_size: usize) -> async_graphql::Error {
    tracing::error!(
        error_code = "graphql_primary_user_role_batch_failed",
        batch_size,
        "GraphQL primary user role lookup failed"
    );
    <async_graphql::Error as GraphQLError>::internal_error("Unable to resolve user role")
}

/// Loader for Tenant names.
#[derive(Clone)]
pub struct TenantNameLoader {
    db: DatabaseConnection,
}

impl TenantNameLoader {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

impl Loader<Uuid> for TenantNameLoader {
    type Value = String;
    type Error = async_graphql::Error;

    fn load(
        &self,
        keys: &[Uuid],
    ) -> impl std::future::Future<Output = Result<HashMap<Uuid, Self::Value>, Self::Error>> + Send
    {
        let db = self.db.clone();
        let key_count = keys.len();
        let keys = keys.to_vec();

        async move {
            if db.get_database_backend() == DbBackend::Sqlite {
                // SQLite can retain legacy TEXT UUIDs alongside newer BLOB
                // identifiers. A raw IN query binds UUIDs as BLOB and silently
                // misses the text-backed tenant. Use the canonical owner
                // lookup, which accepts both and refuses ambiguous identity.
                let service = TenantService::new(db);
                let mut names = HashMap::with_capacity(key_count);
                for key in keys {
                    match service.get_tenant(key).await {
                        Ok(tenant) => {
                            names.insert(tenant.id, tenant.name);
                        }
                        Err(TenantError::NotFound) => {}
                        Err(error) => return Err(tenant_name_loader_error(error, key_count)),
                    }
                }
                return Ok(names);
            }
            let tenants = tenants::Entity::find()
                .filter(tenants::Column::Id.is_in(keys))
                .all(&db)
                .await
                .map_err(|error| tenant_name_loader_error(error, key_count))?;

            Ok(tenants
                .into_iter()
                .map(|tenant| (tenant.id, tenant.name))
                .collect())
        }
    }
}

fn tenant_name_loader_error(_error: impl Display, key_count: usize) -> async_graphql::Error {
    tracing::error!(
        error_code = "graphql_tenant_name_loader_failed",
        key_count,
        "Tenant name GraphQL loader database lookup failed"
    );
    async_graphql::Error::new("Tenant name lookup failed")
}

#[cfg(test)]
mod tests {
    use super::{PrimaryUserRoleBatching, PrimaryUserRoleLoader, tenant_name_loader_error};
    use async_graphql::{Context, EmptyMutation, EmptySubscription, Object, Request, Schema};
    use rustok_api::graphql::{GraphQLError, GraphqlReadAuthority, GraphqlReadAuthorityHandle};
    use rustok_api::{AuthContext, TenantContext};
    use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use uuid::Uuid;

    use crate::graphql::types::User;
    use crate::models::users;

    struct ProjectionQuery;

    #[Object]
    impl ProjectionQuery {
        async fn projected_users(&self, ctx: &Context<'_>) -> Vec<User> {
            ctx.data_unchecked::<Vec<(Uuid, Uuid)>>()
                .iter()
                .map(|&(id, tenant_id)| {
                    User::from(&users::Model::default_service_user(id, tenant_id))
                })
                .collect()
        }
    }

    struct ReadAuthority {
        calls: AtomicUsize,
        deny_after: usize,
    }

    #[async_trait::async_trait]
    impl GraphqlReadAuthority for ReadAuthority {
        async fn revalidate(&self, _: &Context<'_>) -> async_graphql::Result<()> {
            if self.calls.fetch_add(1, Ordering::SeqCst) >= self.deny_after {
                return Err(<async_graphql::Error as GraphQLError>::permission_denied(
                    "Request authority changed",
                ));
            }
            Ok(())
        }
    }

    async fn role_fixture() -> (DatabaseConnection, TenantContext, Uuid, Uuid) {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE users (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL);
             CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, slug TEXT NOT NULL);
             CREATE TABLE user_roles (user_id BLOB NOT NULL, role_id BLOB NOT NULL);",
        )
        .await
        .unwrap();
        let tenant_id = Uuid::new_v4();
        let editor = Uuid::new_v4();
        let manager = Uuid::new_v4();
        for (id, slug) in [(editor, "tenant-editor"), (manager, "manager")] {
            let role = Uuid::new_v4();
            for (sql, values) in [
                (
                    "INSERT INTO users VALUES (?1, ?2)",
                    vec![id.into(), tenant_id.into()],
                ),
                (
                    "INSERT INTO roles VALUES (?1, ?2, ?3)",
                    vec![role.into(), tenant_id.into(), slug.into()],
                ),
                (
                    "INSERT INTO user_roles VALUES (?1, ?2)",
                    vec![id.into(), role.into()],
                ),
            ] {
                db.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    sql,
                    values,
                ))
                .await
                .unwrap();
            }
        }
        let tenant = TenantContext {
            id: tenant_id,
            name: "Test".into(),
            slug: "test".into(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".into(),
            is_active: true,
        };
        (db, tenant, editor, manager)
    }

    #[tokio::test]
    async fn user_role_batch_keeps_tenant_and_live_checks_before_and_after() {
        let (db, tenant, editor, manager) = role_fixture().await;
        let schema = Schema::build(ProjectionQuery, EmptyMutation, EmptySubscription)
            .extension(PrimaryUserRoleBatching)
            .finish();
        let auth = AuthContext {
            user_id: manager,
            session_id: Uuid::new_v4(),
            tenant_id: tenant.id,
            permissions: vec![rustok_api::Permission::USERS_LIST],
            client_id: None,
            scopes: Vec::new(),
            grant_type: "password".into(),
        };
        let request = |users: Vec<(Uuid, Uuid)>, authority: Arc<ReadAuthority>| {
            Request::new("{ projectedUsers { role } }")
                .data(db.clone())
                .data(tenant.clone())
                .data(auth.clone())
                .data(users)
                .data(GraphqlReadAuthorityHandle(authority))
        };
        let allowed = Arc::new(ReadAuthority {
            calls: AtomicUsize::new(0),
            deny_after: 4,
        });
        let response = schema
            .execute(request(
                vec![(editor, tenant.id), (manager, tenant.id)],
                allowed.clone(),
            ))
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(allowed.calls.load(Ordering::SeqCst), 4);
        assert_eq!(
            response.data.into_json().unwrap(),
            serde_json::json!({
                "projectedUsers": [{"role": "tenant-editor"}, {"role": "manager"}]
            })
        );

        let changed = Arc::new(ReadAuthority {
            calls: AtomicUsize::new(0),
            deny_after: 1,
        });
        let response = schema
            .execute(request(vec![(editor, tenant.id)], changed.clone()))
            .await;
        assert_eq!(changed.calls.load(Ordering::SeqCst), 2);
        assert_eq!(response.errors.len(), 1);
        assert_eq!(response.errors[0].message, "Request authority changed");

        let rejected = Arc::new(ReadAuthority {
            calls: AtomicUsize::new(0),
            deny_after: 0,
        });
        let response = schema
            .execute(request(vec![(editor, Uuid::new_v4())], rejected.clone()))
            .await;
        assert_eq!(rejected.calls.load(Ordering::SeqCst), 0);
        assert_eq!(response.errors.len(), 1);
        assert_eq!(
            response.errors[0].message,
            "Read must use the authenticated tenant"
        );
    }

    #[tokio::test]
    async fn user_role_loader_chunks_oversize_dispatch_and_never_caches_labels() {
        let (db, tenant, editor, manager) = role_fixture().await;
        let loader = async_graphql::dataloader::DataLoader::new(
            PrimaryUserRoleLoader {
                tenant_id: tenant.id,
                db: db.clone(),
            },
            tokio::spawn,
        );
        let mut keys = vec![editor, manager];
        keys.extend((0..rustok_rbac::MAX_ROLE_PROJECTION_USERS).map(|_| Uuid::new_v4()));
        let roles = loader.load_many(keys).await.unwrap();
        assert_eq!(roles.len(), 2);
        assert_eq!(roles[&editor], "tenant-editor");
        assert_eq!(roles[&manager], "manager");

        db.execute_unprepared(
            "UPDATE roles SET slug = 'warehouse-editor' WHERE slug = 'tenant-editor'",
        )
        .await
        .unwrap();
        assert_eq!(
            loader.load_one(editor).await.unwrap().as_deref(),
            Some("warehouse-editor")
        );
    }

    #[tokio::test]
    async fn tenant_name_loader_resolves_legacy_text_and_blob_sqlite_tenants() {
        use async_graphql::dataloader::Loader;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (
                id BLOB PRIMARY KEY NOT NULL, name TEXT NOT NULL, slug TEXT NOT NULL UNIQUE,
                domain TEXT, settings TEXT NOT NULL DEFAULT '{}', default_locale TEXT NOT NULL DEFAULT 'en',
                is_active INTEGER NOT NULL DEFAULT 1, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            INSERT INTO tenants (id, name, slug) VALUES
                ('00000000-0000-0000-0000-000000000001', 'Legacy tenant', 'legacy'),
                (x'00000000000000000000000000000002', 'New tenant', 'new')",
        ).await.unwrap();
        let legacy = Uuid::from_u128(1);
        let new = Uuid::from_u128(2);
        let missing = Uuid::from_u128(3);
        let names = super::TenantNameLoader::new(db)
            .load(&[legacy, new, missing])
            .await
            .unwrap();
        assert_eq!(
            names.get(&legacy).map(String::as_str),
            Some("Legacy tenant")
        );
        assert_eq!(names.get(&new).map(String::as_str), Some("New tenant"));
        assert!(!names.contains_key(&missing));
    }

    #[test]
    fn tenant_name_loader_error_redacts_backend_diagnostics() {
        let error = tenant_name_loader_error(
            "database password=secret table=tenants query=SELECT * FROM tenants",
            3,
        );

        assert_eq!(error.message, "Tenant name lookup failed");
        assert!(
            !error
                .message
                .contains("database password=secret table=tenants")
        );
    }
}
