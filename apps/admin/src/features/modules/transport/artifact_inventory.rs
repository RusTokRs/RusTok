use crate::features::modules::artifact_inventory::{
    GovernedActivationCommand, GovernedActivationReceipt, IntentReceipt, InventoryAction,
    InventoryCommand, InventoryReceipt, RemovalReceipt,
};
use crate::shared::api::{ApiError, request};
use rustok_api::module_marketplace::ArtifactInstallationInventoryItem;
use serde::Deserialize;

const INVENTORY_QUERY: &str = "query TenantArtifactInstallations { tenantArtifactInstallations { installationId scopeKind slug version manifestDigest payloadDigest status permissionRegistration revision tenantIntent { enabled revision expectedRevision } capabilityGrantRevision previousInstallationId rollbackProhibited } }";
const ACTIVATE_MUTATION: &str = "mutation StartGovernedTenantArtifactTransition($installationId: UUID!, $expectedRevision: Int!, $observationSeconds: Int!, $reason: String!, $idempotencyKey: UUID!) { startGovernedTenantArtifactTransition(installationId: $installationId, expectedRevision: $expectedRevision, observationSeconds: $observationSeconds, reason: $reason, idempotencyKey: $idempotencyKey) { operationId checkpointRevision installationId installationRevision predecessorInstallationId predecessorRevision readinessReceiptIds resumed } }";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InventoryResponse {
    tenant_artifact_installations: Vec<ArtifactInstallationInventoryItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivationResponse {
    start_governed_tenant_artifact_transition: GovernedActivationReceipt,
}

pub async fn list_tenant_artifact_installations(
    token: Option<String>,
    tenant: Option<String>,
) -> Result<Vec<ArtifactInstallationInventoryItem>, ApiError> {
    let response: InventoryResponse =
        request(INVENTORY_QUERY, serde_json::json!({}), token, tenant).await?;
    Ok(response.tenant_artifact_installations)
}

async fn start_governed_artifact_activation(
    command: GovernedActivationCommand,
    token: Option<String>,
    tenant: Option<String>,
) -> Result<GovernedActivationReceipt, ApiError> {
    let response: ActivationResponse = request(ACTIVATE_MUTATION, command, token, tenant).await?;
    Ok(response.start_governed_tenant_artifact_transition)
}

const SET_INTENT: &str = "mutation SetArtifactTenantEnabled($installationId: UUID!, $enabled: Boolean!, $expectedRevision: Int!, $reason: String!, $idempotencyKey: UUID!) { setArtifactTenantEnabled(installationId: $installationId, enabled: $enabled, expectedRevision: $expectedRevision, reason: $reason, idempotencyKey: $idempotencyKey) { installationId enabled revision expectedRevision } }";
const DEACTIVATE: &str = "mutation DeactivateTenantArtifact($installationId: UUID!, $expectedRevision: Int!, $reason: String!, $idempotencyKey: UUID!) { deactivateTenantArtifact(installationId: $installationId, expectedRevision: $expectedRevision, reason: $reason, idempotencyKey: $idempotencyKey) { installationId operationId revision } }";
const UNINSTALL: &str = "mutation UninstallTenantArtifact($installationId: UUID!, $expectedRevision: Int!, $reason: String!, $idempotencyKey: UUID!) { uninstallTenantArtifact(installationId: $installationId, expectedRevision: $expectedRevision, reason: $reason, idempotencyKey: $idempotencyKey) { installationId operationId revision } }";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IntentResponse {
    set_artifact_tenant_enabled: IntentReceipt,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeactivateResponse {
    deactivate_tenant_artifact: RemovalReceipt,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UninstallResponse {
    uninstall_tenant_artifact: RemovalReceipt,
}

pub async fn execute_inventory_command(
    command: InventoryCommand,
    token: Option<String>,
    tenant: Option<String>,
) -> Result<InventoryReceipt, ApiError> {
    match command.action {
        InventoryAction::Activate => {
            let governed = command
                .governed()
                .ok_or_else(|| ApiError::Graphql("Invalid governed activation command".into()))?;
            start_governed_artifact_activation(governed, token, tenant)
                .await
                .map(InventoryReceipt::Activation)
        }
        InventoryAction::Rollback => {
            let (_, grant) = command
                .rollback_target
                .ok_or_else(|| ApiError::Graphql("Missing reviewed rollback target".into()))?;
            super::client::rollback_tenant_artifact(
                token,
                tenant,
                command.installation_id.to_string(),
                command.expected_revision,
                command.reason,
                grant,
                command.idempotency_key.to_string(),
            )
            .await
            .map(InventoryReceipt::Rollback)
        }
        action => {
            let mut variables = serde_json::json!({ "installationId": command.installation_id, "expectedRevision": command.expected_revision, "reason": command.reason, "idempotencyKey": command.idempotency_key });
            match action {
                InventoryAction::Enable | InventoryAction::Disable => {
                    variables["enabled"] =
                        serde_json::Value::Bool(action == InventoryAction::Enable);
                    let response: IntentResponse =
                        request(SET_INTENT, variables, token, tenant).await?;
                    Ok(InventoryReceipt::Intent(
                        action,
                        response.set_artifact_tenant_enabled,
                    ))
                }
                InventoryAction::Deactivate => {
                    let response: DeactivateResponse =
                        request(DEACTIVATE, variables, token, tenant).await?;
                    Ok(InventoryReceipt::Removal(
                        action,
                        response.deactivate_tenant_artifact,
                    ))
                }
                InventoryAction::Uninstall => {
                    let response: UninstallResponse =
                        request(UNINSTALL, variables, token, tenant).await?;
                    Ok(InventoryReceipt::Removal(
                        action,
                        response.uninstall_tenant_artifact,
                    ))
                }
                _ => Err(ApiError::Graphql("Invalid inventory operation".into())),
            }
        }
    }
}
