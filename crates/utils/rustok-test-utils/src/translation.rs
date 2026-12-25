//! Shared Translation contract assertions for owner integration tests.

use std::collections::BTreeSet;

use rustok_api::{PortContext, PortError, PortErrorKind};
use rustok_translation_targets::{
    MAX_TRANSLATION_RESOURCE_PAGE_SIZE, OpaqueCursor, TranslationPatchIssueSeverity,
    TranslationPatchRequest, TranslationTargetCapability, TranslationTargetChange,
    TranslationTargetChangesRequest, TranslationTargetProvider,
    TranslationTargetProviderDescriptor,
};

/// Check that a quiescent, isolated fixture replays the same ordered journal
/// with page size one and with the maximum page size. Seed at least two
/// changes and keep writes paused during this check. Owner-specific tests
/// arrange and assert racing commits.
///
/// Cursors are opaque. The check compares observed facts and resumability,
/// not the format of the token or internal journal position.
pub async fn assert_change_cursor_replay(
    provider: &dyn TranslationTargetProvider,
    context: PortContext,
) -> Result<(), PortError> {
    let descriptor = provider.descriptor();
    let scope = format!(
        "{}/{}",
        descriptor.owner_slug.as_str(),
        descriptor.resource_kind.as_str()
    );

    assert!(
        descriptor
            .capabilities
            .contains(&TranslationTargetCapability::ChangeCursor),
        "{scope}: fixture does not advertise a change cursor"
    );
    let wide = drain(
        provider,
        &context,
        MAX_TRANSLATION_RESOURCE_PAGE_SIZE,
        &descriptor,
        &scope,
    )
    .await?;
    assert!(
        wide.len() >= 2,
        "{scope}: fixture must exercise multiple one-row pages"
    );
    let narrow = drain(provider, &context, 1, &descriptor, &scope).await?;
    assert!(
        narrow == wide,
        "{scope}: replay dropped, duplicated or reordered changes"
    );
    Ok(())
}

async fn drain(
    provider: &dyn TranslationTargetProvider,
    context: &PortContext,
    limit: u16,
    descriptor: &TranslationTargetProviderDescriptor,
    scope: &str,
) -> Result<Vec<TranslationTargetChange>, PortError> {
    let mut after: Option<OpaqueCursor> = None;
    let mut seen = BTreeSet::new();
    let mut changes = Vec::new();

    // Permit sparse advancing pages but fail fast on cycles or an unbounded feed.
    for _ in 0..400 {
        let page = provider
            .read_changes(
                context.clone(),
                TranslationTargetChangesRequest {
                    after: after.clone(),
                    limit,
                },
            )
            .await?;
        assert!(
            page.changes.len() <= usize::from(limit),
            "{scope}: provider exceeded the requested change page size"
        );
        let advance = page.next_cursor.filter(|next| Some(next) != after.as_ref());
        if !page.changes.is_empty() {
            assert!(
                advance.is_some(),
                "{scope}: a non-empty change page must advance the checkpoint"
            );
        }
        for change in page.changes {
            assert!(
                change.identity.owner_slug == descriptor.owner_slug,
                "{scope}: unexpected change owner"
            );
            assert!(
                change.identity.resource_kind == descriptor.resource_kind,
                "{scope}: unexpected change resource kind"
            );
            changes.push(change);
        }

        let Some(next) = advance else {
            return Ok(changes);
        };
        assert!(
            seen.insert(next.as_str().to_owned()),
            "{scope}: change cursor cycled"
        );
        after = Some(next);
    }
    panic!("{scope}: change cursor did not drain within the fixture page bound");
}

/// Check that an owner which trims text measures Unicode characters after
/// trimming and rejects an overlong field in both validation and apply.
/// Supply a patch that is otherwise valid and an apply-capable test context
/// with an idempotency key reserved for the rejected patch.
pub async fn assert_trimmed_patch_text_bounds(
    provider: &dyn TranslationTargetProvider,
    context: PortContext,
    mut patch: TranslationPatchRequest,
    field_key: &str,
    max_characters: usize,
    required: bool,
) -> Result<(), PortError> {
    let over_limit = max_characters
        .checked_add(1)
        .expect("fixture character limit overflow");
    let index = patch
        .fields
        .iter()
        .position(|field| field.key.as_str() == field_key)
        .expect("patch must include the field under test");
    patch.fields[index].value = format!("  {}  ", "é".repeat(max_characters));
    let boundary = provider
        .validate_patch(context.clone(), patch.clone())
        .await?;
    assert!(
        boundary.validate().is_ok(),
        "{field_key}: invalid boundary validation evidence"
    );
    assert!(
        boundary.accepted,
        "{field_key}: padded value at the Unicode character limit was rejected"
    );

    patch.fields[index].value = "  ".to_string();
    let blank = provider
        .validate_patch(context.clone(), patch.clone())
        .await?;
    assert!(
        blank.validate().is_ok(),
        "{field_key}: invalid blank validation evidence"
    );
    assert_eq!(
        blank.accepted, !required,
        "{field_key}: blank value was handled incorrectly"
    );
    if required {
        assert!(
            blank.issues.iter().any(|issue| {
                issue.code == "required_target_value_missing"
                    && issue.severity == TranslationPatchIssueSeverity::Error
                    && issue
                        .field
                        .as_ref()
                        .is_some_and(|key| key.as_str() == field_key)
            }),
            "{field_key}: missing required-field error evidence"
        );
    }

    patch.fields[index].value = "é".repeat(over_limit);
    let too_long = provider
        .validate_patch(context.clone(), patch.clone())
        .await?;
    assert!(
        too_long.validate().is_ok(),
        "{field_key}: invalid overlong validation evidence"
    );
    assert!(
        !too_long.accepted,
        "{field_key}: overlong value passed validation"
    );
    assert!(
        too_long.issues.iter().any(|issue| {
            issue.code == "target_value_too_long"
                && issue.severity == TranslationPatchIssueSeverity::Error
                && issue
                    .field
                    .as_ref()
                    .is_some_and(|key| key.as_str() == field_key)
        }),
        "{field_key}: missing overlong-field error evidence"
    );
    let Err(error) = provider.apply_patch(context, patch).await else {
        panic!("{field_key}: overlong value must not be persisted");
    };
    assert_eq!(error.kind, PortErrorKind::Validation);
    assert!(
        error.message.contains("target_value_too_long"),
        "{field_key}: apply did not identify the overlong value"
    );
    Ok(())
}
