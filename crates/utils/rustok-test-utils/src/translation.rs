//! Shared Translation contract assertions for owner integration tests.

use std::{collections::BTreeSet, future::Future, time::Duration};

use rustok_api::{PortContext, PortError, PortErrorKind};
use rustok_translation_targets::{
    MAX_TRANSLATION_RESOURCE_PAGE_SIZE, OpaqueCursor, TranslationPatchIssueSeverity,
    TranslationPatchRequest, TranslationTargetCapability, TranslationTargetChange,
    TranslationTargetChangesRequest, TranslationTargetProgressFacts,
    TranslationTargetProgressRequest, TranslationTargetProvider,
    TranslationTargetProviderDescriptor, validate_translation_apply_context,
    validate_translation_read_context,
};

// Bounds the generated negative/positive fixture strings, not the owning
// module's accepted field size. Large-field owners can test their own payload.
const MAX_BOUNDARY_PROBE_BYTES: usize = 2 * 1024 * 1024;

async fn bounded_port_call<T>(
    context: &PortContext,
    call: impl Future<Output = Result<T, PortError>>,
) -> Result<T, PortError> {
    context.require_deadline_semantics()?;
    let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let started = tokio::time::Instant::now();
    let timeout = || {
        PortError::timeout(
            "test_utils.translation_deadline",
            "translation fixture provider exceeded its call deadline",
        )
    };
    let result = tokio::time::timeout(budget, call)
        .await
        .map_err(|_| timeout())?;
    // Even a synchronously blocking provider that returns Ready after its
    // deadline cannot be treated as a successful fixture response.
    if started.elapsed() > budget {
        return Err(timeout());
    }
    result
}

fn checked_descriptor(
    provider: &dyn TranslationTargetProvider,
) -> TranslationTargetProviderDescriptor {
    let descriptor = provider.descriptor();
    assert!(
        descriptor.validate().is_ok(),
        "invalid Translation provider descriptor"
    );
    descriptor
}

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
    compare_change_replay(provider, context).await.map(|_| ())
}

/// Additionally assert both walks against the caller-owned ordered journal
/// facts. Two equally wrong walks could otherwise omit/duplicate the same
/// event. The expected facts (including any intentional repeats) are the
/// owner's ground truth; no cursor format or module schema is assumed.
pub async fn assert_change_cursor_replay_exact(
    provider: &dyn TranslationTargetProvider,
    context: PortContext,
    expected: &[TranslationTargetChange],
) -> Result<(), PortError> {
    assert!(
        expected.len() >= 2,
        "fixture must expect multiple change facts"
    );
    let observed = compare_change_replay(provider, context).await?;
    assert!(
        observed.as_slice() == expected,
        "replay differs from the caller-supplied ordered journal"
    );
    Ok(())
}

async fn compare_change_replay(
    provider: &dyn TranslationTargetProvider,
    context: PortContext,
) -> Result<Vec<TranslationTargetChange>, PortError> {
    validate_translation_read_context(&context)?;
    let descriptor = checked_descriptor(provider);
    assert!(
        descriptor
            .capabilities
            .contains(&TranslationTargetCapability::ChangeCursor),
        "fixture does not advertise a change cursor"
    );
    let wide = drain(
        provider,
        &context,
        MAX_TRANSLATION_RESOURCE_PAGE_SIZE,
        &descriptor,
    )
    .await?;
    assert!(
        wide.len() >= 2,
        "fixture must exercise multiple one-row pages"
    );
    let narrow = drain(provider, &context, 1, &descriptor).await?;
    assert!(
        narrow == wide,
        "replay dropped, duplicated or reordered changes"
    );
    Ok(wide)
}

async fn drain(
    provider: &dyn TranslationTargetProvider,
    context: &PortContext,
    limit: u16,
    descriptor: &TranslationTargetProviderDescriptor,
) -> Result<Vec<TranslationTargetChange>, PortError> {
    let mut after: Option<OpaqueCursor> = None;
    let mut seen = BTreeSet::new();
    let mut changes = Vec::new();

    // Permit sparse advancing pages but fail fast on cycles or an unbounded feed.
    for _ in 0..400 {
        let page = bounded_port_call(
            context,
            provider.read_changes(
                context.clone(),
                TranslationTargetChangesRequest {
                    after: after.clone(),
                    limit,
                },
            ),
        )
        .await?;
        assert!(
            page.changes.len() <= usize::from(limit),
            "provider exceeded the requested change page size"
        );
        let advance = page.next_cursor.filter(|next| Some(next) != after.as_ref());
        if !page.changes.is_empty() {
            assert!(
                advance.is_some(),
                "a non-empty change page must advance the checkpoint"
            );
        }
        for change in page.changes {
            assert!(
                change.identity.owner_slug == descriptor.owner_slug,
                "unexpected change owner"
            );
            assert!(
                change.identity.resource_kind == descriptor.resource_kind,
                "unexpected change resource kind"
            );
            changes.push(change);
        }

        let Some(next) = advance else {
            return Ok(changes);
        };
        assert!(
            seen.insert(next.as_str().to_owned()),
            "change cursor cycled"
        );
        after = Some(next);
    }
    panic!("change cursor did not drain within the fixture page bound");
}

