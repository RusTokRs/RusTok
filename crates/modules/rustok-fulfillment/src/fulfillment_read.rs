use std::{future::Future, sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    FulfillmentError, FulfillmentProviderOperationRecovery, FulfillmentResponse, FulfillmentResult,
    FulfillmentService, ListFulfillmentsInput, ProviderOperationSnapshot,
};

const FULFILLMENT_OWNER: &str = "rustok_fulfillment";
const FULFILLMENT_LIFECYCLE_READ_BOUNDARY: &str = "fulfillment_lifecycle_read_port";

/// Transport-neutral owner boundary for fulfillment lifecycle projection reads.
#[async_trait]
pub trait FulfillmentReadPort: Send + Sync {
    async fn read_fulfillment_projection(
        &self,
        context: PortContext,
        request: ReadFulfillmentProjectionRequest,
    ) -> Result<FulfillmentResponse, PortError>;

    /// Return complete child projections (at most MAX_SHIPMENT_STOCK_ITEMS), never truncated
    /// items. Native pagination accepts 1..=100 parents per page with a stable created-at/ID
    /// order. Selected readers must honor that bounded page size, not silently shorten pages.
    /// Totals are owner read facts, not a snapshot lease across requests; consumers may refuse
    /// changing totals, incomplete pages or repeated identities before any effect.
    async fn list_fulfillment_projections(
        &self,
        context: PortContext,
        request: ListFulfillmentProjectionsRequest,
    ) -> Result<FulfillmentProjectionPage, PortError>;

    async fn find_latest_fulfillment_by_order_projection(
        &self,
        context: PortContext,
        request: FindLatestFulfillmentByOrderProjectionRequest,
    ) -> Result<Option<FulfillmentResponse>, PortError>;

