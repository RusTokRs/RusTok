use super::*;
use sha2::{Digest, Sha256};

pub(crate) fn publish_via_registry_dry_run(
    registry_url: &str,
    preview: &ModulePublishDryRunPreview,
) -> Result<String> {
    let endpoint = format!("{}/v2/catalog/publish", registry_url.trim_end_matches('/'));
    let request = build_publish_registry_request(preview);

    post_registry_json(&endpoint, &request)
}

pub(crate) fn publish_via_registry_live(
    registry_url: &str,
    preview: &ModulePublishDryRunPreview,
    auth_token: &str,
    approval_auth_token: Option<&str>,
    approve_reason: Option<String>,
    approve_reason_code: Option<String>,
) -> Result<String> {
    let create_endpoint = format!("{}/v2/catalog/publish", registry_url.trim_end_matches('/'));
    let create_request = build_live_publish_registry_request(preview);
    let create_key = uuid::Uuid::new_v4().to_string();
    let create_response: RegistryMutationHttpResponse = post_registry_json_with_idempotency_parsed(
        &create_endpoint,
        &create_request,
        Some(auth_token),
        Some(&create_key),
    )
    .with_context(|| {
        format!("Publish request outcome not confirmed; Idempotency-Key {create_key}")
    })?;
    if !create_response.accepted {
        anyhow::bail!(
            "Registry publish request was not accepted: {}",
            join_registry_errors(&create_response.errors)
        );
    }

    let request_id = create_response
        .request_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .with_context(|| {
            format!(
                "Registry publish did not return request_id; status={:?}, next_step={:?}",
                create_response.status, create_response.next_step
            )
        })?;

    let reviewed_draft =
        fetch_registry_publish_status_with_actor(registry_url, request_id, Some(auth_token))?;
    if reviewed_draft.request_id != request_id
        || reviewed_draft.slug != preview.slug
        || reviewed_draft.version != preview.version
        || !(1..i64::MAX).contains(&reviewed_draft.revision)
        || reviewed_draft.status != "draft"
        || reviewed_draft.attachment_revision.is_some()
        || !publish_status_action_available(&reviewed_draft, "upload_artifact")
    {
        anyhow::bail!(
            "Registry artifact upload requires the exact authorized draft and its reviewed revision"
        );
    }
    let artifact_bytes = build_publish_artifact_bytes(preview)?;
    let upload_endpoint = format!(
        "{}/v2/catalog/publish/{request_id}/artifact",
        registry_url.trim_end_matches('/')
    );
    let upload_key = uuid::Uuid::new_v4().to_string();
    let upload_response: RegistryArtifactUploadHttpResponse = put_registry_bytes_parsed(
        &upload_endpoint, &artifact_bytes, "application/json", Some(auth_token), &upload_key, reviewed_draft.revision,
    ).with_context(|| format!("Upload outcome not confirmed; request {request_id}, reviewed revision {}, Idempotency-Key {upload_key}", reviewed_draft.revision))?;
    verify_registry_artifact_upload_receipt(
        &upload_response,
        &reviewed_draft,
        &artifact_bytes,
        "application/json",
    )?;

    let validate_endpoint = format!(
        "{}/v2/catalog/publish/{request_id}/validate",
        registry_url.trim_end_matches('/')
    );
    let reviewed =
        fetch_registry_publish_status_with_actor(registry_url, request_id, Some(auth_token))?;
    verify_registry_attachment_status(&reviewed, &upload_response)?;
    if !(1..i64::MAX).contains(&reviewed.revision)
        || !publish_status_action_available(&reviewed, "validate")
        || reviewed.status != "submitted"
    {
        anyhow::bail!(
            "Registry validation requires the exact uploaded attachment generation and reviewed request revision"
        );
    }
    let validation_key = uuid::Uuid::new_v4().to_string();
    let validate_request = RegistryPublishValidationHttpRequest {
        expected_request_revision: reviewed.revision,
        retry_rejected: false,
        schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
        dry_run: false,
    };
    let validate_response: RegistryMutationHttpResponse =
        post_registry_json_with_idempotency_parsed(&validate_endpoint, &validate_request, Some(auth_token), Some(&validation_key))
            .with_context(|| format!("Validation outcome not confirmed; request {request_id}, reviewed revision {}, Idempotency-Key {validation_key}", reviewed.revision))?;
    if validate_response.request_id.as_deref() != Some(request_id) {
        anyhow::bail!("Registry validation receipt is for a different request");
    }
    ensure_publish_step_accepted(
        "validation",
        validate_response.accepted,
        validate_response.status.as_deref(),
        &validate_response.errors,
    )?;

    let readiness_endpoint = format!(
        "{}/v2/catalog/publish/{request_id}",
        registry_url.trim_end_matches('/')
    );
    let readiness = poll_registry_publish_status_until(
        &readiness_endpoint,
        Some(auth_token),
        &["approved", "published", "rejected"],
    )?;
    verify_registry_attachment_status(&readiness, &upload_response)?;
    ensure_publish_status_not_rejected(&readiness)?;
    if readiness.status == "published" {
        return pretty_json(&readiness);
    }
    if readiness.status != "approved" {
        anyhow::bail!(
            "Registry publish request '{}' did not reach approved status after validation; current status is '{}'",
            readiness.request_id,
            readiness.status
        );
    }
    let Some(approval_auth_token) = approval_auth_token else {
        return pretty_json(&readiness);
    };
    let readiness = fetch_registry_publish_status_with_actor(
        registry_url,
        request_id,
        Some(approval_auth_token),
    )?;
    verify_registry_attachment_status(&readiness, &upload_response)?;
    if !(1..i64::MAX).contains(&readiness.revision)
        || !publish_status_action_available(&readiness, "approve")
    {
        anyhow::bail!(
            "Independent reviewer is not authorized to approve the exact reviewed publish request"
        );
    }
    if readiness.approval_override_required
        && (approve_reason.as_deref().is_none_or(str::is_empty)
            || approve_reason_code.as_deref().is_none_or(str::is_empty))
    {
        let pending_stages = readiness
            .validation_stages
            .iter()
            .filter(|stage| !stage.status.eq_ignore_ascii_case("passed"))
            .map(|stage| format!("{} ({})", stage.key, stage.status))
            .collect::<Vec<_>>();
        anyhow::bail!(
            "Registry publish request '{}' still has non-passed follow-up stages [{}]; rerun with --approve-reason and --approve-reason-code <{}> or complete the origin-specific owner evidence first",
            readiness.request_id,
            pending_stages.join(", "),
            if readiness.approval_override_reason_codes.is_empty() {
                REGISTRY_APPROVE_OVERRIDE_REASON_CODES.join("|")
            } else {
                readiness.approval_override_reason_codes.join("|")
            }
        );
    }

    if readiness.status != "approved"
        || !(1..i64::MAX).contains(&readiness.revision)
        || !publish_status_action_available(&readiness, "approve")
    {
        anyhow::bail!("Review status changed before approval; inspect the current request");
    }
    let approve_endpoint = format!(
        "{}/v2/catalog/publish/{request_id}/approve",
        registry_url.trim_end_matches('/')
    );
    let expected_publisher_id = readiness
        .approval_publisher_id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .with_context(|| "Missing reviewed approvalPublisherId")?;
    let approve_request = RegistryPublishDecisionHttpRequest {
        expected_publisher_id: Some(expected_publisher_id),
        expected_request_revision: Some(readiness.revision),
        schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
        dry_run: false,
        reason: if readiness.approval_override_required {
            approve_reason
        } else {
            None
        },
        reason_code: if readiness.approval_override_required {
            approve_reason_code
        } else {
            None
        },
    };
    let approve_key = uuid::Uuid::new_v4().to_string();
    let approve_response: RegistryMutationHttpResponse =
        post_registry_json_with_idempotency_parsed(&approve_endpoint, &approve_request, Some(approval_auth_token), Some(&approve_key))
            .with_context(|| format!("Approval outcome not confirmed; request {request_id}, reviewed revision {}, Idempotency-Key {approve_key}", readiness.revision))?;
    if approve_response.request_id.as_deref() != Some(request_id)
        || approve_response.action.as_deref() != Some("approve")
        || approve_response.dry_run != Some(false)
        || approve_response.slug.as_deref() != Some(readiness.slug.as_str())
        || approve_response.version.as_deref() != Some(readiness.version.as_str())
        || approve_response.status.as_deref() != Some("published")
        || approve_response.resulting_request_revision != readiness.revision.checked_add(1)
    {
        anyhow::bail!(
            "Registry approval receipt does not match the original reviewed decision; inspect status and retain the operation key"
        );
    }
    ensure_publish_step_accepted(
        "approval",
        approve_response.accepted,
        approve_response.status.as_deref(),
        &approve_response.errors,
    )?;

    let status_endpoint = format!(
        "{}/v2/catalog/publish/{request_id}",
        registry_url.trim_end_matches('/')
    );
    let status = poll_registry_publish_status_until(
        &status_endpoint,
        Some(auth_token),
        &["published", "rejected"],
    )?;
    verify_registry_attachment_status(&status, &upload_response)?;
    ensure_publish_status_not_rejected(&status)?;
    pretty_json(&status)
}

