use super::*;

pub(crate) fn validation_stage_via_registry_dry_run(
    registry_url: &str,
    preview: &ModuleValidationStageDryRunPreview,
    auth_token: &str,
) -> Result<String> {
    let endpoint = format!(
        "{}/v2/catalog/publish/{}/stages",
        registry_url.trim_end_matches('/'),
        preview.request_id
    );
    let request = build_validation_stage_registry_request(preview);

    let response: serde_json::Value =
        post_registry_json_parsed(&endpoint, &request, Some(auth_token))?;
    pretty_json(&response)
}

pub(crate) fn validation_stage_via_registry_live(
    registry_url: &str,
    preview: &ModuleValidationStageDryRunPreview,
    auth_token: &str,
    expected_revision: i64,
    idempotency_key: &str,
) -> Result<String> {
    let endpoint = format!(
        "{}/v2/catalog/publish/{}/stages",
        registry_url.trim_end_matches('/'),
        preview.request_id
    );
    let request = build_live_validation_stage_registry_request(preview, expected_revision);
    let response: RegistryMutationHttpResponse = post_registry_json_with_idempotency_parsed(
        &endpoint,
        &request,
        Some(auth_token),
        Some(idempotency_key),
    )?;
    if !response.accepted {
        anyhow::bail!(
            "Registry validation stage update was not accepted: {}",
            join_registry_errors(&response.errors)
        );
    }

    if response.request_id.as_deref() != Some(preview.request_id.as_str())
        || response.action.as_deref() != Some("validation_stage")
        || response.dry_run != Some(false)
        || expected_revision.checked_add(1).is_none()
        || response.resulting_request_revision != expected_revision.checked_add(1)
        || response.status.as_deref() != Some(preview.status.as_str())
    {
        anyhow::bail!(
            "Registry validation-stage receipt does not match the submitted report; inspect status and retry with the same key"
        );
    }
    pretty_json(&response)
}

pub(crate) fn publish_request_governance_via_registry(
    registry_url: &str,
    command_name: &str,
    auth_token: Option<&str>,
    preview: &ModulePublishGovernanceDryRunPreview,
    dry_run: bool,
    expected_request_revision: Option<i64>,
    idempotency_key: Option<&str>,
) -> Result<String> {
    // The reviewed revision and key are supplied by the operator. Do not
    // fetch a replacement revision or reject a replay based on the current
    // state: the owner checks the receipt before the revision fence.
    let endpoint = format!(
        "{}/v2/catalog/publish/{}/{}",
        registry_url.trim_end_matches('/'),
        preview.request_id,
        command_name
    );
    let request = RegistryPublishDecisionHttpRequest {
        expected_publisher_id: None,
        expected_request_revision,
        schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
        dry_run,
        reason: preview.reason.clone(),
        reason_code: preview.reason_code.clone(),
    };
    let response: RegistryMutationHttpResponse = post_registry_json_with_idempotency_parsed(
        &endpoint,
        &request,
        auth_token,
        idempotency_key,
    )?;
    if !response.accepted {
        anyhow::bail!(
            "Registry publish {} request was not accepted: {}",
            preview.action,
            join_registry_errors(&response.errors)
        );
    }

    let status_matches = if dry_run {
        response.status.as_deref() == Some("dry_run")
            && response.resulting_request_revision.is_none()
    } else {
        let expected = expected_request_revision.and_then(|r| r.checked_add(1));
        let matches = match command_name {
            "reject" => response.status.as_deref() == Some("rejected"),
            "request-changes" => response.status.as_deref() == Some("changes_requested"),
            "hold" => response.status.as_deref() == Some("on_hold"),
            "resume" => matches!(
                response.status.as_deref(),
                Some("submitted" | "approved" | "changes_requested")
            ),
            _ => false,
        };
        expected.is_some() && response.resulting_request_revision == expected && matches
    };
    if response.request_id.as_deref() != Some(preview.request_id.as_str())
        || response.action.as_deref() != Some(preview.action.as_str())
        || response.dry_run != Some(dry_run)
        || !status_matches
    {
        anyhow::bail!(
            "Registry review receipt does not match the original reviewed command; inspect status and retain the operation key"
        );
    }

    pretty_json(&response)
}