/// Check that an owner which trims text measures Unicode characters after
/// trimming and rejects an overlong field in both validation and apply.
/// Supply a patch that is otherwise valid and an apply-capable test context
/// with an idempotency key reserved for the rejected patch. Probe strings
/// are bounded to 2 MiB; this is a fixture resource limit, not owner policy.
pub async fn assert_trimmed_patch_text_bounds(
    provider: &dyn TranslationTargetProvider,
    context: PortContext,
    mut patch: TranslationPatchRequest,
    field_key: &str,
    max_characters: usize,
    required: bool,
) -> Result<(), PortError> {
    validate_translation_apply_context(&context)?;
    let descriptor = checked_descriptor(provider);
    assert!(
        descriptor
            .capabilities
            .contains(&TranslationTargetCapability::ValidatePatch)
            && descriptor
                .capabilities
                .contains(&TranslationTargetCapability::ApplyPatch),
        "fixture does not advertise validation and apply"
    );
    assert!(
        patch.identity.owner_slug == descriptor.owner_slug
            && patch.identity.resource_kind == descriptor.resource_kind,
        "patch identity does not match the fixture provider"
    );
    assert!(patch.validate().is_ok(), "invalid fixture patch request");
    assert!(
        !required || max_characters > 0,
        "required field cannot have a zero character limit"
    );
    let over_limit = max_characters
        .checked_add(1)
        .expect("fixture character limit overflow");
    assert!(
        over_limit
            .checked_mul("é".len())
            .and_then(|bytes| bytes.checked_add(4))
            .is_some_and(|bytes| bytes <= MAX_BOUNDARY_PROBE_BYTES),
        "fixture character probe exceeds byte budget"
    );
    let index = patch
        .fields
        .iter()
        .position(|field| field.key.as_str() == field_key)
        .expect("patch must include the field under test");
    patch.fields[index].value = format!("  {}  ", "é".repeat(max_characters));
    let boundary = bounded_port_call(
        &context,
        provider.validate_patch(context.clone(), patch.clone()),
    )
    .await?;
    assert!(
        boundary.validate().is_ok(),
        "invalid boundary validation evidence"
    );
    assert!(
        boundary.accepted,
        "padded value at the Unicode character limit was rejected"
    );

    patch.fields[index].value = "  ".to_string();
    let blank = bounded_port_call(
        &context,
        provider.validate_patch(context.clone(), patch.clone()),
    )
    .await?;
    assert!(
        blank.validate().is_ok(),
        "invalid blank validation evidence"
    );
    assert_eq!(
        blank.accepted, !required,
        "blank value was handled incorrectly"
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
            "missing required-field error evidence"
        );
    }

    patch.fields[index].value = "é".repeat(over_limit);
    let too_long = bounded_port_call(
        &context,
        provider.validate_patch(context.clone(), patch.clone()),
    )
    .await?;
    assert!(
        too_long.validate().is_ok(),
        "invalid overlong validation evidence"
    );
    assert!(!too_long.accepted, "overlong value passed validation");
    assert!(
        too_long.issues.iter().any(|issue| {
            issue.code == "target_value_too_long"
                && issue.severity == TranslationPatchIssueSeverity::Error
                && issue
                    .field
                    .as_ref()
                    .is_some_and(|key| key.as_str() == field_key)
        }),
        "missing overlong-field error evidence"
    );
    let Err(error) =
        bounded_port_call(&context, provider.apply_patch(context.clone(), patch)).await
    else {
        panic!("overlong value must not be persisted");
    };
    assert_eq!(error.kind, PortErrorKind::Validation);
    assert!(
        !error.retryable,
        "apply validation rejection must not be retryable"
    );
    assert!(
        error.code == "target_value_too_long"
            || error
                .message
                .split(|character: char| !character.is_ascii_alphanumeric()
                    && !matches!(character, '_' | '.' | '-'))
                .any(|token| token == "target_value_too_long"),
        "apply did not identify the overlong value"
    );
    Ok(())
}

/// Check canonical progress invariants and the exact facts seeded by the
/// independent caller. Cursor identity is opaque and compared only as
/// supplied; no owner-specific counters or schema are assumed.
pub async fn assert_progress_facts(
    provider: &dyn TranslationTargetProvider,
    context: PortContext,
    request: TranslationTargetProgressRequest,
    expected: &TranslationTargetProgressFacts,
) -> Result<(), PortError> {
    validate_translation_read_context(&context)?;
    let descriptor = checked_descriptor(provider);
    assert!(
        descriptor
            .capabilities
            .contains(&TranslationTargetCapability::AggregateProgress),
        "fixture does not advertise progress"
    );
    assert!(
        request.validate().is_ok(),
        "invalid fixture progress request"
    );
    assert!(
        expected.validate().is_ok(),
        "invalid expected progress facts"
    );
    let actual =
        bounded_port_call(&context, provider.read_progress(context.clone(), request)).await?;
    assert!(
        actual.validate().is_ok(),
        "provider returned invalid progress facts"
    );
    assert!(
        &actual == expected,
        "progress differs from the caller-supplied facts"
    );
    Ok(())
}