pub(crate) fn verify_registry_artifact_upload_receipt(
    response: &RegistryArtifactUploadHttpResponse,
    reviewed: &RegistryPublishStatusHttpResponse,
    bytes: &[u8],
    content_type: &str,
) -> Result<()> {
    if !response.accepted
        || response.request_id != reviewed.request_id
        || response.slug != reviewed.slug
        || response.version != reviewed.version
        || response.status != "submitted"
        || reviewed.revision.checked_add(1) != Some(response.attachment_revision)
        || response.checksum_sha256 != hex::encode(Sha256::digest(bytes))
        || i64::try_from(bytes.len()).ok() != Some(response.artifact_size)
        || response.content_type != content_type
        || response.reuploaded_after_changes_requested != (reviewed.status == "changes_requested")
    {
        anyhow::bail!(
            "Registry artifact upload receipt does not match the exact submitted bytes and reviewed request"
        );
    }
    Ok(())
}

pub(crate) fn verify_registry_attachment_status(
    status: &RegistryPublishStatusHttpResponse,
    receipt: &RegistryArtifactUploadHttpResponse,
) -> Result<()> {
    if status.request_id != receipt.request_id
        || status.slug != receipt.slug
        || status.version != receipt.version
        || status.attachment_revision != Some(receipt.attachment_revision)
        || status.revision < receipt.attachment_revision
    {
        anyhow::bail!(
            "Publish request attachment changed after upload; review the new generation before continuing"
        );
    }
    Ok(())
}
