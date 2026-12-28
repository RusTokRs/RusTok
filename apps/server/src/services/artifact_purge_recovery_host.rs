//! Host composition boundary for artifact purge and settings recovery.

use async_trait::async_trait;
use rustok_api::{AuthPrincipalKind, Permission, has_effective_permission};
use rustok_modules::{
    ArtifactDataError, ArtifactDataPurgeAuthorizationContext, ArtifactDataPurgeAuthorizer,
    ArtifactDataPurgeRequest, ArtifactSettingsRecoveryAuthorizer, ArtifactSettingsRecoveryCipher,
    ArtifactSettingsRecoveryCommand, ArtifactSettingsRecoveryError, ArtifactSettingsRecoveryPolicy,
    ModuleCommandContext, SeaOrmArtifactSettingsRecoveryService,
};
use rustok_rbac::graphql::{
    RbacGraphqlRoleWriteError, RbacLockedMutationAuthority, RbacMutationAuthorityHandle,
};
use sea_orm::DatabaseTransaction;
use std::sync::Arc;

use crate::services::rbac_request_scope::{bind_admin_context, permissions_for};

/// Settings recovery requires host-composed policy and authenticated encryption.
/// Transports never construct a default authorizer or cipher.
pub type ArtifactSettingsRecoveryRuntime = SeaOrmArtifactSettingsRecoveryService<
    ServerArtifactSettingsRecoveryAuthorizer,
    dyn ArtifactSettingsRecoveryCipher,
>;

/// The real direct-session/RBAC authority is independent of the deployment's
/// settings recovery policy. No policy is fabricated from modules:manage.
#[derive(Clone)]
pub struct ServerArtifactSettingsRecoveryAuthorizer {
    pub authority: RbacMutationAuthorityHandle,
    pub policy: Arc<dyn ArtifactSettingsRecoveryPolicy>,
}

fn map_settings_authority_error(error: RbacGraphqlRoleWriteError) -> ArtifactSettingsRecoveryError {
    match error {
        RbacGraphqlRoleWriteError::Forbidden(_) | RbacGraphqlRoleWriteError::NotFound(_) => {
            ArtifactSettingsRecoveryError::PolicyDenied
        }
        other => ArtifactSettingsRecoveryError::Storage(other.to_string()),
    }
}

#[async_trait]
impl ArtifactSettingsRecoveryAuthorizer for ServerArtifactSettingsRecoveryAuthorizer {
    type LockedAuthority = RbacLockedMutationAuthority;

    async fn prepare(&self) -> Result<(), ArtifactSettingsRecoveryError> {
        self.authority
            .0
            .prepare()
            .await
            .map_err(map_settings_authority_error)
    }

    async fn lock_command_on(
        &self,
        transaction: &DatabaseTransaction,
        command: ArtifactSettingsRecoveryCommand<'_>,
    ) -> Result<Self::LockedAuthority, ArtifactSettingsRecoveryError> {
        lock_modules_manage_on(&self.authority, transaction, command.context())
            .await
            .map_err(map_settings_authority_error)
    }

    async fn ensure_command_on(
        &self,
        transaction: &DatabaseTransaction,
        command: ArtifactSettingsRecoveryCommand<'_>,
        authority: &Self::LockedAuthority,
    ) -> Result<(), ArtifactSettingsRecoveryError> {
        ensure_modules_manage_on(&self.authority, transaction, command.context(), authority)
            .await
            .map_err(map_settings_authority_error)
    }

    fn policy(&self) -> &dyn ArtifactSettingsRecoveryPolicy {
        self.policy.as_ref()
    }
}

/// Host authorization for artifact structured data purge.
#[derive(Clone)]
pub struct ServerArtifactDataPurgeAuthorizer(pub RbacMutationAuthorityHandle);

fn map_authority_error(error: RbacGraphqlRoleWriteError) -> ArtifactDataError {
    match error {
        RbacGraphqlRoleWriteError::Forbidden(_) | RbacGraphqlRoleWriteError::NotFound(_) => {
            ArtifactDataError::PolicyDenied
        }
        other => ArtifactDataError::Storage(other.to_string()),
    }
}

async fn lock_modules_manage_on(
    handle: &RbacMutationAuthorityHandle,
    transaction: &DatabaseTransaction,
    context: &ModuleCommandContext,
) -> Result<RbacLockedMutationAuthority, RbacGraphqlRoleWriteError> {
    let tenant_id = context
        .tenant_id
        .ok_or_else(|| RbacGraphqlRoleWriteError::Forbidden("Missing tenant authority".into()))?;
    let authority = handle
        .0
        .lock(
            transaction,
            tenant_id,
            context.actor_id,
            None,
            &[Permission::MODULES_MANAGE],
        )
        .await?;
    if !has_effective_permission(&authority.permissions, &Permission::MODULES_MANAGE) {
        return Err(RbacGraphqlRoleWriteError::Forbidden(
            "Modules manage authority denied".into(),
        ));
    }
    Ok(authority)
}

async fn ensure_modules_manage_on(
    handle: &RbacMutationAuthorityHandle,
    transaction: &DatabaseTransaction,
    context: &ModuleCommandContext,
    authority: &RbacLockedMutationAuthority,
) -> Result<(), RbacGraphqlRoleWriteError> {
    handle.0.ensure_deadline(transaction, authority).await?;
    let denied = || RbacGraphqlRoleWriteError::Forbidden("Modules manage authority denied".into());
    let tenant_id = context.tenant_id.ok_or_else(denied)?;
    bind_admin_context(
        tenant_id,
        context.actor_id,
        AuthPrincipalKind::DirectUser,
        None,
    )
    .map_err(|_| denied())?;
    let admitted = permissions_for(&tenant_id, &context.actor_id).ok_or_else(denied)?;
    if !has_effective_permission(&admitted, &Permission::MODULES_MANAGE) {
        return Err(denied());
    }
    Ok(())
}

#[async_trait]
impl ArtifactDataPurgeAuthorizer for ServerArtifactDataPurgeAuthorizer {
    type LockedAuthority = RbacLockedMutationAuthority;

    async fn prepare_purge(&self) -> Result<(), ArtifactDataError> {
        self.0.0.prepare().await.map_err(map_authority_error)
    }

    async fn lock_purge_authority_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &ArtifactDataPurgeRequest,
    ) -> Result<Self::LockedAuthority, ArtifactDataError> {
        lock_modules_manage_on(&self.0, transaction, &request.context)
            .await
            .map_err(map_authority_error)
    }

    async fn authorize_purge_on(
        &self,
        _transaction: &DatabaseTransaction,
        request: &ArtifactDataPurgeRequest,
        owner: &ArtifactDataPurgeAuthorizationContext,
        _authority: &Self::LockedAuthority,
    ) -> Result<(), ArtifactDataError> {
        if request.context.validate().is_err()
            || request.reason.trim().is_empty()
            || request.installation_id.is_nil()
            || request.installation_id != owner.installation_id
            || owner.data_owner_id.is_nil()
            || owner.data_owner_id != owner.scope.data_owner_id
            || owner.installation_revision == 0
            || owner.scope.validate().is_err()
            || request.context.tenant_id != Some(owner.scope.tenant_id)
        {
            return Err(ArtifactDataError::PolicyDenied);
        }
        Ok(())
    }

    async fn ensure_purge_authority_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &ArtifactDataPurgeRequest,
        authority: &Self::LockedAuthority,
    ) -> Result<(), ArtifactDataError> {
        ensure_modules_manage_on(&self.0, transaction, &request.context, authority)
            .await
            .map_err(map_authority_error)
    }
}
