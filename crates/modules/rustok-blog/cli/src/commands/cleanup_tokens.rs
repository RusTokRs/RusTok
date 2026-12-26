use rustok_blog::{BlogResult, PreviewTokenService, services::MAX_PREVIEW_TOKEN_CLEANUP_BATCH};
use rustok_cli_core::{CliCoreError, CliCoreResult, CommandOutcome, CommandRequest};
use rustok_runtime::RuntimeComposition;
use uuid::Uuid;

use super::options::{parse_limit, parse_optional_tenant_id};
use crate::runtime::owner_resources;

const CLEANUP_TOKENS_DEFAULT_LIMIT: u32 = 100;
const CLEANUP_TOKENS_MAX_LIMIT: u32 = 1_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CleanupTokensOptions {
    pub tenant_id: Option<Uuid>,
    pub limit: u32,
}

pub fn parse_cleanup_tokens_options(
    request: &CommandRequest,
) -> CliCoreResult<CleanupTokensOptions> {
    let Some(options) = request
        .args
        .get("options")
        .and_then(serde_json::Value::as_object)
    else {
        return Err(CliCoreError::InvalidInput {
            message: "blog cleanup-tokens expects normalized command options".to_string(),
        });
    };

    let tenant_id = parse_optional_tenant_id(options)?;
    let limit = parse_limit(
        options,
        CLEANUP_TOKENS_DEFAULT_LIMIT,
        CLEANUP_TOKENS_MAX_LIMIT,
    )?;

    Ok(CleanupTokensOptions { tenant_id, limit })
}

pub(crate) async fn execute(
    runtime: &RuntimeComposition,
    request: CommandRequest,
) -> CliCoreResult<CommandOutcome> {
    let options = parse_cleanup_tokens_options(&request)?;
    let (db, events) = owner_resources(runtime, false).await?;
    let service = PreviewTokenService::new(db, events);

    if request.dry_run {
        let expired_count = match options.tenant_id {
            Some(tenant_id) => service
                .count_expired(super::options::storage_scope(tenant_id)?)
                .await
                .map_err(|error| CliCoreError::CommandFailed {
                    message: format!("failed to count expired tokens: {error}"),
                })?,
            None => {
                let tenants = service.expired_token_scopes().await.map_err(|error| {
                    CliCoreError::CommandFailed {
                        message: format!("failed to list tenants with expired tokens: {error}"),
                    }
                })?;
                let mut total = 0u64;
                for storage in tenants {
                    total += service.count_expired(storage).await.map_err(|error| {
                        CliCoreError::CommandFailed {
                            message: format!("failed to count expired tokens: {error}"),
                        }
                    })?;
                }
                total
            }
        };

        let message = match options.tenant_id {
            Some(tenant_id) => {
                format!(
                    "DRY RUN: {expired_count} expired preview tokens found for tenant {tenant_id}"
                )
            }
            None => {
                format!("DRY RUN: {expired_count} expired preview tokens found across all tenants")
            }
        };

        return Ok(
            CommandOutcome::success(message).with_data(serde_json::json!({
                "dry_run": true,
                "expired_count": expired_count,
                "tenant_id": options.tenant_id.map(|id| id.to_string()),
            })),
        );
    }

    let tenants = match options.tenant_id {
        Some(tenant_id) => vec![tenant_id],
        None => service
            .expired_token_scopes()
            .await
            .map(|scopes| {
                scopes
                    .into_iter()
                    .map(rustok_blog::StorageScope::for_adapter)
                    .collect()
            })
            .map_err(|error| CliCoreError::CommandFailed {
                message: format!("failed to list tenants with expired tokens: {error}"),
            })?,
    };

    Ok(cleanup_tenants(options, tenants, |tenant_id, limit| {
        let service = &service;
        async move {
            service
                .cleanup_expired(rustok_blog::StorageScope::try_from(tenant_id)?, limit)
                .await
        }
    })
    .await)
}

