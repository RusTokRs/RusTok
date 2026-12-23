//! Authenticated control-plane mutation for exact native grants.
use std::sync::Arc;

use async_graphql::{Context, FieldError, InputObject, Result, SimpleObject};
use rustok_api::{
    AuthContext, AuthPrincipalContext, Permission, TenantContext, graphql::GraphQLError,
    has_effective_permission,
};
use rustok_core::ModuleRuntimeExtensions;
use rustok_rbac_ports::{NativePermissionKey, embedded::NativePermissionDeclarations};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, TransactionTrait,
};
use uuid::Uuid;

use super::{
    RbacGraphqlRoleWriterHandle, RbacMutationAuthorityHandle,
    control_plane::{prepare_statement, require_direct_control_plane_user},
    mutation::map_role_write_error,
};

#[derive(InputObject)]
pub struct SetNativeRolePermissionInput {
    pub request_id: Uuid,
    pub role_id: Uuid,
    pub permission_key: String,
    pub granted: bool,
}

#[derive(SimpleObject)]
pub struct NativeRolePermissionPayload {
    pub changed: bool,
    pub replayed: bool,
}

struct Command {
    tenant: Uuid,
    actor: Uuid,
    role: Uuid,
    request: Uuid,
    key: NativePermissionKey,
    granted: bool,
}

fn storage_error(error: impl std::fmt::Display) -> FieldError {
    tracing::error!(%error, "RBAC native grant write failed");
    <FieldError as GraphQLError>::internal_error(
        "RBAC native grant storage is temporarily unavailable",
    )
}

pub(super) async fn set_native_role_permission(
    ctx: &Context<'_>,
    input: SetNativeRolePermissionInput,
) -> Result<NativeRolePermissionPayload> {
    let auth = ctx.data::<AuthContext>()?;
    let tenant = ctx.data::<TenantContext>()?.id;
    let principal = *ctx.data::<AuthPrincipalContext>()?;
    require_direct_control_plane_user(auth, principal, tenant)?;
    if auth.user_id.is_nil() || auth.session_id.is_nil() {
        return Err(<FieldError as GraphQLError>::unauthenticated());
    }
    if !has_effective_permission(&auth.permissions, &Permission::MODULES_MANAGE) {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "module administration required",
        ));
    }
    if input.role_id.is_nil() || input.request_id.is_nil() {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "role and request IDs must not be nil",
        ));
    }
    let command = Command {
        tenant,
        actor: auth.user_id,
        role: input.role_id,
        request: input.request_id,
        key: input.permission_key.parse().map_err(
            |error: rustok_rbac_ports::InvalidNativePermissionKey| {
                <FieldError as GraphQLError>::bad_user_input(&error.to_string())
            },
        )?,
        granted: input.granted,
    };
    let handle = ctx.data::<RbacMutationAuthorityHandle>()?;
    let writer = ctx.data::<RbacGraphqlRoleWriterHandle>()?;
    handle.0.prepare().await.map_err(map_role_write_error)?;
    let tx = ctx
        .data::<DatabaseConnection>()?
        .begin()
        .await
        .map_err(storage_error)?;
    let attempt = async {
        let mut authority = handle
            .0
            .lock(
                &tx,
                tenant,
                auth.user_id,
                Some(command.role),
                &[Permission::MODULES_MANAGE],
            )
            .await
            .map_err(map_role_write_error)?;
        authority.restrict_to(&auth.permissions);
        if !has_effective_permission(&authority.permissions, &Permission::MODULES_MANAGE) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "current module administration required",
            ));
        }
        let active = authority
            .availability
            .as_ref()
            .is_some_and(|availability| availability.is_module_enabled(command.key.owner()))
            && ctx
                .data_opt::<Arc<ModuleRuntimeExtensions>>()
                .and_then(|extensions| extensions.get::<NativePermissionDeclarations>())
                .is_some_and(|declarations| {
                    declarations.contains(command.key.owner(), command.key.as_str())
                });
        let (payload, generation) = apply(&tx, &command, active).await?;
        handle
            .0
            .ensure_deadline(&tx, &authority)
            .await
            .map_err(map_role_write_error)?;
        Ok::<_, FieldError>((payload, generation))
    }
    .await;
    let (payload, generation) = match attempt {
        Ok(value) => value,
        Err(error) => {
            tx.rollback().await.map_err(storage_error)?;
            return Err(error);
        }
    };
    if let Err(error) = tx.commit().await {
        if generation.is_some()
            && let Err(invalidation) = writer
                .0
                .role_permissions_commit_unconfirmed(&tenant, &command.role)
                .await
        {
            tracing::error!(%invalidation, "RBAC unconfirmed native grant cache invalidation failed");
        }
        return Err(storage_error(error));
    }
    if let Some(generation) = generation
        && writer
            .0
            .role_permissions_committed(&tenant, &command.role, generation)
            .await
            .is_err()
        && let Err(error) = writer
            .0
            .role_permissions_committed(&tenant, &command.role, generation)
            .await
    {
        tracing::error!(%error, %tenant, role_id = %command.role, generation, "RBAC durable native grant fan-out failed");
    }

    Ok(payload)
}

