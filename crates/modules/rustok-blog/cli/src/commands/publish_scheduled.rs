use rustok_blog::PostService;
use rustok_cli_core::{CliCoreError, CliCoreResult, CommandOutcome, CommandRequest};
use rustok_runtime::RuntimeComposition;
use uuid::Uuid;

use super::options::{parse_limit, parse_optional_tenant_id};
use crate::runtime::owner_resources;

const SCHEDULED_PUBLISH_DEFAULT_LIMIT: u32 = 100;
const SCHEDULED_PUBLISH_MAX_LIMIT: u32 = 200;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublishScheduledOptions {
    pub tenant_id: Option<Uuid>,
    pub limit: u32,
}

pub fn parse_publish_scheduled_options(
    request: &CommandRequest,
) -> CliCoreResult<PublishScheduledOptions> {
    let Some(options) = request
        .args
        .get("options")
        .and_then(serde_json::Value::as_object)
    else {
        return Err(CliCoreError::InvalidInput {
            message: "blog publish-scheduled expects normalized command options".to_string(),
        });
    };

    let tenant_id = parse_optional_tenant_id(options)?;
    let limit = parse_limit(
        options,
        SCHEDULED_PUBLISH_DEFAULT_LIMIT,
        SCHEDULED_PUBLISH_MAX_LIMIT,
    )?;

    Ok(PublishScheduledOptions { tenant_id, limit })
}

pub(crate) async fn execute(
    runtime: &RuntimeComposition,
    request: CommandRequest,
) -> CliCoreResult<CommandOutcome> {
    let options = parse_publish_scheduled_options(&request)?;
    let (db, events) = owner_resources(runtime, !request.dry_run).await?;
    let service = PostService::new(db, events);

    if request.dry_run {
        let due_count =
            match options.tenant_id {
                Some(tenant_id) => {
                    service
                        .count_due_scheduled_posts(tenant_id)
                        .await
                        .map_err(|error| CliCoreError::CommandFailed {
                            message: format!("failed to count due scheduled posts: {error}"),
                        })?
                }
                None => {
                    let tenants = service
                        .list_tenants_with_due_scheduled_posts()
                        .await
                        .map_err(|error| CliCoreError::CommandFailed {
                            message: format!("failed to discover tenants with due posts: {error}"),
                        })?;
                    let mut total = 0u64;
                    for tenant_id in tenants {
                        total += service.count_due_scheduled_posts(tenant_id).await.map_err(
                            |error| CliCoreError::CommandFailed {
                                message: format!("failed to count due scheduled posts: {error}"),
                            },
                        )?;
                    }
                    total
                }
            };

        let message = match options.tenant_id {
            Some(tenant_id) => {
                format!(
                    "DRY RUN: {due_count} scheduled posts due for publishing for tenant {tenant_id}"
                )
            }
            None => format!(
                "DRY RUN: {due_count} scheduled posts due for publishing across all tenants"
            ),
        };

        return Ok(
            CommandOutcome::success(message).with_data(serde_json::json!({
                "dry_run": true,
                "due_count": due_count,
                "tenant_id": options.tenant_id.map(|id| id.to_string()),
            })),
        );
    }

    let tenants = match options.tenant_id {
        Some(tenant_id) => vec![tenant_id],
        None => service
            .list_tenants_with_due_scheduled_posts()
            .await
            .map_err(|error| CliCoreError::CommandFailed {
                message: format!("failed to discover tenants with due posts: {error}"),
            })?,
    };
    let mut published_ids = Vec::new();
    let mut remaining = options.limit;
    let mut processed_tenants = 0;
    let mut unconfirmed_attempts = 0u64;
    let mut interruption = None;
    for tenant_id in tenants {
        if remaining == 0 {
            break;
        }
        processed_tenants += 1;
        match service.publish_scheduled_posts(tenant_id, remaining).await {
            Ok(report) => {
                let attempted = report.published_ids.len() as u64 + report.unconfirmed_attempts;
                remaining = remaining.saturating_sub(attempted as u32);
                published_ids.extend(report.published_ids);
                unconfirmed_attempts += report.unconfirmed_attempts;
                if let Some(error) = report.interruption {
                    interruption = Some(format!("tenant {tenant_id}: {error}"));
                    break;
                }
            }
            Err(error) => {
                interruption = Some(format!("tenant {tenant_id}: {error}"));
                break;
            }
        }
    }

    Ok(publication_outcome(
        options.tenant_id,
        published_ids,
        unconfirmed_attempts,
        processed_tenants,
        interruption,
    ))
}

fn publication_outcome(
    tenant_id: Option<Uuid>,
    published_ids: Vec<Uuid>,
    unconfirmed_attempts: u64,
    processed_tenants: usize,
    interruption: Option<String>,
) -> CommandOutcome {
    let mut message = match tenant_id {
        Some(tenant_id) => format!(
            "Published {} scheduled posts for tenant {tenant_id}",
            published_ids.len()
        ),
        None => format!(
            "Published {} scheduled posts across {processed_tenants} tenants",
            published_ids.len()
        ),
    };
    if unconfirmed_attempts > 0 {
        message.push_str(&format!("; {unconfirmed_attempts} unconfirmed publication attempts"));
    }
    if let Some(error) = &interruption {
        message.push_str(&format!("; publication pass interrupted: {error}"));
    }
    let exit_code = if unconfirmed_attempts == 0 && interruption.is_none() {
        0
    } else {
        1
    };
    CommandOutcome::new(
        exit_code,
        message,
        serde_json::json!({
            "dry_run": false,
            "unconfirmed_attempts": unconfirmed_attempts,
            "processed_tenants": processed_tenants,
            "interruption": interruption,
            "published_count": published_ids.len(),
            "published_post_ids": published_ids,
            "tenant_id": tenant_id,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_publication_preserves_committed_ids_and_reports_failure() {
        let id = Uuid::new_v4();
        let outcome =
            publication_outcome(None, vec![id], 1, 2, Some("database unavailable".into()));
        assert!(!outcome.is_success());
        assert_eq!(outcome.data["published_count"], 1);
        assert_eq!(outcome.data["published_post_ids"], serde_json::json!([id]));
        assert_eq!(outcome.data["processed_tenants"], 2);
        assert_eq!(outcome.data["unconfirmed_attempts"], 1);
        assert_eq!(outcome.data["interruption"], "database unavailable");
        assert!(outcome.message.contains("interrupted"));
    }

    #[test]
    fn fully_confirmed_pass_retains_success_and_empty_pass_is_valid() {
        let tenant = Uuid::new_v4();
        let outcome = publication_outcome(Some(tenant), vec![], 0, 1, None);
        assert!(outcome.is_success());
        assert_eq!(outcome.data["tenant_id"], serde_json::json!(tenant));
        assert_eq!(outcome.data["published_count"], 0);
        assert!(outcome.data["interruption"].is_null());
    }
}
