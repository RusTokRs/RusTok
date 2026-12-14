//! Index-owned operations shared by HTTP and embedded UI adapters.
use rustok_core::rbac::{Permission, has_effective_permission};
use rustok_index_ports::admin_http::*;
use rustok_runtime::HostRuntimeContext;
use uuid::Uuid;

mod snapshot;

// Built by the native host adapters from authenticated request context, not from wire input.
pub struct IndexAdminActor {
    pub user_id: Uuid,
    pub tenant_id: Uuid,
    pub permissions: Vec<Permission>,
}

// Resolved by the host independently of the authenticated token's tenant.
pub struct IndexAdminTenant {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub default_locale: String,
    pub is_active: bool,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct AdminError(&'static str);

impl AdminError {
    fn new(message: &'static str) -> Self {
        Self(message)
    }
}

/// Host-owned graceful-stop probe for replay; never supplied by a server-function caller.
#[derive(Clone)]
pub struct IndexAdminReplayStop(std::sync::Arc<dyn Fn() -> bool + Send + Sync>);

impl IndexAdminReplayStop {
    pub fn new(is_stopping: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(is_stopping))
    }
}

fn validate_request_scope(
    auth: &IndexAdminActor,
    tenant: &IndexAdminTenant,
) -> Result<(), AdminError> {
    if auth.tenant_id.is_nil()
        || tenant.id.is_nil()
        || auth.user_id.is_nil()
        || auth.tenant_id != tenant.id
        || !tenant.is_active
    {
        tracing::warn!(auth_tenant_id = %auth.tenant_id, resolved_tenant_id = %tenant.id,
            code = "index.admin_invalid_tenant_scope", "Denied Index admin request");
        return Err(AdminError::new("Index admin access is denied"));
    }
    Ok(())
}

fn authorize_bootstrap(auth: &IndexAdminActor) -> Result<bool, AdminError> {
    if !has_effective_permission(&auth.permissions, &Permission::SETTINGS_READ) {
        return Err(AdminError::new("settings:read required to inspect Index"));
    }
    Ok(has_effective_permission(
        &auth.permissions,
        &Permission::MODULES_MANAGE,
    ))
}

fn authorize_operator(
    auth: &IndexAdminActor,
    tenant: &IndexAdminTenant,
) -> Result<crate::IndexJobOperatorAuthority, AdminError> {
    crate::IndexJobOperatorAuthority::authorize(
        tenant.id,
        auth.tenant_id,
        auth.user_id,
        &auth.permissions,
    )
    .map_err(operator_error)
}

fn replay_runtime(
    host: &HostRuntimeContext,
) -> Result<crate::SharedIndexReplayRuntime, AdminError> {
    host.shared_get::<crate::SharedIndexReplayRuntime>()
        .ok_or_else(|| AdminError::new("Index replay runtime is unavailable"))
}

fn operator_context(
    host: &HostRuntimeContext,
    auth: &IndexAdminActor,
    tenant: &IndexAdminTenant,
) -> Result<
    (
        crate::IndexJobOperatorAuthority,
        crate::SharedIndexReplayRuntime,
        uuid::Uuid,
    ),
    AdminError,
> {
    validate_request_scope(auth, tenant)?;
    let authority = authorize_operator(auth, tenant)?;
    let runtime = replay_runtime(host)?;
    Ok((authority, runtime, tenant.id))
}

fn operator_error(error: crate::IndexJobOperatorError) -> AdminError {
    use crate::{IndexJobOperatorError as Operator, IndexJobRecoveryError as Recovery};
    let message = match error {
        Operator::Forbidden => "modules:manage required for Index jobs",
        Operator::Recovery(Recovery::InvalidReason(_) | Recovery::NilJobId) => {
            "Invalid job ID or recovery reason"
        }
        Operator::Replay(crate::IndexReplayRunError::Job(
            crate::IndexReplayJobError::DeadLettered { .. },
        )) => "Replay is dead-lettered; resolve the failure and requeue the original job",
        Operator::Replay(crate::IndexReplayRunError::UnknownSchemaSource(_)) => {
            "No selected replay source owns this schema"
        }
        error => {
            tracing::warn!(%error, "Index job operation failed");
            "Index command result unavailable; refresh status before retrying"
        }
    };
    AdminError::new(message)
}

fn exact_job_id(input: &str) -> Result<uuid::Uuid, AdminError> {
    uuid::Uuid::parse_str(input.trim())
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| AdminError::new("Job ID must be a non-nil UUID"))
}

