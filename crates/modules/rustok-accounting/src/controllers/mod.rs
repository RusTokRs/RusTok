use std::{convert::Infallible, time::Duration};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    routing::{get, post},
};
use rustok_api::{
    HostRuntimeContext, Permission, PortActor, PortContext, PortError, PortErrorKind,
    context::{AuthContext, AuthPrincipalContext, TenantContext},
    has_effective_permission,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_web::{HttpError, HttpResult};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    AccountResponse, AccountingBalanceReadPort, AccountingJournalPort, AccountingJournalService,
    CreateAccountInput, JournalListQuery, JournalPage, JournalTransactionResponse,
    PostJournalTransactionInput, PostingRule, TrialBalanceQuery, TrialBalanceResponse,
};

const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const OPERATION_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct AccountingState {
    service: AccountingJournalService,
    policy: Option<SharedModuleEffectivePolicyReader>,
}

/// Host-composed operator routes for the embedded accounting journal.
pub fn axum_router(runtime: &HostRuntimeContext) -> Result<Router, Infallible> {
    Ok(Router::new()
        .route("/api/accounting/accounts", post(create_account))
        .route("/api/accounting/posting-rules", post(create_rule))
        .route(
            "/api/accounting/journal",
            get(list_journal).post(post_journal),
        )
        .route("/api/accounting/journal/{id}", get(read_journal))
        .route(
            "/api/accounting/journal/{id}/reverse",
            post(reverse_journal),
        )
        .route("/api/accounting/trial-balance", get(trial_balance))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .with_state(AccountingState {
            service: AccountingJournalService::new(runtime.db_clone()),
            policy: runtime.shared_get(),
        }))
}

struct OperatorContext {
    tenant: TenantContext,
    auth: AuthContext,
    principal: AuthPrincipalContext,
    headers: HeaderMap,
}

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for OperatorContext {
    type Rejection = HttpError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        let tenant = TenantContext::from_request_parts(parts, state)
            .await
            .map_err(|_| forbidden())?;
        let auth = AuthContext::from_request_parts(parts, state)
            .await
            .map_err(|_| forbidden())?;
        let principal = AuthPrincipalContext::from_request_parts(parts, state)
            .await
            .map_err(|_| forbidden())?;
        let headers = parts.headers.clone();
        Ok(Self {
            tenant,
            auth,
            principal,
            headers,
        })
    }
}

impl AccountingState {
    async fn admit(
        &self,
        context: OperatorContext,
        required: Permission,
    ) -> HttpResult<PortContext> {
        let OperatorContext {
            tenant,
            auth,
            principal,
            headers,
        } = context;
        if !tenant.is_active
            || tenant.id.is_nil()
            || tenant.id != auth.tenant_id
            || auth.user_id.is_nil()
            || !principal.kind.is_direct_user()
            || !headers.contains_key(header::AUTHORIZATION)
            || !has_effective_permission(&auth.permissions, &required)
        {
            return Err(forbidden());
        }
        let policy_unavailable = || {
            HttpError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "ACCOUNTING_POLICY_UNAVAILABLE",
                "Accounting access policy is unavailable",
            )
        };
        let policy = self.policy.as_ref().ok_or_else(policy_unavailable)?;
        let view = policy
            .0
            .resolve(tenant.id)
            .await
            .map_err(|_| policy_unavailable())?;
        if !view
            .decisions
            .iter()
            .any(|decision| decision.module_slug == "accounting" && decision.enabled)
        {
            return Err(forbidden());
        }
        let mut port = PortContext::new(
            tenant.id.to_string(),
            PortActor::user(auth.user_id.to_string()),
            tenant.default_locale,
            Uuid::new_v4().to_string(),
        )
        .with_deadline(OPERATION_DEADLINE);
        if required != Permission::ACCOUNTING_READ {
            let mut keys = headers.get_all("idempotency-key").iter();
            let key = keys
                .next()
                .and_then(|value| value.to_str().ok())
                .filter(|value| {
                    !value.trim().is_empty() && value.len() <= 128 && keys.next().is_none()
                })
                .ok_or_else(|| {
                    HttpError::new(
                        StatusCode::BAD_REQUEST,
                        "ACCOUNTING_IDEMPOTENCY_KEY_REQUIRED",
                        "Provide one Idempotency-Key header of up to 128 characters",
                    )
                })?;
            port = port.with_idempotency_key(key);
        }
        Ok(port)
    }
}