async fn apply(
    tx: &DatabaseTransaction,
    cmd: &Command,
    active: bool,
) -> Result<(NativeRolePermissionPayload, Option<u64>)> {
    let backend = tx.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            tx.execute_unprepared("LOCK TABLE rbac_native_role_permissions, rbac_native_role_permission_operations IN ROW EXCLUSIVE MODE NOWAIT")
                .await.map_err(storage_error)?;
            let row = tx.query_one_raw(prepare_statement(
                backend,
                "SELECT current_setting('transaction_isolation') = 'read committed' AND NOT row_security_active('roles'::regclass) AND NOT row_security_active('rbac_native_role_permissions'::regclass) AND NOT row_security_active('rbac_native_role_permission_operations'::regclass) AS complete",
                vec![],
            )).await.map_err(storage_error)?.ok_or_else(|| storage_error("missing transaction visibility"))?;
            if !row.try_get::<bool>("", "complete").map_err(storage_error)? {
                return Err(storage_error("incomplete transaction visibility"));
            }
        }
        DbBackend::Sqlite => {
            tx.execute_unprepared("UPDATE roles SET id = id WHERE 1 = 0")
                .await
                .map_err(storage_error)?;
        }
        _ => return Err(storage_error("unsupported native RBAC database")),
    }
    // Host authority locks the exact role before this owner operation.
    if tx
        .query_one_raw(prepare_statement(
            backend,
            "SELECT id FROM roles WHERE tenant_id = ? AND id = ?",
            vec![cmd.tenant.into(), cmd.role.into()],
        ))
        .await
        .map_err(storage_error)?
        .is_none()
    {
        return Err(<FieldError as GraphQLError>::not_found("tenant role"));
    }
    if backend == DbBackend::Postgres {
        // A tenant request ID can be reused across separate role locks. Do
        // not wait on the unique index while retaining actor/role authority.
        let lock_key = format!("rbac/native-grant/{}/{}", cmd.tenant, cmd.request);
        let row = tx
            .query_one_raw(prepare_statement(
                backend,
                "SELECT pg_try_advisory_xact_lock(hashtextextended(?, 0)) AS acquired",
                vec![lock_key.into()],
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| storage_error("native grant request lock unavailable"))?;
        if !row.try_get::<bool>("", "acquired").map_err(storage_error)? {
            return Err(<FieldError as GraphQLError>::conflict(
                "native grant request is already in progress",
            ));
        }
    }
    if let Some(restored) = read_receipt(tx, cmd).await? {
        return Ok((restored, None));
    }
    if cmd.granted && !active {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "native permission is not declared by an enabled module",
        ));
    }

    let changed = current_grant(tx, cmd).await? != cmd.granted;
    let receipt = tx.execute_raw(prepare_statement(backend,
        "INSERT INTO rbac_native_role_permission_operations (tenant_id, request_id, actor_id, role_id, permission_key, granted, changed) VALUES (?, ?, ?, ?, ?, ?, ?)",
        vec![cmd.tenant.into(), cmd.request.into(), cmd.actor.into(), cmd.role.into(), cmd.key.as_str().to_owned().into(), cmd.granted.into(), changed.into()],
    )).await.map_err(storage_error)?;
    let stored = read_receipt(tx, cmd)
        .await?
        .ok_or_else(|| storage_error("native grant receipt missing after write"))?;
    if receipt.rows_affected() != 1 || stored.changed != changed {
        return Err(storage_error("native grant receipt postcondition failed"));
    }

    let generation = if changed {
        let sql = if cmd.granted {
            "INSERT INTO rbac_native_role_permissions (tenant_id, role_id, permission_key) VALUES (?, ?, ?)"
        } else {
            "DELETE FROM rbac_native_role_permissions WHERE tenant_id = ? AND role_id = ? AND permission_key = ?"
        };
        let write = tx
            .execute_raw(prepare_statement(backend, sql, grant_values(cmd)))
            .await
            .map_err(storage_error)?;
        if write.rows_affected() != 1 || current_grant(tx, cmd).await? != cmd.granted {
            return Err(storage_error("native grant postcondition failed"));
        }
        Some(
            crate::reserve_permission_invalidation_generation(tx)
                .await
                .map_err(storage_error)?,
        )
    } else {
        None
    };
    // A later grant or generation trigger must not turn a missing or
    // rewritten command receipt into successful replay authority.
    let settled = read_receipt(tx, cmd)
        .await?
        .ok_or_else(|| storage_error("native grant receipt missing after effect"))?;
    if settled.changed != changed || current_grant(tx, cmd).await? != cmd.granted {
        return Err(storage_error(
            "native grant settlement postcondition failed",
        ));
    }
    Ok((
        NativeRolePermissionPayload {
            changed,
            replayed: false,
        },
        generation,
    ))
}

fn grant_values(cmd: &Command) -> Vec<sea_orm::Value> {
    vec![
        cmd.tenant.into(),
        cmd.role.into(),
        cmd.key.as_str().to_owned().into(),
    ]
}

