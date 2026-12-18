use async_graphql::{Context, FieldError, Object, Result, SimpleObject};
use chrono::{DateTime, FixedOffset};
use rust_decimal::Decimal;
use rustok_api::{
    Permission,
    graphql::{GraphQLError, require_module_enabled},
    has_any_effective_permission,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::services::{
    CheckoutOperationStatus, list_checkout_operations_by_status,
    read_reconciliation_actions_for_operator,
};

use super::{MODULE_SLUG, require_commerce_permission};

#[derive(Default)]
pub struct CheckoutReconciliationQuery;

#[Object]
impl CheckoutReconciliationQuery {
    /// The current tenant's checkout operations waiting for manual reconciliation.
    async fn admin_checkout_reconciliation_queue(
        &self,
        ctx: &Context<'_>,
        limit: Option<i32>,
    ) -> Result<Vec<CheckoutReconciliationQueueItemGql>> {
        let auth = require_commerce_permission(
            ctx,
            &[Permission::ORDERS_READ],
            "Permission denied: orders:read required",
        )?;
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let operations = list_checkout_operations_by_status(
            ctx.data::<DatabaseConnection>()?,
            auth.tenant_id,
            Some(CheckoutOperationStatus::ReconciliationRequired.as_str()),
            limit.unwrap_or(50).max(1) as u64,
        )
        .await
        .map_err(|_| {
            tracing::error!(
                owner = "rustok_commerce.checkout_operation",
                boundary = "commerce_admin_checkout_reconciliation_graphql",
                operation = "admin_checkout_reconciliation_queue",
                "Checkout reconciliation queue read failed"
            );
            <FieldError as GraphQLError>::internal_error(
                "Checkout reconciliation queue is unavailable",
            )
        })?;
        Ok(operations
            .into_iter()
            .map(|row| CheckoutReconciliationQueueItemGql {
                id: row.id,
                order_id: row.order_id,
                updated_at: row.updated_at,
            })
            .collect())
    }

    /// Read the current tenant's recorded decisions for a checkout operation, newest first.
    async fn admin_checkout_reconciliation_actions(
        &self,
        ctx: &Context<'_>,
        checkout_operation_id: Uuid,
        limit: Option<i32>,
    ) -> Result<Vec<CheckoutReconciliationActionGql>> {
        let auth = require_commerce_permission(
            ctx,
            &[Permission::ORDERS_READ],
            "Permission denied: orders:read required",
        )?;
        require_module_enabled(ctx, MODULE_SLUG).await?;
        if checkout_operation_id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Checkout operation ID must not be nil",
            ));
        }

        let executor =
            has_any_effective_permission(&auth.permissions, &[Permission::ORDERS_MANAGE])
                .then_some(auth.user_id);
        let actions = read_reconciliation_actions_for_operator(
            ctx.data::<DatabaseConnection>()?,
            auth.tenant_id,
            checkout_operation_id,
            limit.unwrap_or(50).max(1) as u64,
            executor,
        )
        .await
        .map_err(|_| {
            tracing::error!(
                owner = "rustok_commerce.checkout_reconciliation",
                boundary = "commerce_admin_checkout_reconciliation_graphql",
                operation = "admin_checkout_reconciliation_actions",
                "Checkout reconciliation journal read failed"
            );
            <FieldError as GraphQLError>::internal_error(
                "Checkout reconciliation journal is unavailable",
            )
        })?;
        Ok(actions
            .into_iter()
            .map(
                |(row, write_off_actionable)| CheckoutReconciliationActionGql {
                    id: row.id,
                    checkout_operation_id: row.checkout_operation_id,
                    action: row.action,
                    result_status: row.result_status,
                    amount: row.amount,
                    currency_code: row.currency_code,
                    reason: row.reason,
                    evidence_ref: row.evidence_ref,
                    operator_id: row.operator_id,
                    approver_id: row.approver_id,
                    refund_id: row.refund_id,
                    refund_status: row.refund_status,
                    created_at: row.created_at,
                    write_off_actionable,
                },
            )
            .collect())
    }
}

#[derive(SimpleObject)]
struct CheckoutReconciliationActionGql {
    id: Uuid,
    checkout_operation_id: Uuid,
    action: String,
    result_status: String,
    amount: Option<Decimal>,
    currency_code: Option<String>,
    reason: String,
    evidence_ref: Option<String>,
    operator_id: Uuid,
    approver_id: Option<Uuid>,
    refund_id: Option<Uuid>,
    refund_status: Option<String>,
    created_at: DateTime<FixedOffset>,
    /// Only set for approval rows. The write path checks again under lock.
    write_off_actionable: Option<bool>,
}

#[derive(SimpleObject)]
struct CheckoutReconciliationQueueItemGql {
    id: Uuid,
    order_id: Option<Uuid>,
    updated_at: DateTime<FixedOffset>,
}
