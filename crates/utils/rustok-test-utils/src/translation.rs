//! Shared Translation contract assertions for owner integration tests.

use std::collections::BTreeSet;

use rustok_api::{PortContext, PortError, PortErrorKind};
use rustok_translation_targets::{
    MAX_TRANSLATION_RESOURCE_PAGE_SIZE, OpaqueCursor, TranslationPatchRequest,
    TranslationTargetCapability, TranslationTargetChange, TranslationTargetChangesRequest,
    TranslationTargetProvider,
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
        &scope,
    )
    .await?;
    assert!(
        wide.len() >= 2,
        "{scope}: fixture must exercise multiple one-row pages"
    );
    let narrow = drain(provider, &context, 1, &scope).await?;
    assert_eq!(
        narrow, wide,
        "{scope}: replay dropped, duplicated or reordered changes"
    );
    Ok(())
}

async fn drain(
    provider: &dyn TranslationTargetProvider,
    context: &PortContext,
    limit: u16,
    scope: &str,
) -> Result<Vec<TranslationTargetChange>, PortError> {
    let descriptor = provider.descriptor();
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
            assert_eq!(change.identity.owner_slug, descriptor.owner_slug, "{scope}");
            assert_eq!(
                change.identity.resource_kind, descriptor.resource_kind,
                "{scope}"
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
        boundary.accepted,
        "{field_key}: padded value at the Unicode character limit was rejected: {boundary:?}"
    );

    patch.fields[index].value = "  ".to_string();
    let blank = provider
        .validate_patch(context.clone(), patch.clone())
        .await?;
    assert_eq!(
        blank.accepted, !required,
        "{field_key}: blank value was handled incorrectly: {blank:?}"
    );
    if required {
        assert!(blank.issues.iter().any(|issue| {
            issue.code == "required_target_value_missing"
                && issue
                    .field
                    .as_ref()
                    .is_some_and(|key| key.as_str() == field_key)
        }));
    }

    patch.fields[index].value = "é".repeat(max_characters + 1);
    let too_long = provider
        .validate_patch(context.clone(), patch.clone())
        .await?;
    assert!(
        !too_long.accepted,
        "{field_key}: overlong value passed validation"
    );
    assert!(too_long.issues.iter().any(|issue| {
        issue.code == "target_value_too_long"
            && issue
                .field
                .as_ref()
                .is_some_and(|key| key.as_str() == field_key)
    }));
    let error = provider
        .apply_patch(context, patch)
        .await
        .expect_err("overlong value must not be persisted");
    assert_eq!(error.kind, PortErrorKind::Validation);
    assert!(error.message.contains("target_value_too_long"));
    Ok(())
}
