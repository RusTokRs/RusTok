//! Project the current Modules owner-ledger evidence into an installer receipt.

use std::collections::HashSet;

use rustok_installer::{
    InstallDistributionDeployment, InstallDistributionDeploymentRequest, InstallExecutionError,
    InstallRoleDeploymentObservation,
};
use rustok_modules::{
    ModuleStaticDistributionInstallBinding, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionRolloutReceipt, ModuleStaticDistributionRolloutRequest,
    ModuleStaticDistributionTopologyResolver, SeaOrmModuleStaticDistributionRolloutService,
};
use uuid::Uuid;

/// Reuse one owner operation per install session. The same session cannot
/// mint another rollout by changing the release or the owner revisions.
pub fn bind_install_rollout_command(
    request: &InstallDistributionDeploymentRequest,
    mut command: ModuleStaticDistributionRolloutRequest,
) -> Result<ModuleStaticDistributionRolloutRequest, InstallExecutionError> {
    if request.session_id.is_nil()
        || command.distribution_release_id != request.distribution.distribution_release_id
        || command.context.tenant_id.is_some()
    {
        return Err(InstallExecutionError::new(
            "installer rollout command does not match the install session and bound release",
        ));
    }
    let preparation_digest = request.preparation.binding_digest()?;
    if command
        .installer_preparation_digest
        .as_ref()
        .is_some_and(|bound| bound != &preparation_digest)
    {
        return Err(InstallExecutionError::new(
            "installer rollout command is bound to different staging or recovery evidence",
        ));
    }
    command.installer_preparation_digest = Some(preparation_digest);
    command.context.correlation_id = request.session_id;
    command.context.idempotency_key =
        Uuid::new_v5(&request.session_id, b"rustok.installer.native-rollout.v1");
    command
        .context
        .validate()
        .map_err(|error| InstallExecutionError::new(error.to_string()))?;
    Ok(command)
}

/// The trusted host supplies its prepared command and authenticated rollout
/// owner. Retry with the original command, including its original CAS fences;
/// never reconstruct those fields with current revisions after a timeout.
pub async fn submit_install_distribution_rollout<A, T>(
    owner: &SeaOrmModuleStaticDistributionRolloutService<A, T>,
    request: &InstallDistributionDeploymentRequest,
    command: ModuleStaticDistributionRolloutRequest,
) -> Result<ModuleStaticDistributionRolloutReceipt, InstallExecutionError>
where
    A: ModuleStaticDistributionRolloutAuthorizer,
    T: ModuleStaticDistributionTopologyResolver,
{
    let command = bind_install_rollout_command(request, command)?;
    let binding = &request.distribution;
    binding.validate().map_err(InstallExecutionError::new)?;
    let expected = ModuleStaticDistributionInstallBinding {
        preparation_id: binding.preparation_id,
        distribution_release_id: binding.distribution_release_id,
        bundle_reference: binding.bundle_reference.clone(),
        bundle_root_digest: binding.bundle_root_digest.clone(),
        role_set_digest: binding.role_set_digest.clone(),
        roles: binding.roles.clone(),
    };
    owner
        .request_install_bound(command, &expected)
        .await
        .map_err(|error| {
            InstallExecutionError::new(format!("cannot submit installer rollout: {error}"))
        })
}

/// Observe the rollout selected by the durable receipt of the original
/// install command. Never accept a rollout ID chosen by a setup client.
pub async fn observe_install_distribution_deployment<A, T>(
    owner: &SeaOrmModuleStaticDistributionRolloutService<A, T>,
    request: &InstallDistributionDeploymentRequest,
    command: ModuleStaticDistributionRolloutRequest,
) -> Result<Option<InstallDistributionDeployment>, InstallExecutionError>
where
    A: ModuleStaticDistributionRolloutAuthorizer,
    T: ModuleStaticDistributionTopologyResolver,
{
    let command = bind_install_rollout_command(request, command)?;
    let binding = &request.distribution;
    binding.validate().map_err(InstallExecutionError::new)?;
    if request.roles.is_empty()
        || request
            .roles
            .iter()
            .map(|role| role.role.static_distribution_role())
            .collect::<HashSet<_>>()
            .len()
            != request.roles.len()
    {
        return Err(InstallExecutionError::new(
            "installer rollout requires exactly one assignment for each requested role",
        ));
    }
    let Some(observed) = owner
        .observe_install_bound(&command)
        .await
        .map_err(|error| {
            InstallExecutionError::new(format!("cannot verify installer rollout: {error}"))
        })?
    else {
        return Ok(None);
    };
    let rollout = observed.rollout();
    let release = observed.release();
    if release.distribution_build_id != binding.preparation_id
        || release.evidence.bundle_reference != binding.bundle_reference
        || release.evidence.bundle_root_digest != binding.bundle_root_digest
        || release.evidence.role_set_digest != binding.role_set_digest
        || release.evidence.roles != binding.roles
        || rollout.assignments.len() != request.roles.len()
    {
        return Err(InstallExecutionError::new(
            "observed distribution does not match the admitted install bundle",
        ));
    }

    let observations = request
        .roles
        .iter()
        .map(|expected| {
            let mut assignments = rollout
                .assignments
                .iter()
                .filter(|assignment| assignment.role == expected.role.static_distribution_role());
            let assignment = assignments
                .next()
                .filter(|_| assignments.next().is_none())
                .ok_or_else(|| {
                    InstallExecutionError::new(
                        "installer rollout must have exactly one observed assignment per role",
                    )
                })?;
            let evidence = assignment.health_evidence.as_ref().ok_or_else(|| {
                InstallExecutionError::new("installer rollout has no role health evidence")
            })?;
            Ok(InstallRoleDeploymentObservation {
                role: expected.role,
                surfaces: expected.surfaces.clone(),
                artifact_digest: assignment.candidate_artifact_digest.clone(),
                health_evidence_reference: evidence.reference.clone(),
            })
        })
        .collect::<Result<Vec<_>, InstallExecutionError>>()?;

    Ok(Some(InstallDistributionDeployment {
        composition: request.composition.clone(),
        distribution: binding.clone(),
        rollout_id: rollout.rollout_id,
        deployment_reference: format!("modules:static-distribution-rollout:{}", rollout.rollout_id),
        observations,
    }))
}
