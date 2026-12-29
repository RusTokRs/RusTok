use std::sync::Arc;

use chrono::{DateTime, Duration, FixedOffset, Utc};
use rust_decimal::Decimal;
use rustok_api::{PortActor, PortContext, PortError, PortErrorKind};
use rustok_core::events::TransactionalEventBus;
use rustok_core::generate_id;
use rustok_marketplace_balance_ports::MarketplaceLedgerCommandPort;
use rustok_order_ports::{
    CheckoutOrderProjectionReadPort, OrderResponse, ReadCheckoutOrderProjectionRequest,
    validate_checkout_order_projection_response,
};
use rustok_payment_ports::{
    CheckoutPaymentIdentity, PaymentAdminReadPort, PaymentCollectionResponse,
    PaymentCollectionStatusKind, validate_checkout_payment_response,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect, Set,
    sea_query::{Expr, ExprTrait},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::entities::marketplace_paid_event_inbox;

use super::{
    CheckoutMarketplaceFinancialError, CheckoutMarketplaceFinancialStage, CheckoutOperationError,
    CheckoutOperationJournal, CheckoutOperationStage, CheckoutOrderPlanError,
    CheckoutOrderPlanJournal, CheckoutPaymentCapturedState,
};

const INBOX_LEASE_SECONDS: i64 = 60;
const MAX_SWEEP_ITEMS: u64 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarketplacePaidEventStatus {
    Received,
    Processing,
    RetryableError,
    OperatorReview,
    Processed,
}

impl MarketplacePaidEventStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Received => "received",
            Self::Processing => "processing",
            Self::RetryableError => "retryable_error",
            Self::OperatorReview => "operator_review",
            Self::Processed => "processed",
        }
    }
}

#[derive(Clone, Debug)]
pub struct IngestMarketplacePaidEvent {
    pub tenant_id: Uuid,
    pub event_source: String,
    pub event_id: String,
    pub checkout_operation_id: Uuid,
    pub order_id: Uuid,
    pub payment_collection_id: Uuid,
    pub captured_at: DateTime<FixedOffset>,
    pub currency_code: String,
    pub captured_amount: Decimal,
}

#[derive(Clone, Debug, Default)]
pub struct MarketplacePaidEventSweepReport {
    pub selected: usize,
    pub processed: usize,
    pub retryable_failures: usize,
    pub operator_review_failures: usize,
    pub failures: Vec<MarketplacePaidEventSweepFailure>,
}

#[derive(Clone, Debug)]
pub struct MarketplacePaidEventSweepFailure {
    pub inbox_id: Uuid,
    pub retryable: bool,
    pub message: String,
}