pub async fn fetch_bootstrap(
    host: &HostRuntimeContext,
    auth: &IndexAdminActor,
    tenant: IndexAdminTenant,
) -> Result<IndexAdminBootstrap, AdminError> {
    validate_request_scope(auth, &tenant)?;
    let can_manage = authorize_bootstrap(auth)?;
    snapshot::read(host, tenant, can_manage)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "Index admin snapshot failed");
            AdminError::new("Index storage snapshot is unavailable")
        })
}

pub async fn trigger_replay(
    host: &HostRuntimeContext,
    auth: &IndexAdminActor,
    tenant: IndexAdminTenant,
    input: TriggerReplayInput,
) -> Result<ReplayActionResult, AdminError> {
    use crate::IndexReplayRunStatus;
    use std::time::Duration;

    let (authority, runtime, tenant_id) = operator_context(host, auth, &tenant)?;
    let stop = host
        .shared_get::<IndexAdminReplayStop>()
        .ok_or_else(|| AdminError::new("Index replay shutdown signal is unavailable"))?;
    if !(1..=i32::MAX as u32).contains(&input.schema_version) {
        return Err(AdminError::new("Invalid Index schema version"));
    }
    let schema = crate::SchemaRef {
        module: crate::ModuleName::new(input.schema_module.trim())
            .map_err(|_| AdminError::new("Invalid Index schema module"))?,
        entity: crate::EntityName::new(input.schema_entity.trim())
            .map_err(|_| AdminError::new("Invalid Index schema entity"))?,
        version: crate::SchemaVersion::new(input.schema_version),
    };
    let worker_id = format!("admin-replay-{}", uuid::Uuid::new_v4().simple());
    let lease_duration = Duration::from_secs(60);
    let request = if let Some(locale) = input.locale {
        let locale = crate::LocaleKey::new(locale)
            .map_err(|_| AdminError::new("Invalid Index replay locale"))?;
        crate::IndexReplayRunRequest::for_locale(
            tenant_id,
            schema,
            locale,
            worker_id,
            100,
            8,
            1,
            lease_duration,
        )
    } else {
        crate::IndexReplayRunRequest::new(tenant_id, schema, worker_id, 100, 8, 1, lease_duration)
    }
    .map_err(|_| AdminError::new("Invalid Index replay request"))?;
    let outcome = runtime
        .run_operator(authority, request, || (stop.0)())
        .await
        .map_err(operator_error)?;
    Ok(ReplayActionResult {
        job_id: outcome.job_id().map(|id| id.to_string()),
        status: match outcome.status() {
            IndexReplayRunStatus::Busy => ReplayActionStatus::Busy,
            IndexReplayRunStatus::AlreadyComplete => ReplayActionStatus::AlreadyComplete,
            IndexReplayRunStatus::Complete => ReplayActionStatus::Complete,
            IndexReplayRunStatus::Cancelled => ReplayActionStatus::Cancelled,
            IndexReplayRunStatus::Yielded => ReplayActionStatus::Yielded,
            IndexReplayRunStatus::RetryScheduled => ReplayActionStatus::RetryScheduled,
            IndexReplayRunStatus::FailedPermanent => ReplayActionStatus::FailedPermanent,
            IndexReplayRunStatus::FailedExhausted => ReplayActionStatus::FailedExhausted,
        },
        retry_after_seconds: outcome.retry_after().map(|delay| delay.as_secs()),
        pages_processed: outcome.pages_processed() as u64,
        mutations_applied: outcome.applied_count() as u64,
    })
}

pub async fn cancel_job(
    host: &HostRuntimeContext,
    auth: &IndexAdminActor,
    tenant: IndexAdminTenant,
    input: CancelJobInput,
) -> Result<CancelActionResult, AdminError> {
    use crate::{IndexReplayCancelOutcome as Cancel, IndexReplayTerminalState as Terminal};

    let (authority, runtime, _) = operator_context(host, auth, &tenant)?;
    let job_id = exact_job_id(&input.job_id)?;
    let outcome = runtime
        .cancel_operator_replay(authority, job_id)
        .await
        .map_err(operator_error)?;
    Ok(CancelActionResult {
        job_id: job_id.to_string(),
        outcome: match outcome {
            Cancel::Requested => CancelActionStatus::Requested,
            Cancel::Cancelled => CancelActionStatus::Cancelled,
            Cancel::AlreadyTerminal(Terminal::Succeeded) => CancelActionStatus::AlreadySucceeded,
            Cancel::AlreadyTerminal(Terminal::Failed) => CancelActionStatus::AlreadyFailed,
            Cancel::AlreadyTerminal(Terminal::Cancelled) => CancelActionStatus::AlreadyCancelled,
            Cancel::NotFound => CancelActionStatus::NotFound,
        },
    })
}

