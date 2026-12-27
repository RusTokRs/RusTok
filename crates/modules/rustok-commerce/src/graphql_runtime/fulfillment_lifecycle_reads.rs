use std::{collections::HashSet, future::Future, sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{Permission, PortCallPolicy, PortContext, PortError};
use rustok_fulfillment_ports::{
    FindLatestFulfillmentByOrderProjectionRequest, FulfillmentProjectionPage, FulfillmentReadPort,
    FulfillmentReconciliationOperation, FulfillmentResponse, ListFulfillmentProjectionsRequest,
    ListFulfillmentReconciliationRequest, ReadFulfillmentProjectionRequest,
};
use uuid::Uuid;

/// Explicitly withdrawn/unconfigured reader, not a second stock or shipment owner.
pub(super) struct WithheldFulfillmentReader;

fn withheld() -> PortError {
    PortError::unavailable(
        "fulfillment.lifecycle_read_unavailable",
        "Fulfillment lifecycle reader is unavailable",
    )
}

#[async_trait]
impl FulfillmentReadPort for WithheldFulfillmentReader {
    async fn read_fulfillment_projection(
        &self,
        _: PortContext,
        _: ReadFulfillmentProjectionRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        Err(withheld())
    }

    async fn list_fulfillment_projections(
        &self,
        _: PortContext,
        _: ListFulfillmentProjectionsRequest,
    ) -> Result<FulfillmentProjectionPage, PortError> {
        Err(withheld())
    }

    async fn find_latest_fulfillment_by_order_projection(
        &self,
        _: PortContext,
        _: FindLatestFulfillmentByOrderProjectionRequest,
    ) -> Result<Option<FulfillmentResponse>, PortError> {
        Err(withheld())
    }

    async fn list_reconciliation_operations(
        &self,
        _: PortContext,
        _: ListFulfillmentReconciliationRequest,
    ) -> Result<Vec<FulfillmentReconciliationOperation>, PortError> {
        Err(withheld())
    }
}

/// Validate scope at the Commerce boundary before using module-supplied projections.
pub(super) struct ScopedFulfillmentReader(pub(super) Arc<dyn FulfillmentReadPort>);

fn invalid_projection() -> PortError {
    PortError::invariant_violation(
        "fulfillment.invalid_read_projection",
        "Fulfillment reader returned a projection outside the requested scope",
    )
}

fn tenant_id(context: &PortContext) -> Result<Uuid, PortError> {
    context.require_policy(PortCallPolicy::read())?;
    Uuid::parse_str(context.tenant_id.trim())
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| PortError::validation("fulfillment.invalid_tenant", "Invalid tenant"))
}

async fn within_deadline<T>(
    deadline_ms: Option<u64>,
    future: impl Future<Output = Result<T, PortError>>,
) -> Result<T, PortError> {
    let deadline = Duration::from_millis(deadline_ms.unwrap_or_default());
    tokio::time::timeout(deadline, future).await.map_err(|_| {
        PortError::timeout(
            "fulfillment.deadline_exceeded",
            "Fulfillment lifecycle read deadline exceeded",
        )
    })?
}

fn check_scope(
    row: &FulfillmentResponse,
    tenant: Uuid,
    id: Option<Uuid>,
    order: Option<Uuid>,
    customer: Option<Uuid>,
) -> Result<(), PortError> {
    if row.tenant_id != tenant
        || row.id.is_nil()
        || row.order_id.is_nil()
        || id.is_some_and(|id| row.id != id)
        || order.is_some_and(|order| row.order_id != order)
        || customer.is_some_and(|customer| row.customer_id != Some(customer))
        || row.items.iter().any(|item| item.fulfillment_id != row.id)
    {
        return Err(invalid_projection());
    }
    Ok(())
}

#[async_trait]
impl FulfillmentReadPort for ScopedFulfillmentReader {
    async fn read_fulfillment_projection(
        &self,
        context: PortContext,
        request: ReadFulfillmentProjectionRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        let tenant = tenant_id(&context)?;
        let id = request.fulfillment_id;
        let row = within_deadline(
            context.deadline_ms,
            self.0.read_fulfillment_projection(context, request),
        )
        .await?;
        check_scope(&row, tenant, Some(id), None, None)?;
        Ok(row)
    }

    async fn list_fulfillment_projections(
        &self,
        context: PortContext,
        request: ListFulfillmentProjectionsRequest,
    ) -> Result<FulfillmentProjectionPage, PortError> {
        let tenant = tenant_id(&context)?;
        let order = request.order_id;
        let customer = request.customer_id;
        let status = request
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let per_page = request.per_page.clamp(1, 100);
        let offset = request.page.saturating_sub(1).saturating_mul(per_page);
        let page = within_deadline(
            context.deadline_ms,
            self.0.list_fulfillment_projections(context, request),
        )
        .await?;
        let count = page.items.len() as u64;
        if count != page.total.saturating_sub(offset).min(per_page) {
            return Err(invalid_projection());
        }
        let mut seen = HashSet::with_capacity(page.items.len());
        for row in &page.items {
            check_scope(row, tenant, None, order, customer)?;
            if !seen.insert(row.id) || status.as_ref().is_some_and(|s| row.status != *s) {
                return Err(invalid_projection());
            }
        }
        Ok(page)
    }

    async fn find_latest_fulfillment_by_order_projection(
        &self,
        context: PortContext,
        request: FindLatestFulfillmentByOrderProjectionRequest,
    ) -> Result<Option<FulfillmentResponse>, PortError> {
        let tenant = tenant_id(&context)?;
        let order = request.order_id;
        let row = within_deadline(
            context.deadline_ms,
            self.0
                .find_latest_fulfillment_by_order_projection(context, request),
        )
        .await?;
        if let Some(row) = &row {
            check_scope(row, tenant, None, Some(order), None)?;
        }
        Ok(row)
    }

    async fn list_reconciliation_operations(
        &self,
        context: PortContext,
        request: ListFulfillmentReconciliationRequest,
    ) -> Result<Vec<FulfillmentReconciliationOperation>, PortError> {
        let tenant = tenant_id(&context)?;
        if !context
            .claims
            .contains(&Permission::FULFILLMENTS_MANAGE.to_string())
        {
            return Err(PortError::forbidden(
                "fulfillment.reconciliation_read_forbidden",
                "fulfillments:manage is required to read provider recovery operations",
            ));
        }
        let rows = within_deadline(
            context.deadline_ms,
            self.0.list_reconciliation_operations(context, request),
        )
        .await?;
        if rows.iter().any(|row| row.tenant_id != tenant) {
            return Err(invalid_projection());
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn module_shipment_reader_times_out_without_fallback() {
        let error = within_deadline(Some(1), std::future::pending::<Result<(), PortError>>())
            .await
            .unwrap_err();
        assert_eq!(error.kind, rustok_api::PortErrorKind::Timeout);
        assert_eq!(error.code, "fulfillment.deadline_exceeded");
    }
}
