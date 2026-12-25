use crate::features::modules::artifact_inventory::{
    GovernedActivationCommand, GovernedActivationReceipt,
};
use crate::shared::api::{ApiError, request};
use rustok_api::module_marketplace::ArtifactInstallationInventoryItem;
use serde::Deserialize;

const INVENTORY_QUERY: &str = "query TenantArtifactInstallations { tenantArtifactInstallations { installationId slug version manifestDigest payloadDigest status permissionRegistration revision } }";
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

pub async fn start_governed_artifact_activation(
    command: GovernedActivationCommand,
    token: Option<String>,
    tenant: Option<String>,
) -> Result<GovernedActivationReceipt, ApiError> {
    let response: ActivationResponse = request(ACTIVATE_MUTATION, command, token, tenant).await?;
    Ok(response.start_governed_tenant_artifact_transition)
}
