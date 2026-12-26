use rustok_blog::{PostService, ScheduledPublishCursor};
use rustok_cli_core::{CliCoreError, CliCoreResult, CommandOutcome, CommandRequest};
use rustok_runtime::RuntimeComposition;
use uuid::Uuid;

use super::options::{parse_limit, parse_optional_tenant_id};
use crate::runtime::owner_resources;

const SCHEDULED_PUBLISH_DEFAULT_LIMIT: u32 = 100;
const SCHEDULED_PUBLISH_MAX_LIMIT: u32 = 200;

/// Tenant to resume, followed by its exclusive post continuation, if any.
/// The opaque CLI token is a fairness hint, not a durable acknowledgement.
pub type PublishScheduledContinuation = (Uuid, Option<ScheduledPublishCursor>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublishScheduledOptions {
    pub tenant_id: Option<Uuid>,
    pub limit: u32,
    pub cursor: Option<PublishScheduledContinuation>,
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

    let scoped_cursor = options.get("cursor").map(parse_cursor).transpose()?;
    let cursor = scoped_cursor.map(|(_, cursor)| cursor);
    if request.dry_run && cursor.is_some() {
        return Err(CliCoreError::InvalidInput {
            message: "--cursor is not supported with --dry-run; dry-run counts all due posts"
                .into(),
        });
    }
    if scoped_cursor.is_some_and(|(scope, _)| scope != tenant_id) {
        return Err(CliCoreError::InvalidInput {
            message: "--cursor requires the same tenant scope as the original invocation".into(),
        });
    }
    Ok(PublishScheduledOptions {
        tenant_id,
        limit,
        cursor,
    })
}

// Bind the original scope to the position: accidentally omitting --tenant-id
// when resuming a tenant-only sweep must not turn it into an all-tenant write.
type ScopedContinuation = (Option<Uuid>, PublishScheduledContinuation);

fn parse_cursor(value: &serde_json::Value) -> CliCoreResult<ScopedContinuation> {
    let invalid = || CliCoreError::InvalidInput {
        message: "--cursor must be a valid next_cursor token returned by blog publish-scheduled"
            .into(),
    };
    let token = value
        .as_str()
        .filter(|s| s.len() <= 512)
        .ok_or_else(invalid)?;
    let (scope, (tenant, after)): ScopedContinuation =
        serde_json::from_str(token).map_err(|_| invalid())?;
    if tenant.is_nil()
        || scope.is_some_and(|id| id != tenant)
        || after.is_some_and(|(_, id)| id.is_nil())
    {
        return Err(invalid());
    }
    Ok((scope, (tenant, after)))
}

fn continuation_token(scope: Option<Uuid>, cursor: PublishScheduledContinuation) -> String {
    serde_json::json!((scope, cursor)).to_string()
}

pub(crate) async fn execute(
    runtime: &RuntimeComposition,
    request: CommandRequest,
) -> CliCoreResult<CommandOutcome> {
    let options = parse_publish_scheduled_options(&request)?;
    let (db, events) = owner_resources(runtime, !request.dry_run).await?;
    let service = PostService::new(db, events);

    if request.dry_run {
        let due_count = match options.tenant_id {
            Some(tenant_id) => service
                .count_due_scheduled_posts(super::options::storage_scope(tenant_id)?)
                .await
                .map_err(|error| CliCoreError::CommandFailed {
                    message: format!("failed to count due scheduled posts: {error}"),
                })?,
            None => {
                let tenants = service.scheduled_post_scopes().await.map_err(|error| {
                    CliCoreError::CommandFailed {
                        message: format!("failed to discover tenants with due posts: {error}"),
                    }
                })?;
                let mut total = 0u64;
                for storage in tenants {
                    total += service
                        .count_due_scheduled_posts(storage)
                        .await
                        .map_err(|error| CliCoreError::CommandFailed {
                            message: format!("failed to count due scheduled posts: {error}"),
                        })?;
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

    let admission = runtime
        .require_host()
        .map_err(|error| CliCoreError::CommandFailed {
            message: format!("blog CLI requires a database runtime: {error}"),
        })?
        .shared_get::<rustok_blog::services::SharedScheduledPublishAdmission>()
        .ok_or_else(|| CliCoreError::CommandFailed {
            message: "blog scheduled publishing requires host transaction admission".into(),
        })?;
    let service = service.with_scheduled_publish_admission(admission);

    let tenants = match options.tenant_id {
        Some(tenant_id) => vec![tenant_id],
        None => service
            .scheduled_post_scopes()
            .await
            .map(|scopes| {
                scopes
                    .into_iter()
                    .map(rustok_blog::StorageScope::for_adapter)
                    .collect()
            })
            .map_err(|error| CliCoreError::CommandFailed {
                message: format!("failed to discover tenants with due posts: {error}"),
            })?,
    };
    let mut published_ids = Vec::new();
    let mut next_cursor = None;
    let mut remaining = options.limit;
    let mut processed_tenants = 0;
    let mut unconfirmed_attempts = 0u64;
    let mut interruption = None;
    for tenant_id in tenants {
        // Tenant discovery is ordered by UUID. Deleted or no-longer-due
        // cursor tenants must not prevent later tenants from being reached.
        if options.cursor.is_some_and(|(resume, _)| tenant_id < resume) {
            continue;
        }
        let after = options.cursor.and_then(
            |(resume, after)| {
                if resume == tenant_id { after } else { None }
            },
        );
        if remaining == 0 {
            next_cursor = Some((tenant_id, after));
            break;
        }
        processed_tenants += 1;
        match service
            .publish_scheduled_posts_after(
                super::options::storage_scope(tenant_id)?,
                remaining,
                after,
            )
            .await
        {
            Ok((report, continuation)) => {
                let attempted = report.published_ids.len() as u64 + report.unconfirmed_attempts;
                remaining = remaining.saturating_sub(attempted as u32);
                published_ids.extend(report.published_ids);
                unconfirmed_attempts += report.unconfirmed_attempts;
                if let Some(error) = report.interruption {
                    interruption = Some(format!("tenant {tenant_id}: {error}"));
                    next_cursor = Some((tenant_id, continuation));
                    break;
                }
                if let Some(continuation) = continuation {
                    next_cursor = Some((tenant_id, Some(continuation)));
                    break;
                }
            }
            Err(error) => {
                next_cursor = Some((tenant_id, after));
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
        next_cursor,
    ))
}

fn publication_outcome(
    tenant_id: Option<Uuid>,
    published_ids: Vec<Uuid>,
    unconfirmed_attempts: u64,
    processed_tenants: usize,
    interruption: Option<String>,
    next_cursor: Option<PublishScheduledContinuation>,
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
        message.push_str(&format!(
            "; {unconfirmed_attempts} unconfirmed publication attempts"
        ));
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
            "next_cursor": next_cursor.map(|cursor| continuation_token(tenant_id, cursor)),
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
        let outcome = publication_outcome(
            None,
            vec![id],
            1,
            2,
            Some("database unavailable".into()),
            Some((id, None)),
        );
        assert!(!outcome.is_success());
        assert_eq!(outcome.data["published_count"], 1);
        assert_eq!(outcome.data["published_post_ids"], serde_json::json!([id]));
        assert_eq!(outcome.data["processed_tenants"], 2);
        assert_eq!(outcome.data["unconfirmed_attempts"], 1);
        assert_eq!(outcome.data["interruption"], "database unavailable");
        assert_eq!(
            parse_cursor(&outcome.data["next_cursor"]).unwrap(),
            (None, (id, None))
        );
        assert!(outcome.message.contains("interrupted"));
    }

    #[test]
    fn fully_confirmed_pass_retains_success_and_empty_pass_is_valid() {
        let tenant = Uuid::new_v4();
        let outcome = publication_outcome(Some(tenant), vec![], 0, 1, None, None);
        assert!(outcome.is_success());
        assert_eq!(outcome.data["tenant_id"], serde_json::json!(tenant));
        assert_eq!(outcome.data["published_count"], 0);
        assert!(outcome.data["interruption"].is_null());
        assert!(outcome.data["next_cursor"].is_null());
    }
}

#[cfg(test)]
mod continuation_tests {
    use super::*;

    #[test]
    fn continuation_round_trips_and_rejects_other_tenant_or_dry_run() {
        let tenant = Uuid::new_v4();
        let post = Uuid::new_v4();
        let token =
            serde_json::json!([tenant, [tenant, ["2026-12-01T12:00:00+00:00", post]]]).to_string();
        let mut request = CommandRequest {
            namespace: "blog".into(),
            name: "publish-scheduled".into(),
            args: serde_json::json!({"options": {"tenant_id": tenant, "cursor": token}}),
            dry_run: false,
        };
        let cursor = parse_publish_scheduled_options(&request)
            .unwrap()
            .cursor
            .unwrap();
        assert_eq!(cursor.0, tenant);
        assert_eq!(cursor.1.unwrap().1, post);
        let encoded = serde_json::json!(continuation_token(Some(tenant), cursor));
        assert_eq!(parse_cursor(&encoded).unwrap(), (Some(tenant), cursor));
        request.dry_run = true;
        assert!(parse_publish_scheduled_options(&request).is_err());
        request.dry_run = false;
        request.args["options"]["tenant_id"] = serde_json::json!(Uuid::new_v4());
        assert!(parse_publish_scheduled_options(&request).is_err());
        request.args["options"]
            .as_object_mut()
            .unwrap()
            .remove("tenant_id");
        assert!(parse_publish_scheduled_options(&request).is_err());
        request.args["options"]["cursor"] = serde_json::json!(continuation_token(None, cursor));
        assert!(parse_publish_scheduled_options(&request).is_ok());
        request.args["options"]["tenant_id"] = serde_json::json!(tenant);
        assert!(parse_publish_scheduled_options(&request).is_err());
        let invalid_tokens = [
            serde_json::json!(true),
            serde_json::json!("invalid"),
            serde_json::json!("x".repeat(513)),
            serde_json::json!(serde_json::json!([null, [Uuid::nil(), null]]).to_string()),
            serde_json::json!(
                serde_json::json!([tenant, [tenant, ["2026-12-01T12:00:00+00:00", Uuid::nil()]]])
                    .to_string()
            ),
        ];
        for invalid in invalid_tokens {
            assert!(parse_cursor(&invalid).is_err());
        }
    }
}
