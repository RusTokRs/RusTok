//! Native RBAC adapter bound to the host's authenticated request.
use std::sync::Arc;

use rustok_api::PortError;
use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};
use rustok_rbac_ports::{
    NativePermissionDecisionHandle, NativePermissionDecisionPort, NativePermissionKey,
    embedded::NativePermissionDeclarations,
};
use sea_orm::{DatabaseConnection, DbBackend, IsolationLevel, TransactionTrait};

use super::{
    auth_admin_mutation_provider::ServerAuthAdminMutationProvider,
    rbac_module_availability::{lock_invite_module_policy, prepare_invite_module_policy},
    rbac_request_scope::{current_direct_user_identity, ensure_scope_authority},
};

pub(super) fn install(
    extensions: &mut ModuleRuntimeExtensions,
    db: DatabaseConnection,
    registry: ModuleRegistry,
    credential_fence: Arc<ServerAuthAdminMutationProvider>,
) {
    let declarations = extensions
        .get::<NativePermissionDeclarations>()
        .cloned()
        .unwrap_or_default();
    extensions.insert(NativePermissionDecisionHandle(Arc::new(
        ServerNativePermissionDecision {
            db,
            registry,
            declarations,
            credential_fence,
        },
    )));
}

struct ServerNativePermissionDecision {
    db: DatabaseConnection,
    registry: ModuleRegistry,
    declarations: NativePermissionDeclarations,
    credential_fence: Arc<ServerAuthAdminMutationProvider>,
}

fn denied_scope() -> PortError {
    PortError::forbidden(
        "rbac.native_direct_scope_required",
        "live direct user required",
    )
}

fn unavailable(error: impl std::fmt::Display) -> PortError {
    tracing::debug!(%error, "native RBAC authority check unavailable");
    PortError::unavailable(
        "rbac.native_decision_unavailable",
        "native permission unavailable",
    )
}

#[async_trait::async_trait]
impl NativePermissionDecisionPort for ServerNativePermissionDecision {
    async fn allows(&self, key: &NativePermissionKey) -> Result<bool, PortError> {
        let (tenant, actor) = current_direct_user_identity().ok_or_else(denied_scope)?;
        if !self.declarations.contains(key.owner(), key.as_str()) {
            return Ok(false);
        }
        ensure_scope_authority(Some(&self.db), &tenant, &actor)
            .await
            .map_err(unavailable)?;
        prepare_invite_module_policy(&self.db, Some(&self.registry))
            .await
            .map_err(unavailable)?;
        let tx = if self.db.get_database_backend() == DbBackend::Postgres {
            self.db
                .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
                .await
        } else {
            self.db.begin().await
        }
        .map_err(unavailable)?;
        let decision = async {
            let deadline = self
                .credential_fence
                .lock_direct_runtime_identity_on(&tx, tenant, actor)
                .await
                .map_err(unavailable)?;
            let (_, active) =
                lock_invite_module_policy(&self.db, &tx, Some(&self.registry), tenant)
                    .await
                    .map_err(unavailable)?;
            if !active
                .as_ref()
                .is_some_and(|snapshot| snapshot.is_module_enabled(key.owner()))
            {
                return Ok(false);
            }
            rustok_rbac::lock_actor_role_grants_on(&tx, tenant, actor)
                .await
                .map_err(unavailable)?;
            let allowed = rustok_rbac::native_role_permission_granted_on(&tx, tenant, actor, key)
                .await
                .map_err(unavailable)?;
            self.credential_fence
                .check_direct_runtime_deadline_on(&tx, deadline)
                .await
                .map_err(unavailable)?;
            if current_direct_user_identity() != Some((tenant, actor)) {
                return Err(denied_scope());
            }
            Ok(allowed)
        }
        .await;
        match decision {
            Ok(allowed) => {
                tx.commit().await.map_err(unavailable)?;
                if current_direct_user_identity() != Some((tenant, actor)) {
                    return Err(denied_scope());
                }
                Ok(allowed)
            }
            Err(error) => {
                tx.rollback().await.map_err(unavailable)?;
                Err(error)
            }
        }
    }
}
