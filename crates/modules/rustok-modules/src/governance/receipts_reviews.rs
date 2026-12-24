//! Idempotent operation receipts for publish request reviews and holds.
//!
//! Trace, correlation, and free-text reason values are audit evidence, not
//! replay identity. The authenticated actor boundary and structured
//! `reason_code` remain part of the semantic governance command.

use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement, Value};

use super::helpers::*;
use super::*;
use crate::ModuleCommandContext;

pub(crate) struct PublishRequestReviewReceipt<'a> {
    pub(crate) operation_kind: &'static str,
    pub(crate) request_id: &'a str,
    pub(crate) expected_revision: i64,
    pub(crate) context: &'a ModuleCommandContext,
    pub(crate) actor_principal: &'a serde_json::Value,
    pub(crate) reason: &'a str,
    pub(crate) reason_code: &'a str,
}

pub(crate) async fn lock_publish_request(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    request_id: &str,
) -> Result<(), ModuleGovernanceError> {
    let mark = if backend == SupportedBackend::Postgres {
        "$1"
    } else {
        "?1"
    };
    let request_lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT id FROM registry_publish_requests WHERE id = {mark}{request_lock}"),
        vec![request_id.to_string().into()],
    ))
    .await
    .map_err(store_error)?
    .ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
    Ok(())
}

pub(crate) async fn publish_request_review_replay(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    receipt: &PublishRequestReviewReceipt<'_>,
) -> Result<Option<ModulePublishRequestDecisionResult>, ModuleGovernanceError> {
    read_publish_request_review_result(tx, backend, receipt, false).await
}

async fn read_publish_request_review_result(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    receipt: &PublishRequestReviewReceipt<'_>,
    require_current: bool,
) -> Result<Option<ModulePublishRequestDecisionResult>, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let existing = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT o.operation_kind, o.expected_revision, CAST(o.actor_id AS TEXT) AS actor_id, \
                 CAST(o.actor_principal AS TEXT) AS actor_principal, o.reason_code, \
                 o.resulting_status, o.resulting_revision, r.slug, r.version, \
                 r.status AS current_status, r.revision AS current_revision, \
                 (SELECT COUNT(*) FROM registry_publish_request_review_operations same_revision WHERE same_revision.request_id = o.request_id AND same_revision.resulting_revision = o.resulting_revision) AS receipt_count \
                 FROM registry_publish_request_review_operations o \
                 INNER JOIN registry_publish_requests r ON r.id = o.request_id \
                 WHERE o.request_id = {} AND o.idempotency_key = {}",
                mark(1),
                mark(2),
            ),
            vec![
                receipt.request_id.to_string().into(),
                backend.uuid_value(receipt.context.idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    let Some(existing) = existing else {
        return Ok(None);
    };
    let stored_actor: serde_json::Value = serde_json::from_str(
        &existing
            .try_get::<String>("", "actor_principal")
            .map_err(store_error)?,
    )
    .map_err(store_error)?;
    if existing
        .try_get::<String>("", "operation_kind")
        .map_err(store_error)?
        != receipt.operation_kind
        || existing
            .try_get::<i64>("", "expected_revision")
            .map_err(store_error)?
            != receipt.expected_revision
        || existing
            .try_get::<String>("", "actor_id")
            .map_err(store_error)?
            != receipt.context.actor_id.to_string()
        || stored_actor != *receipt.actor_principal
        || existing
            .try_get::<String>("", "reason_code")
            .map_err(store_error)?
            != receipt.reason_code
    {
        return Err(ModuleGovernanceError::PublishRequestReviewIdempotencyConflict);
    }
    let resulting_status: String = required_column(&existing, "resulting_status")?;
    let resulting_revision: i64 = required_column(&existing, "resulting_revision")?;
    let current_revision: i64 = required_column(&existing, "current_revision")?;
    let current_status: String = required_column(&existing, "current_status")?;
    let status_matches = match receipt.operation_kind {
        "reject" => resulting_status == "rejected",
        "request_changes" => resulting_status == "changes_requested",
        "hold" => resulting_status == "on_hold",
        "resume" => matches!(
            resulting_status.as_str(),
            "submitted" | "approved" | "changes_requested"
        ),
        _ => false,
    };
    if !status_matches
        || required_column::<i64>(&existing, "receipt_count")? != 1
        || receipt.expected_revision.checked_add(1) != Some(resulting_revision)
        || current_revision < resulting_revision
        || (require_current && current_revision != resulting_revision)
        || (current_revision == resulting_revision && current_status != resulting_status)
    {
        return Err(ModuleGovernanceError::Store(
            "registry review receipt has invalid settled outcome".into(),
        ));
    }
    Ok(Some(ModulePublishRequestDecisionResult {
        request_id: receipt.request_id.to_owned(),
        slug: required_column(&existing, "slug")?,
        version: required_column(&existing, "version")?,
        resulting_status,
        resulting_revision,
    }))
}

pub(crate) async fn record_publish_request_review_receipt(
    infrastructure: &ControlPlaneInfrastructure,
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    now: &str,
    receipt: &PublishRequestReviewReceipt<'_>,
    resulting_status: &str,
    resulting_revision: i64,
) -> Result<ModulePublishRequestDecisionResult, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "INSERT INTO registry_publish_request_review_operations \
             (operation_id, request_id, operation_kind, idempotency_key, expected_revision, actor_id, \
              trace_id, correlation_id, actor_principal, reason, reason_code, resulting_status, \
              resulting_revision, committed_at) \
             VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {now})",
            mark(1),
            mark(2),
            mark(3),
            mark(4),
            mark(5),
            mark(6),
            mark(7),
            mark(8),
            mark(9),
            mark(10),
            mark(11),
            mark(12),
            mark(13),
        ),
        vec![
            backend.uuid_value(infrastructure.new_id()),
            receipt.request_id.to_string().into(),
            receipt.operation_kind.into(),
            backend.uuid_value(receipt.context.idempotency_key),
            receipt.expected_revision.into(),
            backend.uuid_value(receipt.context.actor_id),
            receipt.context.trace_id.clone().into(),
            backend.uuid_value(receipt.context.correlation_id),
            Value::Json(Some(Box::new(receipt.actor_principal.clone()))),
            receipt.reason.to_string().into(),
            receipt.reason_code.to_string().into(),
            resulting_status.to_string().into(),
            resulting_revision.into(),
        ],
    ))
    .await
    .map_err(store_error)?;
    let result = read_publish_request_review_result(tx, backend, receipt, true)
        .await?
        .ok_or_else(|| {
            ModuleGovernanceError::Store("registry review receipt was not durably recorded".into())
        })?;
    if result.resulting_status != resulting_status
        || result.resulting_revision != resulting_revision
    {
        return Err(ModuleGovernanceError::Store(
            "registry review receipt changed during settlement".into(),
        ));
    }
    Ok(result)
}
