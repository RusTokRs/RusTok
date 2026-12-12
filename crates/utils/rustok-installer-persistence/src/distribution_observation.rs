//! Project the current Modules owner-ledger evidence into an installer receipt.

use std::collections::HashSet;

use rustok_installer::{
    InstallDistributionDeployment, InstallDistributionDeploymentRequest, InstallExecutionError,
    InstallRoleDeploymentObservation,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

/// Called with the rollout ID already bound to this install session by
/// the controller, never with an ID chosen by a tenant or a setup request.
/// This is read-only: it does not request, activate, or resume a rollout.
pub async fn observe_install_distribution_deployment(
    db: &DatabaseConnection,
    request: &InstallDistributionDeploymentRequest,
    rollout_id: Uuid,
) -> Result<Option<InstallDistributionDeployment>, InstallExecutionError> {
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
    let Some(observed) = rustok_modules::observe_static_distribution_rollout(
        db,
        rollout_id,
        request.distribution.distribution_release_id,
    )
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
