use super::*;

#[derive(Debug, Serialize)]
pub(crate) struct RegistryPublishHttpRequest {
    pub(crate) schema_version: u32,
    pub(crate) dry_run: bool,
    pub(crate) module: RegistryPublishModuleHttpRequest,
}

#[derive(Debug, Serialize)]
pub(crate) struct RegistryPublishModuleHttpRequest {
    pub(crate) slug: String,
    pub(crate) version: String,
    pub(crate) crate_name: String,
    pub(crate) default_locale: String,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) ownership: String,
    pub(crate) trust_level: String,
    pub(crate) license: String,
    pub(crate) entry_type: Option<String>,
    pub(crate) marketplace: RegistryPublishMarketplaceHttpRequest,
    pub(crate) ui_packages: RegistryPublishUiPackagesHttpRequest,
}

#[derive(Debug, Serialize)]
pub(crate) struct RegistryPublishMarketplaceHttpRequest {
    pub(crate) category: Option<String>,
    pub(crate) tags: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct RegistryPublishUiPackagesHttpRequest {
    pub(crate) admin: Option<RegistryPublishUiPackageHttpRequest>,
    pub(crate) storefront: Option<RegistryPublishUiPackageHttpRequest>,
}

#[derive(Debug, Serialize)]
pub(crate) struct RegistryPublishUiPackageHttpRequest {
    pub(crate) crate_name: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct RegistryYankHttpRequest {
    #[serde(rename = "expectedRevision", skip_serializing_if = "Option::is_none")]
    pub(crate) expected_revision: Option<i64>,
    pub(crate) schema_version: u32,
    pub(crate) dry_run: bool,
    pub(crate) slug: String,
    pub(crate) version: String,
    pub(crate) reason: Option<String>,
    pub(crate) reason_code: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct RegistryOwnerTransferHttpRequest {
    #[serde(rename = "expectedRevision", skip_serializing_if = "Option::is_none")]
    pub(crate) expected_revision: Option<i64>,
    pub(crate) schema_version: u32,
    pub(crate) dry_run: bool,
    pub(crate) slug: String,
    pub(crate) new_owner_user_id: String,
    pub(crate) reason: Option<String>,
    pub(crate) reason_code: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct RegistryValidationStageHttpRequest {
    #[serde(
        rename = "expectedRequestRevision",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) expected_request_revision: Option<i64>,
    pub(crate) schema_version: u32,
    pub(crate) dry_run: bool,
    pub(crate) stage: String,
    pub(crate) status: String,
    pub(crate) reason_code: Option<String>,
    pub(crate) requeue: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct RegistryMutationHttpResponse {
    pub(crate) accepted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) dry_run: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<String>,
    pub(crate) request_id: Option<String>,
    pub(crate) status: Option<String>,
    #[serde(
        default,
        rename = "resultingRequestRevision",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) resulting_request_revision: Option<i64>,
    pub(crate) next_step: Option<String>,
    #[serde(default)]
    pub(crate) errors: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RegistryArtifactUploadHttpResponse {
    #[serde(rename = "request_id")]
    pub(crate) request_id: String,
    pub(crate) slug: String,
    pub(crate) version: String,
    pub(crate) status: String,
    pub(crate) accepted: bool,
    pub(crate) attachment_revision: i64,
    pub(crate) checksum_sha256: String,
    pub(crate) artifact_size: i64,
    pub(crate) content_type: String,
    pub(crate) reuploaded_after_changes_requested: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct RegistryPublishStatusHttpResponse {
    pub(crate) request_id: String,
    pub(crate) revision: i64,
    #[serde(rename = "attachmentRevision")]
    pub(crate) attachment_revision: Option<i64>,
    pub(crate) slug: String,
    pub(crate) version: String,
    pub(crate) status: String,
    pub(crate) accepted: bool,
    #[serde(default)]
    pub(crate) warnings: Vec<String>,
    #[serde(default)]
    pub(crate) errors: Vec<String>,
    #[serde(default, rename = "followUpGates")]
    pub(crate) follow_up_gates: Vec<RegistryPublishStatusFollowUpGate>,
    #[serde(default, rename = "validationStages")]
    pub(crate) validation_stages: Vec<RegistryPublishStatusValidationStage>,
    #[serde(default, rename = "approvalOverrideRequired")]
    pub(crate) approval_override_required: bool,
    #[serde(default, rename = "approvalPublisherId")]
    pub(crate) approval_publisher_id: Option<String>,
    #[serde(default, rename = "approvalOverrideReasonCodes")]
    pub(crate) approval_override_reason_codes: Vec<String>,
    #[serde(default, rename = "governanceActions")]
    pub(crate) governance_actions: Vec<RegistryGovernanceActionHttpResponse>,
    pub(crate) next_step: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RegistryGovernanceActionHttpResponse {
    pub(crate) key: String,
    pub(crate) reason_required: bool,
    pub(crate) reason_code_required: bool,
    #[serde(default)]
    pub(crate) reason_codes: Vec<String>,
    #[serde(default)]
    pub(crate) destructive: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct RegistryPublishStatusFollowUpGate {
    pub(crate) key: String,
    pub(crate) status: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct RegistryPublishStatusValidationStage {
    pub(crate) key: String,
    pub(crate) status: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct RegistryPublishValidationHttpRequest {
    #[serde(rename = "expectedRequestRevision")]
    pub(crate) expected_request_revision: i64,
    #[serde(rename = "retryRejected")]
    pub(crate) retry_rejected: bool,
    pub(crate) schema_version: u32,
    pub(crate) dry_run: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct RegistryPublishDecisionHttpRequest {
    #[serde(
        rename = "expectedPublisherId",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) expected_publisher_id: Option<String>,
    #[serde(
        rename = "expectedRequestRevision",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) expected_request_revision: Option<i64>,
    pub(crate) schema_version: u32,
    pub(crate) dry_run: bool,
    pub(crate) reason: Option<String>,
    pub(crate) reason_code: Option<String>,
}

#[derive(Debug)]
pub(crate) struct ResolvedCargoPackage {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) license: Option<String>,
    pub(crate) manifest_path: PathBuf,
}

pub(crate) const REGISTRY_MUTATION_SCHEMA_VERSION: u32 = 1;
