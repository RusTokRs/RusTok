//! Shared Translation change cursor assertions for owner integration tests.

use std::collections::BTreeSet;

use rustok_api::{PortContext, PortError};
use rustok_translation_targets::{
    MAX_TRANSLATION_RESOURCE_PAGE_SIZE, OpaqueCursor, TranslationTargetCapability,
    TranslationTargetChange, TranslationTargetChangesRequest, TranslationTargetProvider,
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
    let scope = format!("{}/{}", descriptor.owner_slug.as_str(), descriptor.resource_kind.as_str());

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