pub async fn retry_job(
    host: &HostRuntimeContext,
    auth: &IndexAdminActor,
    tenant: IndexAdminTenant,
    input: RetryJobInput,
) -> Result<RetryActionResult, AdminError> {
    use crate::IndexJobRequeueOutcome;

    let (authority, runtime, _) = operator_context(host, auth, &tenant)?;
    let job_id = exact_job_id(&input.job_id)?;
    let reason = input.reason.trim();
    let outcome = match input.kind {
        RetryJobKind::Replay => {
            runtime
                .requeue_operator_replay(authority, job_id, reason)
                .await
        }
        RetryJobKind::Reconciliation => {
            runtime
                .requeue_operator_reconciliation(authority, job_id, reason)
                .await
        }
    }
    .map_err(operator_error)?;
    let (outcome, retry_epoch) = match outcome {
        IndexJobRequeueOutcome::Requeued { retry_epoch, .. } => {
            (RetryActionStatus::Requeued, Some(retry_epoch))
        }
        IndexJobRequeueOutcome::NotFound => (RetryActionStatus::NotFound, None),
        IndexJobRequeueOutcome::NotFailed => (RetryActionStatus::NotFailed, None),
        IndexJobRequeueOutcome::ScopeUnavailable => (RetryActionStatus::ScopeUnavailable, None),
    };
    Ok(RetryActionResult {
        job_id: job_id.to_string(),
        outcome,
        retry_epoch,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(permissions: Vec<Permission>) -> (IndexAdminActor, IndexAdminTenant) {
        let tenant_id = Uuid::new_v4();
        let auth = IndexAdminActor {
            user_id: Uuid::new_v4(),
            tenant_id,
            permissions,
        };
        let tenant = IndexAdminTenant {
            id: tenant_id,
            name: "Fixture".into(),
            slug: "fixture".into(),
            default_locale: "en".into(),
            is_active: true,
        };
        (auth, tenant)
    }

    #[test]
    fn native_read_and_operator_permissions_are_separate() {
        let (mut auth, tenant) = scope(vec![Permission::SETTINGS_READ]);
        assert!(validate_request_scope(&auth, &tenant).is_ok());
        assert!(!authorize_bootstrap(&auth).unwrap());
        assert!(authorize_operator(&auth, &tenant).is_err());
        auth.permissions = vec![Permission::MODULES_MANAGE];
        assert!(authorize_bootstrap(&auth).is_err());
        assert!(authorize_operator(&auth, &tenant).is_ok());
        auth.permissions.push(Permission::SETTINGS_READ);
        assert!(authorize_bootstrap(&auth).unwrap());
    }

    #[test]
    fn native_rejects_cross_tenant_nil_actor_and_inactive_requests() {
        let (mut auth, mut tenant) =
            scope(vec![Permission::SETTINGS_READ, Permission::MODULES_MANAGE]);
        tenant.id = Uuid::new_v4();
        assert!(validate_request_scope(&auth, &tenant).is_err());
        assert!(authorize_operator(&auth, &tenant).is_err());
        tenant.id = auth.tenant_id;
        tenant.is_active = false;
        assert!(validate_request_scope(&auth, &tenant).is_err());
        tenant.is_active = true;
        auth.user_id = Uuid::nil();
        assert!(validate_request_scope(&auth, &tenant).is_err());
    }

    #[tokio::test]
    async fn native_bootstrap_rejects_untrusted_scope_before_reading_storage() {
        let host = HostRuntimeContext::new(sea_orm::DatabaseConnection::default());

        let (actor, mut tenant) = scope(vec![Permission::SETTINGS_READ]);
        tenant.id = Uuid::nil();
        let err = fetch_bootstrap(&host, &actor, tenant).await.unwrap_err();
        assert_eq!(err.to_string(), "Index admin access is denied");

        let (actor, tenant) = scope(vec![Permission::MODULES_MANAGE]);
        let err = fetch_bootstrap(&host, &actor, tenant).await.unwrap_err();
        assert_eq!(err.to_string(), "settings:read required to inspect Index");
    }

    #[test]
    fn native_reports_absent_runtime_without_building_a_fallback() {
        let host = HostRuntimeContext::new(sea_orm::DatabaseConnection::default());
        let Err(error) = replay_runtime(&host) else {
            panic!("missing selected runtime must fail closed");
        };
        assert!(
            error
                .to_string()
                .contains("Index replay runtime is unavailable")
        );
    }
}
