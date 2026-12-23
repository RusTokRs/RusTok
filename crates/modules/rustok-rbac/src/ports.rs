use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, PortErrorKind};
pub use rustok_rbac_ports::{
    RbacPermissionCheckMode, RbacPermissionCheckRequest, RbacPermissionCheckResponse,
    RbacPermissionDecisionPort,
};
use std::fmt::Display;
use std::time::Duration;
use uuid::Uuid;

use crate::PermissionResolver;

/// Owner-managed permission-decision provider backed by the authoritative
/// tenant relation resolver and the host's admitted effective permission ceiling.
/// Consumers never receive RBAC entities or stores. The host must supply a
/// currently authenticated actor and claims narrowed by credential and module policy.
pub struct RbacPermissionDecisionProvider<R> {
    resolver: R,
}

impl<R> RbacPermissionDecisionProvider<R> {
    pub fn new(resolver: R) -> Self {
        Self { resolver }
    }
}

#[async_trait]
impl<R> RbacPermissionDecisionPort for RbacPermissionDecisionProvider<R>
where
    R: PermissionResolver + Send + Sync,
    R::Error: Display + Send + Sync,
{
    async fn check_permissions(
        &self,
        context: PortContext,
        request: RbacPermissionCheckRequest,
    ) -> Result<RbacPermissionCheckResponse, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        validate_permission_request(&request)?;
        let tenant_id = parse_tenant_id(&context)?;
        let user_id = parse_user_actor(&context)?;
        tracing::debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            mode = ?request.mode,
            permissions_count = request.permissions.len(),
            "Checking permissions via RbacPermissionDecisionPort"
        );
        // A supplied deadline is a budget, not merely a required field.
        // Cap even extreme caller-supplied budgets to keep failures bounded.
        let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default().min(30_000));
        let started = tokio::time::Instant::now();
        let resolution = tokio::time::timeout(
            budget,
            self.resolver.resolve_permissions(&tenant_id, &user_id),
        )
        .await
        .map_err(|_| permission_decision_timeout())?
        .map_err(|error| {
            tracing::warn!(%error, "RBAC permission resolution failed");
            PortError::unavailable(
                "rbac.permission_resolution",
                "Current permissions are unavailable",
            )
        })?;
        // Relation grants alone cannot authorize a restricted OAuth credential,
        // or a permission made dormant by the host. Both sets must cover the
        // same requested permission; do not take the union or reconstruct roles.
        let admitted_permissions = context
            .claims
            .iter()
            .filter_map(|claim| claim.parse::<rustok_api::Permission>().ok())
            .collect::<Vec<_>>();
        let matched_permissions = request
            .permissions
            .iter()
            .filter(|permission| {
                // Unparsable permission strings are never matched: resolved
                // permissions are canonical typed values, so a literal string
                // fallback could only ever compare against canonical display
                // forms and would falsely suggest non-canonical permissions
                // are grantable. Fail closed instead.
                permission
                    .parse::<rustok_api::Permission>()
                    .is_ok_and(|parsed| {
                        crate::has_effective_permission_in_set(&resolution.permissions, &parsed)
                            && crate::has_effective_permission_in_set(
                                &admitted_permissions,
                                &parsed,
                            )
                    })
            })
            .cloned()
            .collect::<Vec<_>>();
        let missing_permissions = request
            .permissions
            .iter()
            .filter(|permission| {
                !matched_permissions
                    .iter()
                    .any(|matched| matched == *permission)
            })
            .cloned()
            .collect::<Vec<_>>();
        let allowed = match request.mode {
            RbacPermissionCheckMode::Any => !matched_permissions.is_empty(),
            RbacPermissionCheckMode::All => missing_permissions.is_empty(),
        };

        if started.elapsed() >= budget {
            return Err(permission_decision_timeout());
        }
        Ok(RbacPermissionCheckResponse {
            allowed,
            matched_permissions,
            missing_permissions,
            reason: (!allowed).then_some("permission_denied".to_string()),
        })
    }
}

fn permission_decision_timeout() -> PortError {
    PortError::timeout(
        "rbac.permission_decision_timeout",
        "Permission decision timed out",
    )
}

/// Embedded uncached owner reader for current grants and optional role scope.
pub struct DatabasePersistedUserAuthorityReader(sea_orm::DatabaseConnection);

impl DatabasePersistedUserAuthorityReader {
    pub fn shared(
        db: sea_orm::DatabaseConnection,
    ) -> rustok_api::tenant_rbac::SharedPersistedUserAuthorityReader {
        rustok_api::tenant_rbac::SharedPersistedUserAuthorityReader(std::sync::Arc::new(Self(db)))
    }
}

