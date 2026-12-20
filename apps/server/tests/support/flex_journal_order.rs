use std::{error::Error, io, time::Duration};

use rustok_api::PortContext;
use rustok_translation_targets::{TranslationTargetChangesRequest, TranslationTargetProvider};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, TransactionTrait};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub async fn assert_flex_value_journal_commit_order(
    database: &DatabaseConnection,
    provider: &dyn TranslationTargetProvider,
    context: PortContext,
    bump: impl Fn(Uuid) -> Statement,
) -> TestResult<()> {
    tokio::time::timeout(
        Duration::from_secs(30),
        verify_commit_order(database, provider, context, bump),
    )
    .await
    .map_err(|_| io::Error::other("Flex value journal commit-order evidence timed out"))?
}

async fn verify_commit_order(
    database: &DatabaseConnection,
    provider: &dyn TranslationTargetProvider,
    context: PortContext,
    bump: impl Fn(Uuid) -> Statement,
) -> TestResult<()> {
    let ordering = flex::migrations::migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20261219_000003_order_flex_value_translation_change_commits"
        })
        .ok_or_else(|| io::Error::other("Flex value journal ordering migration is missing"))?;
    let manager = SchemaManager::new(database);
    let poll = |after| {
        provider.read_changes(
            context.clone(),
            TranslationTargetChangesRequest { after, limit: 10 },
        )
    };

    ordering.down(&manager).await?;
    database.execute_raw(bump(Uuid::new_v4())).await?;
    let legacy = poll(None).await?;
    if legacy.changes.len() != 1 {
        return Err(io::Error::other(format!("unexpected legacy Flex journal: {legacy:?}")).into());
    }
    let legacy_cursor = legacy
        .next_cursor
        .ok_or_else(|| io::Error::other("legacy Flex journal cursor is missing"))?;
    ordering.up(&manager).await?;
    let after_upgrade = poll(Some(legacy_cursor.clone())).await?;
    if !after_upgrade.changes.is_empty()
        || after_upgrade.next_cursor.as_ref() != Some(&legacy_cursor)
    {
        return Err(io::Error::other(format!(
            "Flex journal migration changed an issued cursor: {after_upgrade:?}"
        ))
        .into());
    }

    let first = database.begin().await?;
    let first_id = Uuid::new_v4();
    first.execute_raw(bump(first_id)).await?;
    // The existing value journals coalesce repeat writes to one identity in
    // the same transaction. The deferred trigger must not publish twice.
    first.execute_raw(bump(first_id)).await?;
    let second = database.begin().await?;
    let second_id = Uuid::new_v4();
    second.execute_raw(bump(second_id)).await?;
    second.commit().await?;
    let first_page = poll(Some(legacy_cursor)).await?;
    if first_page.changes.len() != 1
        || first_page.changes[0].identity.resource_id.as_str() != second_id.to_string()
    {
        return Err(io::Error::other(format!(
            "unexpected first committed Flex value: {first_page:?}"
        ))
        .into());
    }
    let cursor = first_page
        .next_cursor
        .ok_or_else(|| io::Error::other("committed Flex value did not advance the cursor"))?;

    first.commit().await?;
    let second_page = poll(Some(cursor.clone())).await?;
    if second_page.changes.len() != 1
        || second_page.changes[0].identity.resource_id.as_str() != first_id.to_string()
        || second_page
            .next_cursor
            .as_ref()
            .is_none_or(|next| next == &cursor)
    {
        return Err(io::Error::other(format!(
            "Flex journal lost or duplicated the earlier reservation committed last: {second_page:?}"
        )).into());
    }
    Ok(())
}