    /// Oldest unresolved provider operations for the context tenant, without journal payloads.
    async fn list_reconciliation_operations(
        &self,
        context: PortContext,
        _request: ListFulfillmentReconciliationRequest,
    ) -> Result<Vec<FulfillmentReconciliationOperation>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        Err(PortError::unavailable(
            "fulfillment.reconciliation_read_unavailable",
            "selected Fulfillment owner does not expose the recovery queue",
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadFulfillmentProjectionRequest {
    pub fulfillment_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListFulfillmentProjectionsRequest {
    pub page: u64,
    pub per_page: u64,
    pub status: Option<String>,
    pub order_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FulfillmentProjectionPage {
    pub items: Vec<FulfillmentResponse>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FindLatestFulfillmentByOrderProjectionRequest {
    pub order_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListFulfillmentReconciliationRequest {
    pub limit: u64,
}

impl ListFulfillmentReconciliationRequest {
    pub fn new(limit: u64) -> Self {
        Self {
            limit: limit.clamp(1, 500),
        }
    }
}

/// Admin list projection. Provider request/result, raw errors and replay keys are private.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FulfillmentReconciliationOperation {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub fulfillment_id: Uuid,
    pub operation: String,
    pub provider_id: String,
    pub status: String,
    pub provider_reference: Option<String>,
    pub provider_result_present: bool,
    pub error_present: bool,
    pub created_at: chrono::DateTime<chrono::FixedOffset>,
    pub updated_at: chrono::DateTime<chrono::FixedOffset>,
    pub provider_completed_at: Option<chrono::DateTime<chrono::FixedOffset>>,
    pub committed_at: Option<chrono::DateTime<chrono::FixedOffset>>,
}

impl From<ProviderOperationSnapshot> for FulfillmentReconciliationOperation {
    fn from(operation: ProviderOperationSnapshot) -> Self {
        Self {
            id: operation.id,
            tenant_id: operation.tenant_id,
            fulfillment_id: operation.fulfillment_id,
            operation: operation.operation,
            provider_id: operation.provider_id,
            status: operation.status,
            provider_reference: operation.provider_reference,
            provider_result_present: operation.provider_result.is_some(),
            error_present: operation.error_message.is_some(),
            created_at: operation.created_at,
            updated_at: operation.updated_at,
            provider_completed_at: operation.provider_completed_at,
            committed_at: operation.committed_at,
        }
    }
}

pub struct InProcessFulfillmentReadPort {
    inner: FulfillmentService,
}

impl InProcessFulfillmentReadPort {
    pub fn new(db: sea_orm::DatabaseConnection) -> Self {
        Self {
            inner: FulfillmentService::new(db),
        }
    }

    pub fn from_service(inner: FulfillmentService) -> Self {
        Self { inner }
    }
}

pub fn in_process_fulfillment_read_port(
    db: sea_orm::DatabaseConnection,
) -> Arc<dyn FulfillmentReadPort> {
    Arc::new(InProcessFulfillmentReadPort::new(db))
}

struct FulfillmentLifecycleReadContextFacts {
    tenant_id_length: usize,
    actor_kind: &'static str,
    actor_id_length: usize,
    claim_count: usize,
    role_count: usize,
    channel_present: bool,
    channel_length: Option<usize>,
    locale_length: usize,
    causation_id_present: bool,
    causation_id_length: Option<usize>,
    traceparent_present: bool,
    traceparent_length: Option<usize>,
    idempotency_key_present: bool,
    idempotency_key_length: Option<usize>,
    deadline_ms: Option<u64>,
}

struct FulfillmentLifecycleOwnerErrorFacts {
    error_variant: &'static str,
    text_field_count: usize,
    text_total_length: usize,
    uuid_field_count: usize,
    uuid_non_nil_count: usize,
    opaque_payload_present: bool,
}

struct FulfillmentLifecycleReadRequestFacts {
    fulfillment_id_present: bool,
    fulfillment_id_non_nil: bool,
    order_id_present: bool,
    order_id_non_nil: bool,
    customer_id_present: bool,
    customer_id_non_nil: bool,
    status_present: bool,
    status_length: Option<usize>,
}

#[async_trait]
impl FulfillmentReadPort for InProcessFulfillmentReadPort {
    async fn list_reconciliation_operations(
        &self,
        context: PortContext,
        request: ListFulfillmentReconciliationRequest,
    ) -> Result<Vec<FulfillmentReconciliationOperation>, PortError> {
        const OPERATION: &str = "list_reconciliation_operations";
        context.require_policy(PortCallPolicy::read())?;
        let permission = rustok_api::Permission::FULFILLMENTS_MANAGE.to_string();
        if !context.claims.contains(&permission) {
            return Err(PortError::forbidden(
                "fulfillment.reconciliation_read_forbidden",
                "fulfillments:manage is required to read provider recovery operations",
            ));
        }
        let tenant_id = parse_tenant_id(&context, OPERATION)?;
        let recovery = FulfillmentProviderOperationRecovery::new(self.inner.database().clone());
        let rows = execute_fulfillment_read(
            &context,
            OPERATION,
            None,
            None,
            None,
            None,
            recovery.list_reconciliation_required_snapshots(tenant_id, request.limit),
        )
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn read_fulfillment_projection(
        &self,
        context: PortContext,
        request: ReadFulfillmentProjectionRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_tenant_id(&context, "read_fulfillment_projection")?;
        if request.fulfillment_id.is_nil() {
            return Err(PortError::validation(
                "fulfillment.validation",
                "fulfillment_id must not be nil",
            ));
        }
        tracing::debug!(
            owner = FULFILLMENT_OWNER,
            operation = "read_fulfillment_projection",
            correlation_id = %context.correlation_id,
            fulfillment_id = %request.fulfillment_id,
            "reading fulfillment projection"
        );
        execute_fulfillment_read(
            &context,
            "read_fulfillment_projection",
            Some(request.fulfillment_id),
            None,
            None,
            None,
            self.inner
                .get_fulfillment(tenant_id, request.fulfillment_id),
        )
        .await
    }

    async fn list_fulfillment_projections(
        &self,
        context: PortContext,
        request: ListFulfillmentProjectionsRequest,
    ) -> Result<FulfillmentProjectionPage, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_tenant_id(&context, "list_fulfillment_projections")?;
        if matches!(request.order_id, Some(id) if id.is_nil()) {
            return Err(PortError::validation(
                "fulfillment.validation",
                "order_id must not be nil",
            ));
        }
        if matches!(request.customer_id, Some(id) if id.is_nil()) {
            return Err(PortError::validation(
                "fulfillment.validation",
                "customer_id must not be nil",
            ));
        }
        tracing::debug!(
            owner = FULFILLMENT_OWNER,
            operation = "list_fulfillment_projections",
            correlation_id = %context.correlation_id,
            page = request.page,
            per_page = request.per_page,
            order_id = ?request.order_id,
            customer_id = ?request.customer_id,
            "listing fulfillment projections"
        );
        let status_length = request.status.as_deref().map(str::len);
        let order_id = request.order_id;
        let customer_id = request.customer_id;
        let (items, total) = execute_fulfillment_read(
            &context,
            "list_fulfillment_projections",
            None,
            order_id,
            status_length,
            customer_id,
            self.inner.list_fulfillments(
                tenant_id,
                ListFulfillmentsInput {
                    page: request.page,
                    per_page: request.per_page,
                    status: request.status,
                    order_id,
                    customer_id,
                },
            ),
        )
        .await?;

        Ok(FulfillmentProjectionPage { items, total })
    }

    async fn find_latest_fulfillment_by_order_projection(
        &self,
        context: PortContext,
        request: FindLatestFulfillmentByOrderProjectionRequest,
    ) -> Result<Option<FulfillmentResponse>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_tenant_id(&context, "find_latest_fulfillment_by_order_projection")?;
        if request.order_id.is_nil() {
            return Err(PortError::validation(
                "fulfillment.validation",
                "order_id must not be nil",
            ));
        }
        tracing::debug!(
            owner = FULFILLMENT_OWNER,
            operation = "find_latest_fulfillment_by_order_projection",
            correlation_id = %context.correlation_id,
            order_id = %request.order_id,
            "finding latest fulfillment by order projection"
        );
        execute_fulfillment_read(
            &context,
            "find_latest_fulfillment_by_order_projection",
            None,
            Some(request.order_id),
            None,
            None,
            self.inner.find_by_order(tenant_id, request.order_id),
        )
        .await
    }
}

async fn execute_fulfillment_read<T, F>(
    context: &PortContext,
    operation: &'static str,
    fulfillment_id: Option<Uuid>,
    order_id: Option<Uuid>,
    status_length: Option<usize>,
    customer_id: Option<Uuid>,
    future: F,
) -> Result<T, PortError>
where
    F: Future<Output = FulfillmentResult<T>>,
{
    let deadline = Duration::from_millis(context.deadline_ms.unwrap_or_default());
    match tokio::time::timeout(deadline, future).await {
        Ok(result) => result.map_err(|error| {
            map_owner_error(
                context,
                operation,
                fulfillment_id,
                order_id,
                status_length,
                customer_id,
                error,
            )
        }),
        Err(_) => {
            let context_facts = fulfillment_lifecycle_read_context_facts(context);
            let request_facts = fulfillment_lifecycle_read_request_facts(
                fulfillment_id,
                order_id,
                status_length,
                customer_id,
            );
            tracing::warn!(
                owner = FULFILLMENT_OWNER,
                operation,
                correlation_id = %context.correlation_id,
                tenant_id_length = context_facts.tenant_id_length,
                actor_kind = context_facts.actor_kind,
                actor_id_length = context_facts.actor_id_length,
                claim_count = context_facts.claim_count,
                role_count = context_facts.role_count,
                channel_present = context_facts.channel_present,
                channel_length = ?context_facts.channel_length,
                locale_length = context_facts.locale_length,
                causation_id_present = context_facts.causation_id_present,
                causation_id_length = ?context_facts.causation_id_length,
                traceparent_present = context_facts.traceparent_present,
                traceparent_length = ?context_facts.traceparent_length,
                idempotency_key_present = context_facts.idempotency_key_present,
                idempotency_key_length = ?context_facts.idempotency_key_length,
                deadline_ms = ?context_facts.deadline_ms,
                fulfillment_id_present = request_facts.fulfillment_id_present,
                fulfillment_id_non_nil = request_facts.fulfillment_id_non_nil,
                order_id_present = request_facts.order_id_present,
                order_id_non_nil = request_facts.order_id_non_nil,
                customer_id_present = request_facts.customer_id_present,
                customer_id_non_nil = request_facts.customer_id_non_nil,
                status_present = request_facts.status_present,
                status_length = ?request_facts.status_length,
                code = "fulfillment.deadline_exceeded",
                boundary = FULFILLMENT_LIFECYCLE_READ_BOUNDARY,
                "fulfillment lifecycle read exceeded its declared deadline"
            );
            Err(PortError::timeout(
                "fulfillment.deadline_exceeded",
                "fulfillment lifecycle read deadline exceeded",
            ))
        }
    }
}

fn fulfillment_lifecycle_read_context_facts(
    context: &PortContext,
) -> FulfillmentLifecycleReadContextFacts {
    let actor_kind = match &context.actor.kind {
        rustok_api::PortActorKind::User => "user",
        rustok_api::PortActorKind::Service => "service",
        rustok_api::PortActorKind::System => "system",
    };
    FulfillmentLifecycleReadContextFacts {
        tenant_id_length: context.tenant_id.chars().count(),
        actor_kind,
        actor_id_length: context.actor.id.chars().count(),
        claim_count: context.claims.len(),
        role_count: context.roles.len(),
        channel_present: context.channel.is_some(),
        channel_length: context.channel.as_ref().map(|value| value.chars().count()),
        locale_length: context.locale.chars().count(),
        causation_id_present: context.causation_id.is_some(),
        causation_id_length: context
            .causation_id
            .as_ref()
            .map(|value| value.chars().count()),
        traceparent_present: context.traceparent.is_some(),
        traceparent_length: context
            .traceparent
            .as_ref()
            .map(|value| value.chars().count()),
        idempotency_key_present: context.idempotency_key.is_some(),
        idempotency_key_length: context
            .idempotency_key
            .as_ref()
            .map(|value| value.chars().count()),
        deadline_ms: context.deadline_ms,
    }
}

fn fulfillment_lifecycle_owner_error_facts(
    error: &FulfillmentError,
) -> FulfillmentLifecycleOwnerErrorFacts {
    let (
        error_variant,
        text_field_count,
        text_total_length,
        uuid_field_count,
        uuid_non_nil_count,
        opaque_payload_present,
    ) = match error {
        FulfillmentError::Validation(value) => {
            ("validation", 1, value.chars().count(), 0, 0, false)
        }
        FulfillmentError::ShippingOptionNotFound(id) => (
            "shipping_option_not_found",
            0,
            0,
            1,
            if id.is_nil() { 0 } else { 1 },
            false,
        ),
        FulfillmentError::FulfillmentNotFound(id) => (
            "fulfillment_not_found",
            0,
            0,
            1,
            if id.is_nil() { 0 } else { 1 },
            false,
        ),
        FulfillmentError::ShippingOptionTranslationRevisionConflict(id) => (
            "shipping_option_translation_revision_conflict",
            0,
            0,
            1,
            if id.is_nil() { 0 } else { 1 },
            false,
        ),
        FulfillmentError::InvalidTransition { from, to } => (
            "invalid_transition",
            2,
            from.chars().count() + to.chars().count(),
            0,
            0,
            false,
        ),
        FulfillmentError::ProviderResultInvalid(value) => (
            "provider_result_invalid",
            1,
            value.chars().count(),
            0,
            0,
            false,
        ),
        FulfillmentError::OwnerPort(_) => ("owner_port", 0, 0, 0, 0, true),
        FulfillmentError::Database(_) => ("database", 0, 0, 0, 0, true),
    };
    FulfillmentLifecycleOwnerErrorFacts {
        error_variant,
        text_field_count,
        text_total_length,
        uuid_field_count,
        uuid_non_nil_count,
        opaque_payload_present,
    }
}

fn fulfillment_lifecycle_read_request_facts(
    fulfillment_id: Option<Uuid>,
    order_id: Option<Uuid>,
    status_length: Option<usize>,
    customer_id: Option<Uuid>,
) -> FulfillmentLifecycleReadRequestFacts {
    FulfillmentLifecycleReadRequestFacts {
        fulfillment_id_present: fulfillment_id.is_some(),
        fulfillment_id_non_nil: fulfillment_id.map(|value| !value.is_nil()).unwrap_or(false),
        order_id_present: order_id.is_some(),
        order_id_non_nil: order_id.map(|value| !value.is_nil()).unwrap_or(false),
        customer_id_present: customer_id.is_some(),
        customer_id_non_nil: customer_id.map(|value| !value.is_nil()).unwrap_or(false),
        status_present: status_length.is_some(),
        status_length,
    }
}

fn parse_tenant_id(context: &PortContext, operation: &'static str) -> Result<Uuid, PortError> {
    let raw = context.tenant_id.trim();
    let tenant_id = Uuid::parse_str(raw).map_err(|_| {
        let context_facts = fulfillment_lifecycle_read_context_facts(context);
        tracing::warn!(
            owner = FULFILLMENT_OWNER,
            operation,
            correlation_id = %context.correlation_id,
            tenant_id_parse_failed = true,
            tenant_id_length = context_facts.tenant_id_length,
            actor_kind = context_facts.actor_kind,
            actor_id_length = context_facts.actor_id_length,
            claim_count = context_facts.claim_count,
            role_count = context_facts.role_count,
            channel_present = context_facts.channel_present,
            channel_length = ?context_facts.channel_length,
            locale_length = context_facts.locale_length,
            causation_id_present = context_facts.causation_id_present,
            causation_id_length = ?context_facts.causation_id_length,
            traceparent_present = context_facts.traceparent_present,
            traceparent_length = ?context_facts.traceparent_length,
            idempotency_key_present = context_facts.idempotency_key_present,
            idempotency_key_length = ?context_facts.idempotency_key_length,
            deadline_ms = ?context_facts.deadline_ms,
            code = "fulfillment.context_invalid",
            boundary = FULFILLMENT_LIFECYCLE_READ_BOUNDARY,
            "fulfillment lifecycle read context is invalid"
        );
        PortError::validation(
            "fulfillment.context_invalid",
            "fulfillment request context is invalid",
        )
    })?;
    if tenant_id.is_nil() {
        let context_facts = fulfillment_lifecycle_read_context_facts(context);
        tracing::warn!(
            owner = FULFILLMENT_OWNER,
            operation,
            correlation_id = %context.correlation_id,
            tenant_id_parse_failed = true,
            tenant_id_length = context_facts.tenant_id_length,
            code = "fulfillment.context_invalid",
            boundary = FULFILLMENT_LIFECYCLE_READ_BOUNDARY,
            "fulfillment lifecycle read tenant context must not be nil"
        );
        return Err(PortError::validation(
            "fulfillment.context_invalid",
            "fulfillment request tenant context must not be nil",
        ));
    }
    Ok(tenant_id)
}

fn map_owner_error(
    context: &PortContext,
    operation: &'static str,
    fulfillment_id: Option<Uuid>,
    order_id: Option<Uuid>,
    status_length: Option<usize>,
    customer_id: Option<Uuid>,
    error: FulfillmentError,
) -> PortError {
    let request_facts = fulfillment_lifecycle_read_request_facts(
        fulfillment_id,
        order_id,
        status_length,
        customer_id,
    );
    let error_facts = fulfillment_lifecycle_owner_error_facts(&error);
    let (kind, code, message, retryable, technical_failure) = match &error {
        FulfillmentError::Validation(_) => (
            PortErrorKind::Validation,
            "fulfillment.validation",
            "fulfillment request is invalid",
            false,
            false,
        ),
        FulfillmentError::ProviderResultInvalid(_) => (
            PortErrorKind::Conflict,
            "fulfillment.reconciliation_required",
            "fulfillment provider result requires reconciliation",
            false,
            false,
        ),
        FulfillmentError::ShippingOptionNotFound(_) => (
            PortErrorKind::NotFound,
            "fulfillment.shipping_option_not_found",
            "shipping option was not found",
            false,
            false,
        ),
        FulfillmentError::FulfillmentNotFound(_) => (
            PortErrorKind::NotFound,
            "fulfillment.fulfillment_not_found",
            "fulfillment was not found",
            false,
            false,
        ),
        FulfillmentError::InvalidTransition { .. } => (
            PortErrorKind::Conflict,
            "fulfillment.invalid_transition",
            "fulfillment lifecycle transition conflicts with the current state",
            false,
            false,
        ),
        FulfillmentError::ShippingOptionTranslationRevisionConflict(_) => (
            PortErrorKind::Conflict,
            "fulfillment.shipping_option_translation_revision_conflict",
            "shipping option translation revision conflicts with the current state",
            false,
            false,
        ),
        FulfillmentError::OwnerPort(stock) => {
            let cause = crate::error::owner_port_error(stock);
            let technical = matches!(
                &cause.kind,
                PortErrorKind::Unavailable | PortErrorKind::Timeout
            );
            (
                cause.kind,
                "fulfillment.shipment_stock_refused",
                "shipment stock requires owner reconciliation",
                cause.retryable,
                technical,
            )
        }
        FulfillmentError::Database(_) => (
            PortErrorKind::Unavailable,
            "fulfillment.database_unavailable",
            "fulfillment storage is temporarily unavailable",
            true,
            true,
        ),
    };
    let context_facts = fulfillment_lifecycle_read_context_facts(context);

    if technical_failure {
        tracing::error!(
            owner = FULFILLMENT_OWNER,
            operation,
            correlation_id = %context.correlation_id,
            tenant_id_length = context_facts.tenant_id_length,
            actor_kind = context_facts.actor_kind,
            actor_id_length = context_facts.actor_id_length,
            claim_count = context_facts.claim_count,
            role_count = context_facts.role_count,
            channel_present = context_facts.channel_present,
            channel_length = ?context_facts.channel_length,
            locale_length = context_facts.locale_length,
            causation_id_present = context_facts.causation_id_present,
            causation_id_length = ?context_facts.causation_id_length,
            traceparent_present = context_facts.traceparent_present,
            traceparent_length = ?context_facts.traceparent_length,
            idempotency_key_present = context_facts.idempotency_key_present,
            idempotency_key_length = ?context_facts.idempotency_key_length,
            deadline_ms = ?context_facts.deadline_ms,
            fulfillment_id_present = request_facts.fulfillment_id_present,
            fulfillment_id_non_nil = request_facts.fulfillment_id_non_nil,
            order_id_present = request_facts.order_id_present,
            order_id_non_nil = request_facts.order_id_non_nil,
            customer_id_present = request_facts.customer_id_present,
            customer_id_non_nil = request_facts.customer_id_non_nil,
            status_present = request_facts.status_present,
            status_length = ?request_facts.status_length,
            error_variant = error_facts.error_variant,
            text_field_count = error_facts.text_field_count,
            text_total_length = error_facts.text_total_length,
            uuid_field_count = error_facts.uuid_field_count,
            uuid_non_nil_count = error_facts.uuid_non_nil_count,
            opaque_payload_present = error_facts.opaque_payload_present,
            code,
            retryable,
            boundary = FULFILLMENT_LIFECYCLE_READ_BOUNDARY,
            "fulfillment lifecycle read failed with bounded diagnostics"
        );
    } else {
        tracing::warn!(
            owner = FULFILLMENT_OWNER,
            operation,
            correlation_id = %context.correlation_id,
            tenant_id_length = context_facts.tenant_id_length,
            actor_kind = context_facts.actor_kind,
            actor_id_length = context_facts.actor_id_length,
            claim_count = context_facts.claim_count,
            role_count = context_facts.role_count,
            channel_present = context_facts.channel_present,
            channel_length = ?context_facts.channel_length,
            locale_length = context_facts.locale_length,
            causation_id_present = context_facts.causation_id_present,
            causation_id_length = ?context_facts.causation_id_length,
            traceparent_present = context_facts.traceparent_present,
            traceparent_length = ?context_facts.traceparent_length,
            idempotency_key_present = context_facts.idempotency_key_present,
            idempotency_key_length = ?context_facts.idempotency_key_length,
            deadline_ms = ?context_facts.deadline_ms,
            fulfillment_id_present = request_facts.fulfillment_id_present,
            fulfillment_id_non_nil = request_facts.fulfillment_id_non_nil,
            order_id_present = request_facts.order_id_present,
            order_id_non_nil = request_facts.order_id_non_nil,
            customer_id_present = request_facts.customer_id_present,
            customer_id_non_nil = request_facts.customer_id_non_nil,
            status_present = request_facts.status_present,
            status_length = ?request_facts.status_length,
            error_variant = error_facts.error_variant,
            text_field_count = error_facts.text_field_count,
            text_total_length = error_facts.text_total_length,
            uuid_field_count = error_facts.uuid_field_count,
            uuid_non_nil_count = error_facts.uuid_non_nil_count,
            opaque_payload_present = error_facts.opaque_payload_present,
            code,
            retryable,
            boundary = FULFILLMENT_LIFECYCLE_READ_BOUNDARY,
            "fulfillment lifecycle read was rejected with bounded diagnostics"
        );
    }

    if let FulfillmentError::OwnerPort(stock) = &error {
        return crate::error::owner_port_error(stock);
    }
    PortError::new(kind, code, message, retryable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortActor, PortContext};

    #[tokio::test]
    async fn execute_fulfillment_read_maps_wall_clock_timeout_to_typed_timeout() {
        let context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::service("test.fulfillment-read-timeout"),
            "en",
            "test-fulfillment-read-timeout",
        )
        .with_deadline(Duration::from_millis(1));

        let result = execute_fulfillment_read(
            &context,
            "timeout_test",
            None,
            None,
            None,
            None,
            std::future::pending::<Result<(), FulfillmentError>>(),
        )
        .await;

        let error = result.expect_err("pending lifecycle read must hit the wall-clock deadline");
        assert_eq!(error.kind, PortErrorKind::Timeout);
        assert_eq!(error.code, "fulfillment.deadline_exceeded");
        assert!(error.retryable);
    }
}