#[async_trait]
impl rustok_api::tenant_rbac::PersistedUserAuthorityReader
    for DatabasePersistedUserAuthorityReader
{
    async fn read(
        &self,
        tenant_id: Uuid,
        user_id: Uuid,
        include_role: bool,
    ) -> Result<rustok_api::tenant_rbac::PersistedUserAuthority, PortError> {
        use rustok_api::tenant_rbac::PersistedUserAuthority;
        use sea_orm::{
            AccessMode, ConnectionTrait, DatabaseBackend, IsolationLevel, Statement,
            TransactionTrait,
        };

        if tenant_id.is_nil() || user_id.is_nil() {
            return Err(PortError::validation(
                "rbac.invalid_authority_scope",
                "A valid tenant and user are required",
            ));
        }
        let grants_unavailable = |_| {
            PortError::unavailable(
                "rbac.persisted_grants_unavailable",
                "Current grants are unavailable",
            )
        };
        let txn = if self.0.get_database_backend() == DatabaseBackend::Postgres {
            self.0
                .begin_with_config(
                    Some(IsolationLevel::RepeatableRead),
                    Some(AccessMode::ReadOnly),
                )
                .await
        } else {
            self.0.begin().await
        }
        .map_err(grants_unavailable)?;
        // A relation grant can remain persisted for a disabled account. The
        // background decision port must not turn such a grant into current
        // authority. Observe the account, tenant and grants in one snapshot.
        let sql = match txn.get_database_backend() {
            DatabaseBackend::Postgres => {
                "SELECT 1 FROM users u JOIN tenants t ON t.id = u.tenant_id WHERE u.tenant_id = $1 AND u.id = $2 AND u.status = 'active' AND t.is_active = TRUE"
            }
            DatabaseBackend::Sqlite => {
                "SELECT 1 FROM users u JOIN tenants t ON t.id = u.tenant_id WHERE u.tenant_id = ? AND u.id = ? AND u.status = 'active' AND t.is_active = TRUE"
            }
            _ => {
                return Err(PortError::unavailable(
                    "rbac.persisted_grants_unavailable",
                    "Current grants are unavailable",
                ));
            }
        };
        let active = txn
            .query_one_raw(Statement::from_sql_and_values(
                txn.get_database_backend(),
                sql,
                [tenant_id.into(), user_id.into()],
            ))
            .await
            .map_err(grants_unavailable)?
            .is_some();
        if !active {
            txn.rollback().await.map_err(grants_unavailable)?;
            return Err(PortError::forbidden(
                "rbac.persisted_subject_inactive",
                "Current active user and tenant are required",
            ));
        }
        let permissions = crate::resolve_persisted_permissions_on(&txn, &tenant_id, &user_id)
            .await
            .map_err(grants_unavailable)?;
        let role_slug = if include_role {
            Some(
                crate::resolve_persisted_role_slug_on(&txn, tenant_id, user_id)
                    .await
                    .map_err(|_| {
                        PortError::unavailable(
                            "rbac.persisted_role_unavailable",
                            "Current role is unavailable",
                        )
                    })?,
            )
        } else {
            None
        };
        txn.commit().await.map_err(grants_unavailable)?;
        Ok(PersistedUserAuthority {
            permissions,
            role_slug,
        })
    }
}

fn parse_tenant_id(context: &PortContext) -> Result<Uuid, PortError> {
    let id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
        PortError::validation(
            "rbac.invalid_tenant_id",
            "RBAC permission decision context must carry a UUID tenant_id",
        )
    })?;
    if id.is_nil() {
        return Err(PortError::validation(
            "rbac.nil_tenant_id",
            "RBAC permission decision context must carry a non-nil UUID tenant_id",
        ));
    }
    Ok(id)
}

fn parse_user_actor(context: &PortContext) -> Result<Uuid, PortError> {
    if context.actor.kind != PortActorKind::User {
        return Err(PortError::new(
            PortErrorKind::Forbidden,
            "rbac.user_actor_required",
            "RBAC permission decisions require an authenticated user actor",
            false,
        ));
    }

    let id = Uuid::parse_str(&context.actor.id).map_err(|_| {
        PortError::validation(
            "rbac.invalid_actor_id",
            "RBAC permission decision context must carry a UUID user actor",
        )
    })?;
    if id.is_nil() {
        return Err(PortError::validation(
            "rbac.nil_actor_id",
            "RBAC permission decision context must carry a non-nil UUID user actor",
        ));
    }
    Ok(id)
}