async fn cleanup_tenants<F, Fut>(
    options: CleanupTokensOptions,
    tenants: Vec<Uuid>,
    mut cleanup: F,
) -> CommandOutcome
where
    F: FnMut(Uuid, u32) -> Fut,
    Fut: std::future::Future<Output = BlogResult<u64>>,
{
    let mut deleted_count = 0u64;
    let mut remaining = u64::from(options.limit);
    let mut interruption = None;
    'tenants: for tenant_id in tenants {
        while remaining > 0 {
            let batch = remaining.min(u64::from(MAX_PREVIEW_TOKEN_CLEANUP_BATCH)) as u32;
            match cleanup(tenant_id, batch).await {
                Ok(deleted) if deleted <= u64::from(batch) => {
                    deleted_count += deleted;
                    remaining -= deleted;
                    // A short batch is not proof of exhaustion under concurrent
                    // cleanup, but ends this tenant's best-effort pass.
                    if deleted < u64::from(batch) {
                        break;
                    }
                }
                Ok(_) => {
                    interruption = Some(format!(
                        "preview token cleanup exceeded its batch bound for tenant {tenant_id}"
                    ));
                    break 'tenants;
                }
                Err(error) => {
                    interruption = Some(format!(
                        "preview token cleanup failed for tenant {tenant_id}: {error}"
                    ));
                    break 'tenants;
                }
            }
        }
        if remaining == 0 {
            break;
        }
    }

    let mut message = match options.tenant_id {
        Some(tenant_id) => {
            format!("Deleted {deleted_count} expired preview tokens for tenant {tenant_id}")
        }
        None => format!("Deleted {deleted_count} expired preview tokens across all tenants"),
    };
    if let Some(error) = &interruption {
        message.push_str(&format!("; cleanup interrupted: {error}"));
    }

    CommandOutcome::new(
        if interruption.is_some() { 1 } else { 0 },
        message,
        serde_json::json!({
            "dry_run": false,
            "deleted_count": deleted_count,
            "tenant_id": options.tenant_id.map(|id| id.to_string()),
            "interruption": interruption,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_blog::BlogError;
    use std::future::ready;

    #[tokio::test]
    async fn large_single_tenant_budget_is_split_into_owner_batches() {
        let tenant = Uuid::new_v4();
        let options = CleanupTokensOptions {
            tenant_id: Some(tenant),
            limit: MAX_PREVIEW_TOKEN_CLEANUP_BATCH + 1,
        };
        let mut calls = Vec::new();
        let outcome = cleanup_tenants(options, vec![tenant], |id, limit| {
            calls.push((id, limit));
            ready(Ok(u64::from(limit)))
        })
        .await;
        assert_eq!(
            calls,
            vec![(tenant, MAX_PREVIEW_TOKEN_CLEANUP_BATCH), (tenant, 1)]
        );
        assert!(outcome.is_success());
        assert_eq!(outcome.data["deleted_count"], options.limit);
        assert!(outcome.data["interruption"].is_null());
    }

    #[tokio::test]
    async fn later_failure_preserves_confirmed_deletions_and_stops_the_pass() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let third = Uuid::new_v4();
        let options = CleanupTokensOptions {
            tenant_id: None,
            limit: 10,
        };
        let mut calls = Vec::new();
        let outcome = cleanup_tenants(options, vec![first, second, third], |id, limit| {
            calls.push((id, limit));
            ready(if id == first {
                Ok(3)
            } else {
                Err(BlogError::validation("fixture cleanup failure"))
            })
        })
        .await;
        assert_eq!(calls, vec![(first, 10), (second, 7)]);
        assert!(!outcome.is_success());
        assert_eq!(outcome.data["deleted_count"], 3);
        assert!(
            outcome.data["interruption"]
                .as_str()
                .unwrap()
                .contains(&second.to_string())
        );
    }

    #[tokio::test]
    async fn short_batches_and_empty_tenants_share_one_budget() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let third = Uuid::new_v4();
        let options = CleanupTokensOptions {
            tenant_id: None,
            limit: 10,
        };
        let mut calls = Vec::new();
        let outcome = cleanup_tenants(options, vec![first, second, third], |id, limit| {
            calls.push((id, limit));
            ready(Ok(if id == first {
                0
            } else if id == second {
                4
            } else {
                u64::from(limit)
            }))
        })
        .await;
        assert_eq!(calls, vec![(first, 10), (second, 10), (third, 6)]);
        assert!(outcome.is_success());
        assert_eq!(outcome.data["deleted_count"], 10);
    }
}
