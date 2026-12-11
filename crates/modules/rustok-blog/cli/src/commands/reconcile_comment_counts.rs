use rustok_blog::services::{BlogCommentProjectionHandler, MAX_COMMENT_COUNT_RECONCILIATION_BATCH};
use rustok_cli_core::{CliCoreError, CliCoreResult, CommandOutcome, CommandRequest};
use rustok_runtime::RuntimeComposition;
use uuid::Uuid;

use super::options::{parse_limit, parse_optional_tenant_id};
use crate::runtime::{comments_thread_port, owner_resources};

const RECONCILIATION_DEFAULT_LIMIT: u32 = 100;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReconcileCommentCountsOptions {
    pub tenant_id: Uuid,
    pub after_post_id: Option<Uuid>,
    pub limit: u32,
}

pub fn parse_reconcile_comment_counts_options(
    request: &CommandRequest,
) -> CliCoreResult<ReconcileCommentCountsOptions> {
    let Some(options) = request
        .args
        .get("options")
        .and_then(serde_json::Value::as_object)
    else {
        return Err(CliCoreError::InvalidInput {
            message: "blog reconcile-comment-counts expects normalized command options".to_string(),
        });
    };

    let tenant_id =
        parse_optional_tenant_id(options)?.ok_or_else(|| CliCoreError::InvalidInput {
            message: "blog reconcile-comment-counts requires --tenant-id".to_string(),
        })?;
    let after_post_id = match options
        .get("after_post_id")
        .or_else(|| options.get("after-post-id"))
    {
        None => None,
        Some(value) => {
            let raw = value.as_str().ok_or_else(|| CliCoreError::InvalidInput {
                message: "--after-post-id must be a UUID string".to_string(),
            })?;
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(CliCoreError::InvalidInput {
                    message: "--after-post-id cannot be empty".to_string(),
                });
            }
            let id = Uuid::parse_str(trimmed).map_err(|_| CliCoreError::InvalidInput {
                message: format!("--after-post-id '{trimmed}' must be a valid UUID"),
            })?;
            if id.is_nil() {
                return Err(CliCoreError::InvalidInput {
                    message: "--after-post-id cannot be nil UUID".to_string(),
                });
            }
            Some(id)
        }
    };
    let limit = parse_limit(
        options,
        RECONCILIATION_DEFAULT_LIMIT,
        MAX_COMMENT_COUNT_RECONCILIATION_BATCH,
    )?;

    Ok(ReconcileCommentCountsOptions {
        tenant_id,
        after_post_id,
        limit,
    })
}

pub(crate) async fn execute(
    runtime: &RuntimeComposition,
    request: CommandRequest,
) -> CliCoreResult<CommandOutcome> {
    let options = parse_reconcile_comment_counts_options(&request)?;
    let (db, events) = owner_resources(runtime, !request.dry_run).await?;
    let comments_port = comments_thread_port(runtime)?;
    let handler = BlogCommentProjectionHandler::new(db, events, Some(comments_port));
    let report = handler
        .reconcile_comment_counts(
            options.tenant_id,
            options.after_post_id,
            options.limit,
            request.dry_run,
        )
        .await
        .map_err(|error| CliCoreError::CommandFailed {
            message: format!(
                "Blog comment count reconciliation failed for tenant {}: {error}",
                options.tenant_id
            ),
        })?;

    let message = if request.dry_run {
        format!(
            "DRY RUN: scanned {} Blog posts; {} comment counts differ for tenant {}",
            report.scanned, report.would_change, options.tenant_id
        )
    } else {
        format!(
            "Reconciled {} of {} Blog comment counts for tenant {}",
            report.updated, report.scanned, options.tenant_id
        )
    };

    Ok(
        CommandOutcome::success(message).with_data(serde_json::json!({
            "dry_run": request.dry_run,
            "tenant_id": options.tenant_id.to_string(),
            "scanned": report.scanned,
            "would_change": report.would_change,
            "updated": report.updated,
            "changes": report.changes,
            "next_after_post_id": report.next_after_post_id.map(|id| id.to_string()),
        })),
    )
}