async fn create_account(
    State(state): State<AccountingState>,
    operator: OperatorContext,
    Json(input): Json<CreateAccountInput>,
) -> HttpResult<Json<AccountResponse>> {
    let context = state.admit(operator, Permission::ACCOUNTING_MANAGE).await?;
    state
        .service
        .create_account(context, input)
        .await
        .map(Json)
        .map_err(port_error)
}

async fn create_rule(
    State(state): State<AccountingState>,
    operator: OperatorContext,
    Json(input): Json<PostingRule>,
) -> HttpResult<Json<PostingRule>> {
    let context = state.admit(operator, Permission::ACCOUNTING_MANAGE).await?;
    state
        .service
        .create_posting_rule(context, input)
        .await
        .map(Json)
        .map_err(port_error)
}

async fn post_journal(
    State(state): State<AccountingState>,
    operator: OperatorContext,
    Json(input): Json<PostJournalTransactionInput>,
) -> HttpResult<Json<JournalTransactionResponse>> {
    let context = state.admit(operator, Permission::ACCOUNTING_UPDATE).await?;
    state
        .service
        .post_transaction(context, input)
        .await
        .map(Json)
        .map_err(port_error)
}

async fn read_journal(
    State(state): State<AccountingState>,
    operator: OperatorContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<JournalTransactionResponse>> {
    let context = state.admit(operator, Permission::ACCOUNTING_READ).await?;
    state
        .service
        .read_transaction(context, id)
        .await
        .map(Json)
        .map_err(port_error)
}

async fn list_journal(
    State(state): State<AccountingState>,
    operator: OperatorContext,
    Query(query): Query<JournalListQuery>,
) -> HttpResult<Json<JournalPage>> {
    let context = state.admit(operator, Permission::ACCOUNTING_READ).await?;
    state
        .service
        .list_transactions(context, query)
        .await
        .map(Json)
        .map_err(port_error)
}

#[derive(Deserialize)]
struct ReverseInput {
    reason: Option<String>,
}

async fn reverse_journal(
    State(state): State<AccountingState>,
    operator: OperatorContext,
    Path(id): Path<Uuid>,
    Json(input): Json<ReverseInput>,
) -> HttpResult<Json<JournalTransactionResponse>> {
    let context = state.admit(operator, Permission::ACCOUNTING_UPDATE).await?;
    state
        .service
        .post_storno_reversal(context, id, input.reason)
        .await
        .map(Json)
        .map_err(port_error)
}

async fn trial_balance(
    State(state): State<AccountingState>,
    operator: OperatorContext,
    Query(query): Query<TrialBalanceQuery>,
) -> HttpResult<Json<TrialBalanceResponse>> {
    let context = state.admit(operator, Permission::ACCOUNTING_READ).await?;
    state
        .service
        .read_trial_balance(context, query)
        .await
        .map(Json)
        .map_err(port_error)
}

fn forbidden() -> HttpError {
    HttpError::new(
        StatusCode::FORBIDDEN,
        "ACCOUNTING_FORBIDDEN",
        "Accounting access is forbidden",
    )
}

fn port_error(error: PortError) -> HttpError {
    let status = match error.kind {
        PortErrorKind::Validation => StatusCode::BAD_REQUEST,
        PortErrorKind::NotFound => StatusCode::NOT_FOUND,
        PortErrorKind::Conflict => StatusCode::CONFLICT,
        PortErrorKind::Forbidden => StatusCode::FORBIDDEN,
        PortErrorKind::Timeout => StatusCode::GATEWAY_TIMEOUT,
        PortErrorKind::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        PortErrorKind::InvariantViolation => StatusCode::INTERNAL_SERVER_ERROR,
    };
    HttpError::new(status, error.code, error.message).with_retryable(error.retryable)
}

#[cfg(test)]
#[path = "../tests/controllers.rs"]
mod tests;