fn validate_permission_request(request: &RbacPermissionCheckRequest) -> Result<(), PortError> {
    if request.permissions.is_empty() {
        return Err(PortError::validation(
            "rbac.permissions_empty",
            "permission decision port requires at least one permission",
        ));
    }
    if request.permissions.len() > 100 {
        return Err(PortError::validation(
            "rbac.permissions_limit_exceeded",
            "permission decision port accepts at most 100 permissions per request",
        ));
    }
    if request.permissions.iter().any(|permission| {
        permission.len() > crate::MAX_STATIC_PERMISSION_NAME_BYTES || permission.trim().is_empty()
    }) {
        return Err(PortError::new(
            PortErrorKind::Validation,
            "rbac.permission_invalid",
            "permission decision port requires bounded, non-empty permission names",
            false,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PermissionResolution;
    use rustok_api::{Permission, PortActor, PortContext};

    #[tokio::test]
    async fn persisted_authority_refuses_inactive_subjects_without_erasing_relation_grants() {
        use rustok_api::tenant_rbac::PersistedUserAuthorityReader;
        use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id UUID PRIMARY KEY, is_active BOOLEAN NOT NULL);
             CREATE TABLE users (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, status TEXT NOT NULL);
             CREATE TABLE roles (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, slug TEXT NOT NULL);
             CREATE TABLE user_roles (user_id UUID NOT NULL, role_id UUID NOT NULL);
             CREATE TABLE permissions (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, resource TEXT NOT NULL, action TEXT NOT NULL);
             CREATE TABLE role_permissions (role_id UUID NOT NULL, permission_id UUID NOT NULL);",
        ).await.unwrap();
        let tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        let role = Uuid::new_v4();
        let permission = Uuid::new_v4();
        for (sql, values) in [
            ("INSERT INTO tenants VALUES (?, TRUE)", vec![tenant.into()]),
            (
                "INSERT INTO users VALUES (?, ?, 'active')",
                vec![user.into(), tenant.into()],
            ),
            (
                "INSERT INTO roles VALUES (?, ?, 'manager')",
                vec![role.into(), tenant.into()],
            ),
            (
                "INSERT INTO user_roles VALUES (?, ?)",
                vec![user.into(), role.into()],
            ),
            (
                "INSERT INTO permissions VALUES (?, ?, 'users', 'read')",
                vec![permission.into(), tenant.into()],
            ),
            (
                "INSERT INTO role_permissions VALUES (?, ?)",
                vec![role.into(), permission.into()],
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
        let reader = DatabasePersistedUserAuthorityReader(db.clone());
        for include_role in [false, true] {
            let result = reader.read(tenant, user, include_role).await.unwrap();
            assert_eq!(result.permissions, vec![Permission::USERS_READ]);
            assert_eq!(
                result.role_slug.as_deref(),
                include_role.then_some("manager")
            );
            assert_eq!(
                reader
                    .read(Uuid::new_v4(), user, include_role)
                    .await
                    .unwrap_err()
                    .kind,
                PortErrorKind::Forbidden
            );
        }
        for (index, (sql, values)) in [
            (
                "UPDATE users SET status = 'inactive' WHERE id = ?",
                vec![user.into()],
            ),
            (
                "UPDATE users SET status = 'banned' WHERE id = ?",
                vec![user.into()],
            ),
            (
                "UPDATE users SET status = 'active' WHERE id = ?",
                vec![user.into()],
            ),
            (
                "UPDATE tenants SET is_active = FALSE WHERE id = ?",
                vec![tenant.into()],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                sql,
                values,
            ))
            .await
            .unwrap();
            if index == 2 {
                continue;
            }
            for include_role in [false, true] {
                assert_eq!(
                    reader
                        .read(tenant, user, include_role)
                        .await
                        .unwrap_err()
                        .code,
                    "rbac.persisted_subject_inactive"
                );
                // Administrative grant inspection intentionally remains a pure relation read.
                assert_eq!(
                    crate::resolve_persisted_permissions_on(&db, &tenant, &user)
                        .await
                        .unwrap(),
                    vec![Permission::USERS_READ]
                );
            }
        }
    }

    struct MockResolver {
        permissions: Vec<Permission>,
    }

    #[async_trait]
    impl PermissionResolver for MockResolver {
        type Error = String;

        async fn resolve_permissions(
            &self,
            _tenant_id: &Uuid,
            _user_id: &Uuid,
        ) -> Result<PermissionResolution, Self::Error> {
            Ok(PermissionResolution {
                permissions: self.permissions.clone(),
                cache_hit: false,
            })
        }
    }

    #[tokio::test]
    async fn decision_port_respects_manage_wildcard() {
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let provider = RbacPermissionDecisionProvider::new(MockResolver {
            permissions: vec![Permission::USERS_MANAGE],
        });

        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::user(user_id.to_string()),
            "en",
            "corr-decision-manage",
        )
        .with_claim("users:manage")
        .with_deadline(std::time::Duration::from_secs(5));

        let response = provider
            .check_permissions(
                context,
                RbacPermissionCheckRequest {
                    permissions: vec!["users:read".to_string(), "users:delete".to_string()],
                    mode: RbacPermissionCheckMode::All,
                },
            )
            .await
            .expect("check_permissions should succeed");

        assert!(response.allowed);
        assert_eq!(response.matched_permissions.len(), 2);
        assert!(response.missing_permissions.is_empty());
    }

    #[tokio::test]
    async fn decision_port_denies_missing_permission() {
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let provider = RbacPermissionDecisionProvider::new(MockResolver {
            permissions: vec![Permission::USERS_READ],
        });

        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::user(user_id.to_string()),
            "en",
            "corr-decision-denies",
        )
        .with_claim("users:manage")
        .with_deadline(std::time::Duration::from_secs(5));

        let response = provider
            .check_permissions(
                context,
                RbacPermissionCheckRequest {
                    permissions: vec!["users:read".to_string(), "users:delete".to_string()],
                    mode: RbacPermissionCheckMode::All,
                },
            )
            .await
            .expect("check_permissions should succeed");

        assert!(!response.allowed);
        assert_eq!(response.matched_permissions, vec!["users:read".to_string()]);
        assert_eq!(
            response.missing_permissions,
            vec!["users:delete".to_string()]
        );
    }

    #[tokio::test]
    async fn decision_port_never_matches_unparsable_permissions() {
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let provider = RbacPermissionDecisionProvider::new(MockResolver {
            permissions: vec![Permission::USERS_READ],
        });

        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::user(user_id.to_string()),
            "en",
            "corr-decision-unparsable",
        )
        .with_claim("users:manage")
        .with_deadline(std::time::Duration::from_secs(5));

        let response = provider
            .check_permissions(
                context,
                RbacPermissionCheckRequest {
                    permissions: vec!["Users:Read".to_string(), "users:read".to_string()],
                    mode: RbacPermissionCheckMode::All,
                },
            )
            .await
            .expect("check_permissions should succeed");

        assert!(!response.allowed);
        assert_eq!(response.matched_permissions, vec!["users:read".to_string()]);
        assert_eq!(response.missing_permissions, vec!["Users:Read".to_string()]);
    }

    #[tokio::test]
    async fn decision_port_intersects_live_grants_and_admitted_claims() {
        let context = || {
            PortContext::new(
                Uuid::new_v4().to_string(),
                PortActor::user(Uuid::new_v4().to_string()),
                "en",
                "corr-ceiling",
            )
            .with_deadline(Duration::from_secs(5))
        };
        let provider = RbacPermissionDecisionProvider::new(MockResolver {
            permissions: vec![Permission::USERS_MANAGE, Permission::PRODUCTS_READ],
        });
        let request = |mode| RbacPermissionCheckRequest {
            permissions: vec![
                "users:read".into(),
                "users:delete".into(),
                "products:read".into(),
            ],
            mode,
        };
        let empty = provider
            .check_permissions(context(), request(RbacPermissionCheckMode::Any))
            .await
            .unwrap();
        assert!(!empty.allowed);
        let narrowed = context()
            .with_claim("users:read")
            .with_claim("orders:manage");
        let all = provider
            .check_permissions(narrowed.clone(), request(RbacPermissionCheckMode::All))
            .await
            .unwrap();
        assert!(!all.allowed);
        assert_eq!(all.matched_permissions, vec!["users:read"]);
        let any = provider
            .check_permissions(narrowed, request(RbacPermissionCheckMode::Any))
            .await
            .unwrap();
        assert!(any.allowed);
        assert_eq!(any.matched_permissions, vec!["users:read"]);
        // The credential claims a broader permission than the current graph.
        let provider = RbacPermissionDecisionProvider::new(MockResolver {
            permissions: vec![Permission::USERS_READ],
        });
        let response = provider
            .check_permissions(
                context().with_claim("users:manage"),
                request(RbacPermissionCheckMode::All),
            )
            .await
            .unwrap();
        assert!(!response.allowed);
        assert_eq!(response.matched_permissions, vec!["users:read"]);
    }

    #[tokio::test]
    async fn decision_port_times_out_a_pending_resolver() {
        struct PendingResolver;
        #[async_trait]
        impl PermissionResolver for PendingResolver {
            type Error = String;
            async fn resolve_permissions(
                &self,
                _: &Uuid,
                _: &Uuid,
            ) -> Result<PermissionResolution, Self::Error> {
                std::future::pending().await
            }
        }
        let error = RbacPermissionDecisionProvider::new(PendingResolver)
            .check_permissions(
                PortContext::new(
                    Uuid::new_v4().to_string(),
                    PortActor::user(Uuid::new_v4().to_string()),
                    "en",
                    "corr-timeout",
                )
                .with_claim("users:read")
                .with_deadline(Duration::from_millis(1)),
                RbacPermissionCheckRequest {
                    permissions: vec!["users:read".into()],
                    mode: RbacPermissionCheckMode::All,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Timeout);
        assert_eq!(error.code, "rbac.permission_decision_timeout");
        assert!(error.retryable);
    }

    #[tokio::test]
    async fn decision_port_rejects_nil_tenant_and_actor() {
        let provider = RbacPermissionDecisionProvider::new(MockResolver {
            permissions: vec![Permission::USERS_READ],
        });

        let nil_tenant_context = PortContext::new(
            Uuid::nil().to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "corr-nil-tenant",
        )
        .with_deadline(std::time::Duration::from_secs(5));
        let err = provider
            .check_permissions(
                nil_tenant_context,
                RbacPermissionCheckRequest {
                    permissions: vec!["users:read".to_string()],
                    mode: RbacPermissionCheckMode::All,
                },
            )
            .await
            .expect_err("should reject nil tenant");
        assert_eq!(err.code, "rbac.nil_tenant_id");

        let nil_actor_context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user(Uuid::nil().to_string()),
            "en",
            "corr-nil-actor",
        )
        .with_deadline(std::time::Duration::from_secs(5));
        let err = provider
            .check_permissions(
                nil_actor_context,
                RbacPermissionCheckRequest {
                    permissions: vec!["users:read".to_string()],
                    mode: RbacPermissionCheckMode::All,
                },
            )
            .await
            .expect_err("should reject nil actor");
        assert_eq!(err.code, "rbac.nil_actor_id");
    }

    #[tokio::test]
    async fn decision_port_rejects_oversized_permissions() {
        let provider = RbacPermissionDecisionProvider::new(MockResolver {
            permissions: vec![Permission::USERS_READ],
        });
        let context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "corr-oversized",
        )
        .with_deadline(std::time::Duration::from_secs(5));
        let oversized = (0..101).map(|i| format!("perm:{i}")).collect();
        let err = provider
            .check_permissions(
                context,
                RbacPermissionCheckRequest {
                    permissions: oversized,
                    mode: RbacPermissionCheckMode::All,
                },
            )
            .await
            .expect_err("should reject >100 permissions");
        assert_eq!(err.code, "rbac.permissions_limit_exceeded");
    }

    #[tokio::test]
    async fn decision_port_rejects_oversized_permission_names_and_masks_resolver_diagnostics() {
        struct BrokenResolver;
        #[async_trait]
        impl PermissionResolver for BrokenResolver {
            type Error = String;
            async fn resolve_permissions(
                &self,
                _: &Uuid,
                _: &Uuid,
            ) -> Result<PermissionResolution, Self::Error> {
                Err("private database diagnostic".into())
            }
        }
        let provider = RbacPermissionDecisionProvider::new(BrokenResolver);
        let context = || {
            PortContext::new(
                Uuid::new_v4().to_string(),
                PortActor::user(Uuid::new_v4().to_string()),
                "en",
                "corr-bounded",
            )
            .with_deadline(std::time::Duration::from_secs(5))
        };
        let error = provider
            .check_permissions(
                context(),
                RbacPermissionCheckRequest {
                    permissions: vec!["x".repeat(crate::MAX_STATIC_PERMISSION_NAME_BYTES + 1)],
                    mode: RbacPermissionCheckMode::All,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "rbac.permission_invalid");
        let error = provider
            .check_permissions(
                context(),
                RbacPermissionCheckRequest {
                    permissions: vec!["users:read".into()],
                    mode: RbacPermissionCheckMode::All,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "rbac.permission_resolution");
        assert_eq!(
            error.message,
            "the requested capability is temporarily unavailable"
        );
    }
}