async fn current_grant(tx: &DatabaseTransaction, cmd: &Command) -> Result<bool> {
    Ok(tx.query_one_raw(prepare_statement(tx.get_database_backend(),
        "SELECT 1 FROM rbac_native_role_permissions WHERE tenant_id = ? AND role_id = ? AND permission_key = ?",
        grant_values(cmd),
    )).await.map_err(storage_error)?.is_some())
}

async fn read_receipt(
    tx: &DatabaseTransaction,
    cmd: &Command,
) -> Result<Option<NativeRolePermissionPayload>> {
    let Some(row) = tx.query_one_raw(prepare_statement(tx.get_database_backend(),
        "SELECT actor_id, role_id, permission_key, granted, changed FROM rbac_native_role_permission_operations WHERE tenant_id = ? AND request_id = ?",
        vec![cmd.tenant.into(), cmd.request.into()],
    )).await.map_err(storage_error)? else {
        return Ok(None);
    };
    let matches = row.try_get::<Uuid>("", "actor_id").map_err(storage_error)? == cmd.actor
        && row.try_get::<Uuid>("", "role_id").map_err(storage_error)? == cmd.role
        && row
            .try_get::<String>("", "permission_key")
            .map_err(storage_error)?
            == cmd.key.as_str()
        && row.try_get::<bool>("", "granted").map_err(storage_error)? == cmd.granted;
    if !matches {
        return Err(<FieldError as GraphQLError>::conflict(
            "native grant request ID already used",
        ));
    }
    Ok(Some(NativeRolePermissionPayload {
        changed: row.try_get::<bool>("", "changed").map_err(storage_error)?,
        replayed: true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::MigrationSource;
    use sea_orm::Database;
    use sea_orm_migration::SchemaManager;

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL database"]
    async fn native_command_receipts_and_grants_commit_in_postgres() {
        let url = std::env::var("RUSTOK_NATIVE_GRANT_TEST_DATABASE_URL")
            .expect("explicit disposable PostgreSQL URL required");
        let db = Database::connect(&url).await.unwrap();
        let schema = format!("native_grant_write_{}", Uuid::new_v4().simple());
        let context = format!("SET LOCAL search_path = {schema}");
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(&format!("CREATE SCHEMA {schema}; {context}"))
            .await
            .unwrap();
        tx.execute_unprepared(
            "CREATE TABLE tenants (id UUID PRIMARY KEY);
             CREATE TABLE roles (tenant_id UUID NOT NULL, id UUID NOT NULL, PRIMARY KEY (tenant_id, id));
             CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL, updated_at TIMESTAMPTZ NOT NULL);
             INSERT INTO rbac_invalidation_state VALUES ('permissions', 0, CURRENT_TIMESTAMP);",
        ).await.unwrap();
        for name in [
            "m20261214_900001_create_rbac_native_role_permissions",
            "m20261214_900002_create_rbac_native_grant_operations",
        ] {
            crate::RbacModule
                .migrations()
                .into_iter()
                .find(|migration| migration.name() == name)
                .unwrap()
                .up(&SchemaManager::new(&tx))
                .await
                .unwrap();
        }
        let tenant = Uuid::new_v4();
        let role = Uuid::new_v4();
        for (sql, vals) in [
            ("INSERT INTO tenants VALUES (?)", vec![tenant.into()]),
            (
                "INSERT INTO roles VALUES (?, ?)",
                vec![tenant.into(), role.into()],
            ),
        ] {
            tx.execute_raw(prepare_statement(DbBackend::Postgres, sql, vals))
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
        let mut cmd = Command {
            tenant,
            role,
            actor: Uuid::new_v4(),
            request: Uuid::new_v4(),
            key: "native:partner_reports:approve".parse().unwrap(),
            granted: true,
        };
        let request = cmd.request;
        for (granted, id, expected_change, expected_replay, expected_generation) in [
            (true, request, true, false, Some(1)),
            (false, Uuid::new_v4(), true, false, Some(2)),
            (true, request, true, true, None),
        ] {
            cmd.granted = granted;
            cmd.request = id;
            let tx = db.begin().await.unwrap();
            tx.execute_unprepared(&context).await.unwrap();
            tx.query_one_raw(prepare_statement(
                DbBackend::Postgres,
                "SELECT id FROM roles WHERE tenant_id = ? AND id = ? FOR UPDATE NOWAIT",
                vec![tenant.into(), role.into()],
            ))
            .await
            .unwrap()
            .unwrap();
            let (result, generation) = apply(&tx, &cmd, true).await.unwrap();
            assert_eq!(
                (result.changed, result.replayed, generation),
                (expected_change, expected_replay, expected_generation)
            );
            tx.commit().await.unwrap();
        }
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(&context).await.unwrap();
        assert!(!current_grant(&tx, &cmd).await.unwrap());
        assert_eq!(
            crate::read_permission_invalidation_generation(&tx)
                .await
                .unwrap(),
            2
        );
        tx.rollback().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