#[derive(Debug, Error)]
pub enum MarketplacePaidEventInboxError {
    #[error("marketplace paid-event validation failed: {0}")]
    Validation(String),
    #[error("marketplace paid-event is not ready: {0}")]
    NotReady(String),
    #[error("marketplace paid-event conflict: {0}")]
    Conflict(String),
    #[error("marketplace paid-event is busy: {0}")]
    Busy(String),
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
    #[error(transparent)]
    Operation(#[from] CheckoutOperationError),
    #[error(transparent)]
    Plan(#[from] CheckoutOrderPlanError),
    #[error("marketplace paid-event selected Order read failed (retryable={retryable})")]
    OrderOwnerRead { retryable: bool },
    #[error("marketplace paid-event selected Payment read failed (retryable={retryable})")]
    PaymentOwnerRead { retryable: bool },
    #[error(transparent)]
    Financial(#[from] CheckoutMarketplaceFinancialError),
}

impl MarketplacePaidEventInboxError {
    pub fn retryable(&self) -> bool {
        match self {
            Self::NotReady(_) | Self::Busy(_) | Self::Database(_) => true,
            Self::Operation(CheckoutOperationError::Database(_))
            | Self::Plan(CheckoutOrderPlanError::Database(_)) => true,
            Self::Operation(CheckoutOperationError::NotFound(_))
            | Self::Plan(CheckoutOrderPlanError::NotFound(_)) => true,
            Self::OrderOwnerRead { retryable } | Self::PaymentOwnerRead { retryable } => *retryable,
            Self::Financial(error) => error.retryable(),
            _ => false,
        }
    }

    pub fn code(&self) -> String {
        match self {
            Self::Validation(_) => "marketplace_paid_event.validation".to_string(),
            Self::NotReady(_) => "marketplace_paid_event.not_ready".to_string(),
            Self::Conflict(_) => "marketplace_paid_event.conflict".to_string(),
            Self::Busy(_) => "marketplace_paid_event.busy".to_string(),
            Self::Database(_)
            | Self::Operation(CheckoutOperationError::Database(_))
            | Self::Plan(CheckoutOrderPlanError::Database(_)) => {
                "marketplace_paid_event.storage_unavailable".to_string()
            }
            Self::OrderOwnerRead { retryable: true } => {
                "marketplace_paid_event.order_owner_unavailable".to_string()
            }
            Self::OrderOwnerRead { retryable: false } => {
                "marketplace_paid_event.order_owner_conflict".to_string()
            }
            Self::PaymentOwnerRead { retryable: true } => {
                "marketplace_paid_event.payment_owner_unavailable".to_string()
            }
            Self::PaymentOwnerRead { retryable: false } => {
                "marketplace_paid_event.payment_owner_conflict".to_string()
            }
            Self::Financial(error) => error.code(),
            _ => "marketplace_paid_event.authoritative_state_conflict".to_string(),
        }
    }
}

pub type MarketplacePaidEventInboxResult<T> = Result<T, MarketplacePaidEventInboxError>;

#[derive(Clone)]
pub struct MarketplacePaidEventInboxJournal {
    db: DatabaseConnection,
}

impl MarketplacePaidEventInboxJournal {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub async fn ingest(
        &self,
        input: IngestMarketplacePaidEvent,
    ) -> MarketplacePaidEventInboxResult<marketplace_paid_event_inbox::Model> {
        let input = normalize_input(input)?;
        tracing::debug!(
            tenant_id = %input.tenant_id,
            event_source = %input.event_source,
            event_id = %input.event_id,
            checkout_operation_id = %input.checkout_operation_id,
            "MarketplacePaidEventInboxJournal::ingest entry"
        );
        if let Some(existing) = self
            .find_by_source_event(
                input.tenant_id,
                input.event_source.as_str(),
                input.event_id.as_str(),
            )
            .await?
        {
            ensure_same_event(&existing, &input)?;
            return Ok(existing);
        }

        let now = Utc::now().fixed_offset();
        let insert = marketplace_paid_event_inbox::ActiveModel {
            id: Set(generate_id()),
            tenant_id: Set(input.tenant_id),
            event_source: Set(input.event_source.clone()),
            event_id: Set(input.event_id.clone()),
            event_hash: Set(input.event_hash.clone()),
            checkout_operation_id: Set(input.checkout_operation_id),
            order_id: Set(input.order_id),
            payment_collection_id: Set(input.payment_collection_id),
            captured_at: Set(input.captured_at),
            currency_code: Set(input.currency_code.clone()),
            captured_amount: Set(input.captured_amount),
            status: Set(MarketplacePaidEventStatus::Received.as_str().to_string()),
            attempt_count: Set(0),
            lease_owner: Set(None),
            lease_expires_at: Set(None),
            last_error_code: Set(None),
            last_error_message: Set(None),
            created_at: Set(now),
            updated_at: Set(now),
            processed_at: Set(None),
        }
        .insert(&self.db)
        .await;
        match insert {
            Ok(model) => Ok(model),
            Err(error) => {
                if let Some(existing) = self
                    .find_by_source_event(
                        input.tenant_id,
                        input.event_source.as_str(),
                        input.event_id.as_str(),
                    )
                    .await?
                {
                    ensure_same_event(&existing, &input)?;
                    Ok(existing)
                } else {
                    Err(error.into())
                }
            }
        }
    }

    pub async fn get(
        &self,
        tenant_id: Uuid,
        inbox_id: Uuid,
    ) -> MarketplacePaidEventInboxResult<marketplace_paid_event_inbox::Model> {
        if tenant_id.is_nil() || inbox_id.is_nil() {
            return Err(MarketplacePaidEventInboxError::Validation(
                "tenant_id and inbox_id must not be nil".to_string(),
            ));
        }
        marketplace_paid_event_inbox::Entity::find_by_id(inbox_id)
            .filter(marketplace_paid_event_inbox::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or_else(|| {
                MarketplacePaidEventInboxError::Conflict(format!(
                    "inbox row {inbox_id} was not found for tenant {tenant_id}"
                ))
            })
    }

    pub async fn claim(
        &self,
        tenant_id: Uuid,
        inbox_id: Uuid,
        lease_owner: impl Into<String>,
    ) -> MarketplacePaidEventInboxResult<Option<marketplace_paid_event_inbox::Model>> {
        if tenant_id.is_nil() || inbox_id.is_nil() {
            return Err(MarketplacePaidEventInboxError::Validation(
                "tenant_id and inbox_id must not be nil".to_string(),
            ));
        }
        let lease_owner = normalize_text(lease_owner.into(), 191, "lease_owner")?;
        let now = Utc::now().fixed_offset();
        let expires_at = now + Duration::seconds(INBOX_LEASE_SECONDS);
        let claimable = Condition::any()
            .add(marketplace_paid_event_inbox::Column::Status.is_in([
                MarketplacePaidEventStatus::Received.as_str(),
                MarketplacePaidEventStatus::RetryableError.as_str(),
            ]))
            .add(
                Condition::all()
                    .add(
                        marketplace_paid_event_inbox::Column::Status
                            .eq(MarketplacePaidEventStatus::Processing.as_str()),
                    )
                    .add(marketplace_paid_event_inbox::Column::LeaseExpiresAt.lte(now)),
            );
        let update = marketplace_paid_event_inbox::Entity::update_many()
            .col_expr(
                marketplace_paid_event_inbox::Column::Status,
                Expr::value(MarketplacePaidEventStatus::Processing.as_str()),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::AttemptCount,
                Expr::col(marketplace_paid_event_inbox::Column::AttemptCount).add(1),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LeaseOwner,
                Expr::value(Some(lease_owner)),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LeaseExpiresAt,
                Expr::value(Some(expires_at)),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LastErrorCode,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LastErrorMessage,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::UpdatedAt,
                Expr::value(now),
            )
            .filter(marketplace_paid_event_inbox::Column::TenantId.eq(tenant_id))
            .filter(marketplace_paid_event_inbox::Column::Id.eq(inbox_id))
            .filter(claimable)
            .exec(&self.db)
            .await?;
        if update.rows_affected == 0 {
            return Ok(None);
        }
        self.get(tenant_id, inbox_id).await.map(Some)
    }

    pub async fn mark_processed(
        &self,
        tenant_id: Uuid,
        inbox_id: Uuid,
        lease_owner: impl Into<String>,
    ) -> MarketplacePaidEventInboxResult<marketplace_paid_event_inbox::Model> {
        if tenant_id.is_nil() || inbox_id.is_nil() {
            return Err(MarketplacePaidEventInboxError::Validation(
                "tenant_id and inbox_id must not be nil".to_string(),
            ));
        }
        let lease_owner = normalize_text(lease_owner.into(), 191, "lease_owner")?;
        let now = Utc::now().fixed_offset();
        let update = marketplace_paid_event_inbox::Entity::update_many()
            .col_expr(
                marketplace_paid_event_inbox::Column::Status,
                Expr::value(MarketplacePaidEventStatus::Processed.as_str()),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LeaseOwner,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LeaseExpiresAt,
                Expr::value(Option::<DateTime<FixedOffset>>::None),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LastErrorCode,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LastErrorMessage,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::ProcessedAt,
                Expr::value(Some(now)),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::UpdatedAt,
                Expr::value(now),
            )
            .filter(marketplace_paid_event_inbox::Column::TenantId.eq(tenant_id))
            .filter(marketplace_paid_event_inbox::Column::Id.eq(inbox_id))
            .filter(
                marketplace_paid_event_inbox::Column::Status
                    .eq(MarketplacePaidEventStatus::Processing.as_str()),
            )
            .filter(marketplace_paid_event_inbox::Column::LeaseOwner.eq(lease_owner))
            .filter(marketplace_paid_event_inbox::Column::LeaseExpiresAt.gt(now))
            .exec(&self.db)
            .await?;
        if update.rows_affected == 0 {
            let current = self.get(tenant_id, inbox_id).await?;
            if current.status == MarketplacePaidEventStatus::Processed.as_str() {
                return Ok(current);
            }
            return Err(MarketplacePaidEventInboxError::Conflict(format!(
                "inbox row {inbox_id} lost its processing lease before completion"
            )));
        }
        self.get(tenant_id, inbox_id).await
    }

    pub async fn mark_failure(
        &self,
        tenant_id: Uuid,
        inbox_id: Uuid,
        lease_owner: impl Into<String>,
        retryable: bool,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> MarketplacePaidEventInboxResult<marketplace_paid_event_inbox::Model> {
        if tenant_id.is_nil() || inbox_id.is_nil() {
            return Err(MarketplacePaidEventInboxError::Validation(
                "tenant_id and inbox_id must not be nil".to_string(),
            ));
        }
        let lease_owner = normalize_text(lease_owner.into(), 191, "lease_owner")?;
        let code = normalize_text(code.into(), 100, "error_code")?;
        let message = normalize_text(message.into(), 2000, "error_message")?;
        let now = Utc::now().fixed_offset();
        let status = if retryable {
            MarketplacePaidEventStatus::RetryableError
        } else {
            MarketplacePaidEventStatus::OperatorReview
        };
        let update = marketplace_paid_event_inbox::Entity::update_many()
            .col_expr(
                marketplace_paid_event_inbox::Column::Status,
                Expr::value(status.as_str()),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LeaseOwner,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LeaseExpiresAt,
                Expr::value(Option::<DateTime<FixedOffset>>::None),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LastErrorCode,
                Expr::value(Some(code)),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::LastErrorMessage,
                Expr::value(Some(message)),
            )
            .col_expr(
                marketplace_paid_event_inbox::Column::UpdatedAt,
                Expr::value(now),
            )
            .filter(marketplace_paid_event_inbox::Column::TenantId.eq(tenant_id))
            .filter(marketplace_paid_event_inbox::Column::Id.eq(inbox_id))
            .filter(
                marketplace_paid_event_inbox::Column::Status
                    .eq(MarketplacePaidEventStatus::Processing.as_str()),
            )
            .filter(marketplace_paid_event_inbox::Column::LeaseOwner.eq(lease_owner))
            .exec(&self.db)
            .await?;
        if update.rows_affected == 0 {
            return Err(MarketplacePaidEventInboxError::Conflict(format!(
                "inbox row {inbox_id} could not persist processing failure"
            )));
        }
        self.get(tenant_id, inbox_id).await
    }

    pub async fn list_recoverable(
        &self,
        limit: u64,
    ) -> MarketplacePaidEventInboxResult<Vec<marketplace_paid_event_inbox::Model>> {
        let now = Utc::now().fixed_offset();
        let recoverable = Condition::any()
            .add(marketplace_paid_event_inbox::Column::Status.is_in([
                MarketplacePaidEventStatus::Received.as_str(),
                MarketplacePaidEventStatus::RetryableError.as_str(),
            ]))
            .add(
                Condition::all()
                    .add(
                        marketplace_paid_event_inbox::Column::Status
                            .eq(MarketplacePaidEventStatus::Processing.as_str()),
                    )
                    .add(marketplace_paid_event_inbox::Column::LeaseExpiresAt.lte(now)),
            );
        marketplace_paid_event_inbox::Entity::find()
            .filter(recoverable)
            .order_by_asc(marketplace_paid_event_inbox::Column::UpdatedAt)
            .order_by_asc(marketplace_paid_event_inbox::Column::Id)
            .limit(limit.clamp(1, MAX_SWEEP_ITEMS))
            .all(&self.db)
            .await
            .map_err(Into::into)
    }

    async fn find_by_source_event(
        &self,
        tenant_id: Uuid,
        event_source: &str,
        event_id: &str,
    ) -> MarketplacePaidEventInboxResult<Option<marketplace_paid_event_inbox::Model>> {
        if tenant_id.is_nil() {
            return Ok(None);
        }
        marketplace_paid_event_inbox::Entity::find()
            .filter(marketplace_paid_event_inbox::Column::TenantId.eq(tenant_id))
            .filter(marketplace_paid_event_inbox::Column::EventSource.eq(event_source))
            .filter(marketplace_paid_event_inbox::Column::EventId.eq(event_id))
            .one(&self.db)
            .await
            .map_err(Into::into)
    }
}

pub struct MarketplacePaidEventInboxService {
    journal: MarketplacePaidEventInboxJournal,
    operation_journal: CheckoutOperationJournal,
    plan_journal: CheckoutOrderPlanJournal,
    order_projection: Option<Arc<dyn CheckoutOrderProjectionReadPort>>,
    payment_read: Option<Arc<dyn PaymentAdminReadPort>>,
    financial_stage: CheckoutMarketplaceFinancialStage,
}

impl MarketplacePaidEventInboxService {
    pub fn new(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        ledger_port: Arc<dyn MarketplaceLedgerCommandPort>,
        order_projection: Option<Arc<dyn CheckoutOrderProjectionReadPort>>,
        payment_read: Option<Arc<dyn PaymentAdminReadPort>>,
    ) -> Self {
        Self {
            journal: MarketplacePaidEventInboxJournal::new(db.clone()),
            operation_journal: CheckoutOperationJournal::new(db.clone(), event_bus.clone()),
            plan_journal: CheckoutOrderPlanJournal::new(db.clone()),
            order_projection,
            payment_read,
            financial_stage: CheckoutMarketplaceFinancialStage::new(db, ledger_port),
        }
    }

    pub(super) async fn read_selected_payment(
        &self,
        context: PortContext,
        tenant_id: Uuid,
        collection_id: Uuid,
    ) -> MarketplacePaidEventInboxResult<PaymentCollectionResponse> {
        super::marketplace_payment_read::read_collection(
            self.payment_read.as_deref(),
            context,
            tenant_id,
            collection_id,
        )
        .await
        .map_err(|error| MarketplacePaidEventInboxError::PaymentOwnerRead {
            retryable: error.retryable || error.kind == PortErrorKind::NotFound,
        })
    }

    pub async fn ingest_and_process(
        &self,
        input: IngestMarketplacePaidEvent,
    ) -> MarketplacePaidEventInboxResult<marketplace_paid_event_inbox::Model> {
        let event = self.journal.ingest(input).await?;
        self.process(event.tenant_id, event.id).await
    }

    pub async fn process(
        &self,
        tenant_id: Uuid,
        inbox_id: Uuid,
    ) -> MarketplacePaidEventInboxResult<marketplace_paid_event_inbox::Model> {
        if tenant_id.is_nil() || inbox_id.is_nil() {
            return Err(MarketplacePaidEventInboxError::Validation(
                "tenant_id and inbox_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            inbox_id = %inbox_id,
            "MarketplacePaidEventInboxService::process entry"
        );
        let current = self.journal.get(tenant_id, inbox_id).await?;
        if current.status == MarketplacePaidEventStatus::Processed.as_str() {
            return Ok(current);
        }
        if current.status == MarketplacePaidEventStatus::OperatorReview.as_str() {
            return Err(MarketplacePaidEventInboxError::Conflict(format!(
                "inbox row {inbox_id} requires operator review"
            )));
        }

        let lease_owner = format!("marketplace-paid-event:{inbox_id}:{}", Uuid::new_v4());
        let Some(claimed) = self
            .journal
            .claim(tenant_id, inbox_id, lease_owner.as_str())
            .await?
        else {
            let current = self.journal.get(tenant_id, inbox_id).await?;
            if current.status == MarketplacePaidEventStatus::Processed.as_str() {
                return Ok(current);
            }
            return Err(MarketplacePaidEventInboxError::Busy(format!(
                "inbox row {inbox_id} is status `{}` with lease owner {}",
                current.status,
                current.lease_owner.as_deref().unwrap_or("none")
            )));
        };

        match self
            .load_and_post(tenant_id, lease_owner.as_str(), &claimed)
            .await
        {
            Ok(()) => {
                self.journal
                    .mark_processed(tenant_id, inbox_id, lease_owner)
                    .await
            }
            Err(error) => {
                let retryable = error.retryable();
                let code = error.code();
                let message = error.to_string();
                self.journal
                    .mark_failure(tenant_id, inbox_id, lease_owner, retryable, code, message)
                    .await?;
                Err(error)
            }
        }
    }

    pub async fn sweep(
        &self,
        limit: u64,
    ) -> MarketplacePaidEventInboxResult<MarketplacePaidEventSweepReport> {
        let events = self.journal.list_recoverable(limit).await?;
        let mut report = MarketplacePaidEventSweepReport {
            selected: events.len(),
            ..Default::default()
        };
        for event in events {
            match self.process(event.tenant_id, event.id).await {
                Ok(_) => report.processed += 1,
                Err(error) => {
                    let retryable = error.retryable();
                    if retryable {
                        report.retryable_failures += 1;
                    } else {
                        report.operator_review_failures += 1;
                    }
                    report.failures.push(MarketplacePaidEventSweepFailure {
                        inbox_id: event.id,
                        retryable,
                        message: error.to_string(),
                    });
                }
            }
        }
        Ok(report)
    }

    async fn load_and_post(
        &self,
        tenant_id: Uuid,
        lease_owner: &str,
        event: &marketplace_paid_event_inbox::Model,
    ) -> MarketplacePaidEventInboxResult<()> {
        let operation = self
            .operation_journal
            .get(tenant_id, event.checkout_operation_id)
            .await?;
        if operation.order_id != Some(event.order_id)
            || operation.payment_collection_id != Some(event.payment_collection_id)
        {
            return Err(MarketplacePaidEventInboxError::Conflict(format!(
                "paid event {} does not match checkout operation order/payment identity",
                event.id
            )));
        }
        if !matches!(
            operation.stage.as_str(),
            stage if stage == CheckoutOperationStage::PaymentCaptured.as_str()
                || stage == CheckoutOperationStage::FulfillmentCreated.as_str()
                || stage == CheckoutOperationStage::CartCompleted.as_str()
                || stage == CheckoutOperationStage::Completed.as_str()
        ) {
            return Err(MarketplacePaidEventInboxError::NotReady(format!(
                "checkout operation {} is still at `{}`",
                operation.id, operation.stage
            )));
        }
        if matches!(operation.status.as_str(), "failed" | "compensated") {
            return Err(MarketplacePaidEventInboxError::Conflict(format!(
                "checkout operation {} is terminal with status `{}`",
                operation.id, operation.status
            )));
        }

        let plan = self
            .plan_journal
            .find_bound(
                tenant_id,
                event.checkout_operation_id,
                operation.snapshot_hash.as_deref(),
            )
            .await?
            .ok_or(CheckoutOrderPlanError::NotFound(
                event.checkout_operation_id,
            ))?;
        let order = read_paid_order_projection(
            self.order_projection.as_deref(),
            tenant_id,
            event.id,
            ReadCheckoutOrderProjectionRequest {
                checkout_operation_id: event.checkout_operation_id,
                expected_order_id: event.order_id,
                expected_cart_id: operation.cart_id,
                locale: Some(plan.payload.context.locale.clone()),
                fallback_locale: Some(plan.payload.context.default_locale.clone()),
            },
            plan.payload.channel_slug.as_deref(),
        )
        .await?;
        let payment = self
            .read_selected_payment(
                super::marketplace_payment_read::payment_read_context(
                    tenant_id,
                    format!("marketplace-paid-event:{}", event.id),
                    event.checkout_operation_id,
                    Some(plan.payload.context.locale.as_str()),
                    plan.payload.channel_slug.as_deref(),
                ),
                tenant_id,
                event.payment_collection_id,
            )
            .await?;
        validate_authoritative_state(event, &operation, &plan, &order, &payment)?;

        self.financial_stage
            .post_after_capture_if_present(
                tenant_id,
                event.checkout_operation_id,
                lease_owner,
                &CheckoutPaymentCapturedState {
                    operation_id: event.checkout_operation_id,
                    order,
                    plan,
                    payment_collection: payment,
                },
            )
            .await?;
        Ok(())
    }
}

#[derive(Clone)]
struct NormalizedPaidEvent {
    tenant_id: Uuid,
    event_source: String,
    event_id: String,
    event_hash: String,
    checkout_operation_id: Uuid,
    order_id: Uuid,
    payment_collection_id: Uuid,
    captured_at: DateTime<FixedOffset>,
    currency_code: String,
    captured_amount: Decimal,
}

fn normalize_input(
    input: IngestMarketplacePaidEvent,
) -> MarketplacePaidEventInboxResult<NormalizedPaidEvent> {
    if input.tenant_id.is_nil()
        || input.checkout_operation_id.is_nil()
        || input.order_id.is_nil()
        || input.payment_collection_id.is_nil()
    {
        return Err(MarketplacePaidEventInboxError::Validation(
            "tenant, checkout operation, order, and payment identities must not be nil".to_string(),
        ));
    }
    let event_source =
        normalize_text(input.event_source, 100, "event_source")?.to_ascii_lowercase();
    let event_id = normalize_text(input.event_id, 191, "event_id")?;
    let currency_code = input.currency_code.trim().to_ascii_uppercase();
    if currency_code.len() != 3 || !currency_code.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        return Err(MarketplacePaidEventInboxError::Validation(
            "currency_code must be a three-letter alphabetic code".to_string(),
        ));
    }
    if input.captured_amount <= Decimal::ZERO {
        return Err(MarketplacePaidEventInboxError::Validation(
            "captured_amount must be positive".to_string(),
        ));
    }
    let event_hash = paid_event_hash(
        input.tenant_id,
        event_source.as_str(),
        event_id.as_str(),
        input.checkout_operation_id,
        input.order_id,
        input.payment_collection_id,
        input.captured_at,
        currency_code.as_str(),
        input.captured_amount,
    );
    Ok(NormalizedPaidEvent {
        tenant_id: input.tenant_id,
        event_source,
        event_id,
        event_hash,
        checkout_operation_id: input.checkout_operation_id,
        order_id: input.order_id,
        payment_collection_id: input.payment_collection_id,
        captured_at: input.captured_at,
        currency_code,
        captured_amount: input.captured_amount,
    })
}

fn ensure_same_event(
    existing: &marketplace_paid_event_inbox::Model,
    input: &NormalizedPaidEvent,
) -> MarketplacePaidEventInboxResult<()> {
    if existing.event_hash != input.event_hash
        || existing.checkout_operation_id != input.checkout_operation_id
        || existing.order_id != input.order_id
        || existing.payment_collection_id != input.payment_collection_id
        || existing.captured_at != input.captured_at
        || existing.currency_code != input.currency_code
        || existing.captured_amount != input.captured_amount
    {
        return Err(MarketplacePaidEventInboxError::Conflict(format!(
            "event `{}/{}` is already bound to different normalized payment facts",
            input.event_source, input.event_id
        )));
    }
    Ok(())
}

fn order_read_failure(error: PortError) -> MarketplacePaidEventInboxError {
    MarketplacePaidEventInboxError::OrderOwnerRead {
        retryable: error.retryable || error.kind == PortErrorKind::NotFound,
    }
}

async fn read_paid_order_projection(
    owner: Option<&dyn CheckoutOrderProjectionReadPort>,
    tenant_id: Uuid,
    inbox_id: Uuid,
    request: ReadCheckoutOrderProjectionRequest,
    channel: Option<&str>,
) -> MarketplacePaidEventInboxResult<OrderResponse> {
    let owner = owner.ok_or(MarketplacePaidEventInboxError::OrderOwnerRead { retryable: true })?;
    let mut context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("commerce-marketplace-paid-event"),
        request
            .locale
            .as_deref()
            .unwrap_or(rustok_api::PLATFORM_FALLBACK_LOCALE),
        format!("marketplace-paid-event:{inbox_id}"),
    )
    .with_causation_id(request.checkout_operation_id.to_string())
    .with_deadline(std::time::Duration::from_secs(5));
    if let Some(channel) = channel {
        context = context.with_channel(channel);
    }
    let order = owner
        .read_checkout_order(context, request.clone())
        .await
        .map_err(order_read_failure)?;
    validate_checkout_order_projection_response(tenant_id, &request, &order)
        .map_err(order_read_failure)?;
    Ok(order)
}

fn validate_authoritative_state(
    event: &marketplace_paid_event_inbox::Model,
    operation: &crate::entities::checkout_operation::Model,
    plan: &super::CheckoutOrderPlanRecord,
    order: &OrderResponse,
    payment: &PaymentCollectionResponse,
) -> MarketplacePaidEventInboxResult<()> {
    let operation_id = event.checkout_operation_id.to_string();
    let order_operation_id = order
        .metadata
        .get("checkout")
        .and_then(|value| value.get("operation_id"))
        .and_then(Value::as_str);
    let identity = CheckoutPaymentIdentity {
        checkout_operation_id: event.checkout_operation_id,
        cart_id: operation.cart_id,
        order_id: event.order_id,
        customer_id: order.customer_id,
        currency_code: order.currency_code.clone(),
        amount: order.total_amount,
        order_plan_hash: plan.plan_hash.clone(),
    };
    let order_snapshot_hash = order
        .metadata
        .pointer("/checkout/snapshot_hash")
        .and_then(Value::as_str);
    if operation.tenant_id != event.tenant_id
        || plan.tenant_id != event.tenant_id
        || plan.checkout_operation_id != event.checkout_operation_id
        || order.tenant_id != event.tenant_id
        || order.id != event.order_id
        || order_operation_id != Some(operation_id.as_str())
        || operation.snapshot_hash.as_deref() != Some(plan.snapshot_hash.as_str())
        || order_snapshot_hash != Some(plan.snapshot_hash.as_str())
        || validate_checkout_payment_response(
            event.tenant_id,
            &identity,
            Some(event.payment_collection_id),
            payment,
        )
        .is_err()
        || payment.status_kind() != PaymentCollectionStatusKind::Captured
        || payment.captured_amount != identity.amount
        || payment.captured_at.map(|value| value.fixed_offset()) != Some(event.captured_at)
        || !payment
            .currency_code
            .eq_ignore_ascii_case(event.currency_code.as_str())
        || payment.captured_amount != event.captured_amount
    {
        return Err(MarketplacePaidEventInboxError::Conflict(format!(
            "paid event {} does not match authoritative checkout, order, plan, or payment state",
            event.id
        )));
    }
    Ok(())
}

fn normalize_text(
    value: String,
    max_len: usize,
    field: &str,
) -> MarketplacePaidEventInboxResult<String> {
    let value = value.trim().to_string();
    if value.is_empty() || value.len() > max_len {
        return Err(MarketplacePaidEventInboxError::Validation(format!(
            "{field} must contain 1 to {max_len} bytes"
        )));
    }
    Ok(value)
}

#[allow(clippy::too_many_arguments)]
fn paid_event_hash(
    tenant_id: Uuid,
    event_source: &str,
    event_id: &str,
    checkout_operation_id: Uuid,
    order_id: Uuid,
    payment_collection_id: Uuid,
    captured_at: DateTime<FixedOffset>,
    currency_code: &str,
    captured_amount: Decimal,
) -> String {
    let mut hasher = Sha256::new();
    for part in [
        tenant_id.to_string(),
        event_source.to_string(),
        event_id.to_string(),
        checkout_operation_id.to_string(),
        order_id.to_string(),
        payment_collection_id.to_string(),
        captured_at.timestamp_micros().to_string(),
        currency_code.to_string(),
        captured_amount.normalize().to_string(),
    ] {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SelectedProjection {
        seen: std::sync::Mutex<Vec<(PortContext, ReadCheckoutOrderProjectionRequest)>>,
        response: Result<OrderResponse, PortError>,
    }

    #[async_trait::async_trait]
    impl CheckoutOrderProjectionReadPort for SelectedProjection {
        async fn read_checkout_order(
            &self,
            context: PortContext,
            request: ReadCheckoutOrderProjectionRequest,
        ) -> Result<OrderResponse, PortError> {
            self.seen.lock().unwrap().push((context, request));
            self.response.clone()
        }
    }

    #[tokio::test]
    async fn paid_event_requires_the_selected_exact_checkout_projection() {
        let tenant_id = Uuid::new_v4();
        let inbox_id = Uuid::new_v4();
        let request = ReadCheckoutOrderProjectionRequest {
            checkout_operation_id: Uuid::new_v4(),
            expected_order_id: Uuid::new_v4(),
            expected_cart_id: Uuid::new_v4(),
            locale: Some("ru".into()),
            fallback_locale: Some("en".into()),
        };
        let now = Utc::now();
        let response = OrderResponse {
            id: request.expected_order_id,
            tenant_id,
            status: "paid".into(),
            payment_id: None,
            payment_method: None,
            channel_id: None,
            channel_slug: None,
            customer_id: None,
            currency_code: "EUR".into(),
            subtotal_amount: Decimal::ONE,
            adjustment_total: Decimal::ZERO,
            shipping_total: Decimal::ZERO,
            total_amount: Decimal::ONE,
            tax_total: Decimal::ZERO,
            tax_included: false,
            metadata: serde_json::json!({}),
            tracking_number: None,
            carrier: None,
            cancellation_reason: None,
            delivered_signature: None,
            created_at: now,
            updated_at: now,
            confirmed_at: Some(now),
            paid_at: Some(now),
            shipped_at: None,
            delivered_at: None,
            cancelled_at: None,
            line_items: vec![],
            adjustments: vec![],
            tax_lines: vec![],
        };
        let unavailable =
            read_paid_order_projection(None, tenant_id, inbox_id, request.clone(), Some("web"))
                .await
                .unwrap_err();
        assert!(unavailable.retryable());
        assert_eq!(
            unavailable.code(),
            "marketplace_paid_event.order_owner_unavailable"
        );

        let selected = SelectedProjection {
            seen: Default::default(),
            response: Ok(response.clone()),
        };
        assert_eq!(
            read_paid_order_projection(
                Some(&selected),
                tenant_id,
                inbox_id,
                request.clone(),
                Some("web")
            )
            .await
            .unwrap()
            .id,
            request.expected_order_id
        );
        {
            let seen = selected.seen.lock().unwrap();
            let [(context, actual)] = seen.as_slice() else {
                panic!("exactly one selected read")
            };
            assert_eq!(actual, &request);
            assert_eq!(context.tenant_id, tenant_id.to_string());
            assert_eq!(
                context.actor,
                PortActor::service("commerce-marketplace-paid-event")
            );
            assert_eq!(context.locale, "ru");
            assert_eq!(context.channel.as_deref(), Some("web"));
            assert_eq!(
                context.causation_id.as_deref(),
                Some(request.checkout_operation_id.to_string().as_str())
            );
            assert_eq!(context.deadline_ms, Some(5000));
        }
        for forged in [
            OrderResponse {
                tenant_id: Uuid::new_v4(),
                ..response.clone()
            },
            OrderResponse {
                id: Uuid::new_v4(),
                ..response.clone()
            },
            OrderResponse {
                status: "unknown".into(),
                ..response.clone()
            },
        ] {
            let selected = SelectedProjection {
                seen: Default::default(),
                response: Ok(forged),
            };
            let error = read_paid_order_projection(
                Some(&selected),
                tenant_id,
                inbox_id,
                request.clone(),
                None,
            )
            .await
            .unwrap_err();
            assert!(!error.retryable());
            assert_eq!(error.code(), "marketplace_paid_event.order_owner_conflict");
        }
        for (error, retryable) in [
            (
                PortError::not_found("fixture.missing", "private storage detail"),
                true,
            ),
            (
                PortError::unavailable("fixture.offline", "private storage detail"),
                true,
            ),
            (
                PortError::conflict("fixture.identity", "private storage detail"),
                false,
            ),
        ] {
            let selected = SelectedProjection {
                seen: Default::default(),
                response: Err(error),
            };
            let error = read_paid_order_projection(
                Some(&selected),
                tenant_id,
                inbox_id,
                request.clone(),
                None,
            )
            .await
            .unwrap_err();
            assert_eq!(error.retryable(), retryable);
            assert!(!error.to_string().contains("private storage detail"));
        }
    }

    #[test]
    fn paid_event_hash_deterministic() {
        let tenant_id = Uuid::new_v4();
        let checkout_operation_id = Uuid::new_v4();
        let order_id = Uuid::new_v4();
        let payment_collection_id = Uuid::new_v4();
        let captured_at = Utc::now().fixed_offset();
        let hash1 = paid_event_hash(
            tenant_id,
            "stripe",
            "evt_1",
            checkout_operation_id,
            order_id,
            payment_collection_id,
            captured_at,
            "USD",
            Decimal::new(1000, 2),
        );
        let hash2 = paid_event_hash(
            tenant_id,
            "stripe",
            "evt_1",
            checkout_operation_id,
            order_id,
            payment_collection_id,
            captured_at,
            "USD",
            Decimal::new(1000, 2),
        );
        assert_eq!(hash1, hash2);
    }
}
