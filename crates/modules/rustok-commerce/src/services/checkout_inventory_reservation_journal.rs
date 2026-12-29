use chrono::Utc;
use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, PortErrorKind};
use rustok_cart_ports::{
    CART_CHECKOUT_TRANSACTION_CLAIM, CartCheckoutLineBindingRequest, CartCheckoutTransactionRequest,
};
use rustok_core::generate_id;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, Set, TransactionTrait, sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;
use uuid::Uuid;

use crate::entities::{checkout_inventory_reservation, checkout_operation};

use super::checkout_operation::{CheckoutOperationStage, CheckoutOperationStatus};

const MAX_EXTERNAL_ID_LENGTH: usize = 191;
const MAX_ERROR_CODE_LENGTH: usize = 100;
const MAX_ERROR_MESSAGE_LENGTH: usize = 2000;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutInventoryReservationStatus {
    Planned,
    Reserved,
    Released,
    Consumed,
}

impl CheckoutInventoryReservationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Reserved => "reserved",
            Self::Released => "released",
            Self::Consumed => "consumed",
        }
    }
}

#[derive(Debug, Error)]
pub enum CheckoutInventoryReservationError {
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("checkout inventory reservation {0} not found")]
    NotFound(Uuid),
    #[error("checkout inventory reservation conflict: {0}")]
    Conflict(String),
    #[error("Cart checkout line binding unavailable or rejected (retryable={retryable})")]
    CartOwner { retryable: bool },
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
}

pub type CheckoutInventoryReservationResult<T> = Result<T, CheckoutInventoryReservationError>;

#[derive(Clone, Debug)]
pub struct PlanCheckoutInventoryReservation {
    pub tenant_id: Uuid,
    pub checkout_operation_id: Uuid,
    pub cart_line_item_id: Uuid,
    pub variant_id: Uuid,
    pub quantity: i32,
}

#[derive(Clone)]
pub struct CheckoutInventoryReservationJournal {
    db: DatabaseConnection,
    cart_transaction: Option<crate::CheckoutCartTransaction>,
}

impl CheckoutInventoryReservationJournal {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            cart_transaction: None,
        }
    }

    pub fn with_cart_transaction_port(
        mut self,
        port: Option<crate::CheckoutCartTransaction>,
    ) -> Self {
        self.cart_transaction = port;
        self
    }

    pub async fn plan(
        &self,
        lease_owner: &str,
        input: PlanCheckoutInventoryReservation,
    ) -> CheckoutInventoryReservationResult<checkout_inventory_reservation::Model> {
        if input.tenant_id.is_nil()
            || input.checkout_operation_id.is_nil()
            || input.cart_line_item_id.is_nil()
            || input.variant_id.is_nil()
        {
            return Err(CheckoutInventoryReservationError::Validation(
                "tenant_id, checkout_operation_id, cart_line_item_id, and variant_id must not be nil UUID".to_string(),
            ));
        }
        if input.quantity <= 0 {
            return Err(CheckoutInventoryReservationError::Validation(
                "reservation quantity must be positive".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %input.tenant_id,
            checkout_operation_id = %input.checkout_operation_id,
            cart_line_item_id = %input.cart_line_item_id,
            variant_id = %input.variant_id,
            quantity = input.quantity,
            "CheckoutInventoryReservationJournal::plan entry"
        );

        let lease_owner = lease_owner.trim();
        if lease_owner.is_empty() || lease_owner.chars().count() > 191 {
            return Err(CheckoutInventoryReservationError::Validation(
                "checkout execution lease owner is invalid".into(),
            ));
        }

        let txn = self.db.begin().await?;
        // Serialize identity creation with all changes of execution admission.
        // SQLite lacks SELECT FOR UPDATE: acquire its writer before any read of
        // this operation. No lease renewal, state transition or event occurs.
        let query = checkout_operation::Entity::find_by_id(input.checkout_operation_id)
            .filter(checkout_operation::Column::TenantId.eq(input.tenant_id));
        let operation = if txn.get_database_backend() == DbBackend::Sqlite {
            checkout_operation::Entity::update_many()
                .col_expr(
                    checkout_operation::Column::UpdatedAt,
                    Expr::col(checkout_operation::Column::UpdatedAt),
                )
                .filter(checkout_operation::Column::Id.eq(input.checkout_operation_id))
                .filter(checkout_operation::Column::TenantId.eq(input.tenant_id))
                .exec(&txn)
                .await?;
            query.one(&txn).await?
        } else {
            query.lock_exclusive().one(&txn).await?
        }
        .ok_or_else(|| {
            CheckoutInventoryReservationError::Conflict(
                "checkout operation was not found in the requested tenant".into(),
            )
        })?;
        require_plan_lease(&operation, lease_owner)?;

        if let Some(existing) = Self::find_by_operation_line_in(
            &txn,
            input.tenant_id,
            input.checkout_operation_id,
            input.cart_line_item_id,
        )
        .await?
        {
            ensure_same_plan(&existing, &input)?;
            if existing.retired_unallocated_at.is_some() {
                return Err(CheckoutInventoryReservationError::Conflict(
                    "checkout inventory intent has been retired".into(),
                ));
            }
            txn.commit().await?;
            return Ok(existing);
        }

        let port = self
            .cart_transaction
            .as_deref()
            .ok_or(CheckoutInventoryReservationError::CartOwner { retryable: true })?;
        let request = CartCheckoutLineBindingRequest {
            checkout: CartCheckoutTransactionRequest {
                checkout_operation_id: operation.id,
                cart_id: operation.cart_id,
            },
            line_item_id: input.cart_line_item_id,
        };
        let deadline = Duration::from_secs(2);
        let context = PortContext::new(
            input.tenant_id.to_string(),
            PortActor::service("rustok-commerce.checkout-inventory"),
            PLATFORM_FALLBACK_LOCALE,
            format!(
                "checkout:{}:line-binding:{}",
                operation.id, input.cart_line_item_id
            ),
        )
        .with_claim(CART_CHECKOUT_TRANSACTION_CLAIM)
        .with_causation_id(operation.id.to_string())
        .with_deadline(deadline);
        let proof = tokio::time::timeout(deadline, port.read_checkout_line_in_tx(&txn, &context, request))
            .await
            .map_err(|_| CheckoutInventoryReservationError::CartOwner { retryable: true })?
            .map_err(|error| {
                tracing::warn!(owner = "rustok_cart", operation = "read_checkout_line_in_tx", error_kind = ?error.kind, retryable = error.retryable, "Cart owner did not confirm checkout line binding");
                if matches!(error.kind, PortErrorKind::NotFound | PortErrorKind::Conflict | PortErrorKind::Validation) {
                    CheckoutInventoryReservationError::Conflict("Cart owner rejected checkout line binding".into())
                } else {
                    CheckoutInventoryReservationError::CartOwner { retryable: error.retryable }
                }
            })?;
        proof
            .validate(input.tenant_id, request, input.variant_id, input.quantity)
            .map_err(|_| {
                CheckoutInventoryReservationError::Conflict(
                    "Cart line binding does not match checkout reservation intent".into(),
                )
            })?;

        require_plan_lease(&operation, lease_owner)?;
        let reservation_id = generate_id();
        let external_id =
            checkout_reservation_external_id(input.checkout_operation_id, input.cart_line_item_id)?;
        let now = Utc::now();
        let model = checkout_inventory_reservation::ActiveModel {
            reservation_id: Set(reservation_id),
            tenant_id: Set(input.tenant_id),
            checkout_operation_id: Set(input.checkout_operation_id),
            cart_line_item_id: Set(input.cart_line_item_id),
            order_line_item_id: Set(None),
            external_id: Set(external_id),
            variant_id: Set(input.variant_id),
            quantity: Set(input.quantity),
            location_id: Set(None),
            status: Set(CheckoutInventoryReservationStatus::Planned
                .as_str()
                .to_string()),
            last_error_code: Set(None),
            last_error_message: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
            released_at: Set(None),
            consumed_at: Set(None),
            retired_unallocated_at: Set(None),
        }
        .insert(&txn)
        .await?;
        txn.commit().await?;
        Ok(model)
    }

    pub async fn get(
        &self,
        tenant_id: Uuid,
        reservation_id: Uuid,
    ) -> CheckoutInventoryReservationResult<checkout_inventory_reservation::Model> {
        if tenant_id.is_nil() || reservation_id.is_nil() {
            return Err(CheckoutInventoryReservationError::Validation(
                "tenant_id and reservation_id must not be nil UUID".to_string(),
            ));
        }
        checkout_inventory_reservation::Entity::find_by_id(reservation_id)
            .filter(checkout_inventory_reservation::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or(CheckoutInventoryReservationError::NotFound(reservation_id))
    }

    pub async fn find_by_operation_line(
        &self,
        tenant_id: Uuid,
        checkout_operation_id: Uuid,
        cart_line_item_id: Uuid,
    ) -> CheckoutInventoryReservationResult<Option<checkout_inventory_reservation::Model>> {
        Self::find_by_operation_line_in(
            &self.db,
            tenant_id,
            checkout_operation_id,
            cart_line_item_id,
        )
        .await
    }

    async fn find_by_operation_line_in<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        checkout_operation_id: Uuid,
        cart_line_item_id: Uuid,
    ) -> CheckoutInventoryReservationResult<Option<checkout_inventory_reservation::Model>> {
        if tenant_id.is_nil() || checkout_operation_id.is_nil() || cart_line_item_id.is_nil() {
            return Ok(None);
        }
        checkout_inventory_reservation::Entity::find()
            .filter(checkout_inventory_reservation::Column::TenantId.eq(tenant_id))
            .filter(
                checkout_inventory_reservation::Column::CheckoutOperationId
                    .eq(checkout_operation_id),
            )
            .filter(checkout_inventory_reservation::Column::CartLineItemId.eq(cart_line_item_id))
            .one(db)
            .await
            .map_err(Into::into)
    }

    pub async fn list_by_operation(
        &self,
        tenant_id: Uuid,
        checkout_operation_id: Uuid,
    ) -> CheckoutInventoryReservationResult<Vec<checkout_inventory_reservation::Model>> {
        if tenant_id.is_nil() || checkout_operation_id.is_nil() {
            return Ok(Vec::new());
        }
        checkout_inventory_reservation::Entity::find()
            .filter(checkout_inventory_reservation::Column::TenantId.eq(tenant_id))
            .filter(
                checkout_inventory_reservation::Column::CheckoutOperationId
                    .eq(checkout_operation_id),
            )
            .order_by_asc(checkout_inventory_reservation::Column::CartLineItemId)
            .all(&self.db)
            .await
            .map_err(Into::into)
    }

    pub async fn mark_reserved(
        &self,
        tenant_id: Uuid,
        reservation_id: Uuid,
        location_id: Uuid,
    ) -> CheckoutInventoryReservationResult<checkout_inventory_reservation::Model> {
        if tenant_id.is_nil() || reservation_id.is_nil() || location_id.is_nil() {
            return Err(CheckoutInventoryReservationError::Validation(
                "tenant_id, reservation_id, and location_id must not be nil UUID".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            reservation_id = %reservation_id,
            location_id = %location_id,
            "CheckoutInventoryReservationJournal::mark_reserved"
        );
        let current = self.get(tenant_id, reservation_id).await?;
        if current.status == CheckoutInventoryReservationStatus::Reserved.as_str() {
            if current.location_id == Some(location_id) {
                return Ok(current);
            }
            return Err(CheckoutInventoryReservationError::Conflict(format!(
                "reservation {} is already bound to another location",
                reservation_id
            )));
        }
        if current.retired_unallocated_at.is_some()
            || current.status != CheckoutInventoryReservationStatus::Planned.as_str()
        {
            return Err(invalid_transition(
                reservation_id,
                current.status.as_str(),
                CheckoutInventoryReservationStatus::Reserved,
            ));
        }

        let update = checkout_inventory_reservation::Entity::update_many()
            .col_expr(
                checkout_inventory_reservation::Column::Status,
                Expr::value(CheckoutInventoryReservationStatus::Reserved.as_str()),
            )
            .col_expr(
                checkout_inventory_reservation::Column::LocationId,
                Expr::value(Some(location_id)),
            )
            .col_expr(
                checkout_inventory_reservation::Column::LastErrorCode,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                checkout_inventory_reservation::Column::LastErrorMessage,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                checkout_inventory_reservation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_inventory_reservation::Column::TenantId.eq(tenant_id))
            .filter(checkout_inventory_reservation::Column::ReservationId.eq(reservation_id))
            .filter(
                checkout_inventory_reservation::Column::Status
                    .eq(CheckoutInventoryReservationStatus::Planned.as_str()),
            )
            .filter(checkout_inventory_reservation::Column::RetiredUnallocatedAt.is_null())
            .exec(&self.db)
            .await?;

        if update.rows_affected != 1 {
            return self
                .resolve_transition_race(
                    tenant_id,
                    reservation_id,
                    CheckoutInventoryReservationStatus::Reserved,
                    Some(location_id),
                )
                .await;
        }
        self.get(tenant_id, reservation_id).await
    }

    /// Terminate an intent only after the selected Inventory owner has
    /// durably excluded allocation. An unallocated intent has no location.
    pub(super) async fn mark_retired_unallocated(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        reservation_id: Uuid,
    ) -> CheckoutInventoryReservationResult<()> {
        let write = checkout_inventory_reservation::Entity::update_many()
            .col_expr(
                checkout_inventory_reservation::Column::RetiredUnallocatedAt,
                Expr::value(Utc::now()),
            )
            .col_expr(
                checkout_inventory_reservation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .col_expr(
                checkout_inventory_reservation::Column::LastErrorCode,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                checkout_inventory_reservation::Column::LastErrorMessage,
                Expr::value(Option::<String>::None),
            )
            .filter(checkout_inventory_reservation::Column::TenantId.eq(tenant_id))
            .filter(checkout_inventory_reservation::Column::CheckoutOperationId.eq(operation_id))
            .filter(checkout_inventory_reservation::Column::ReservationId.eq(reservation_id))
            .filter(
                checkout_inventory_reservation::Column::Status
                    .eq(CheckoutInventoryReservationStatus::Planned.as_str()),
            )
            .filter(checkout_inventory_reservation::Column::RetiredUnallocatedAt.is_null())
            .filter(checkout_inventory_reservation::Column::LocationId.is_null())
            .filter(checkout_inventory_reservation::Column::OrderLineItemId.is_null())
            .exec(&self.db)
            .await?;
        if write.rows_affected == 1 {
            return Ok(());
        }
        let saved = self.get(tenant_id, reservation_id).await?;
        if saved.checkout_operation_id == operation_id && saved.retired_unallocated_at.is_some() {
            return Ok(());
        }
        Err(CheckoutInventoryReservationError::Conflict(
            "checkout inventory retirement does not match the journaled intent".into(),
        ))
    }

    pub async fn mark_released(
        &self,
        tenant_id: Uuid,
        reservation_id: Uuid,
    ) -> CheckoutInventoryReservationResult<checkout_inventory_reservation::Model> {
        self.mark_terminal_disposition(
            tenant_id,
            reservation_id,
            CheckoutInventoryReservationStatus::Released,
        )
        .await
    }

    pub async fn mark_consumed(
        &self,
        tenant_id: Uuid,
        reservation_id: Uuid,
    ) -> CheckoutInventoryReservationResult<checkout_inventory_reservation::Model> {
        self.mark_terminal_disposition(
            tenant_id,
            reservation_id,
            CheckoutInventoryReservationStatus::Consumed,
        )
        .await
    }

    pub async fn record_error(
        &self,
        tenant_id: Uuid,
        reservation_id: Uuid,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> CheckoutInventoryReservationResult<checkout_inventory_reservation::Model> {
        if tenant_id.is_nil() || reservation_id.is_nil() {
            return Err(CheckoutInventoryReservationError::Validation(
                "tenant_id and reservation_id must not be nil UUID".to_string(),
            ));
        }
        let code = normalize_bounded(code.into(), "error code", MAX_ERROR_CODE_LENGTH)?;
        let message = normalize_bounded(message.into(), "error message", MAX_ERROR_MESSAGE_LENGTH)?;
        let update = checkout_inventory_reservation::Entity::update_many()
            .col_expr(
                checkout_inventory_reservation::Column::LastErrorCode,
                Expr::value(Some(code)),
            )
            .col_expr(
                checkout_inventory_reservation::Column::LastErrorMessage,
                Expr::value(Some(message)),
            )
            .col_expr(
                checkout_inventory_reservation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_inventory_reservation::Column::TenantId.eq(tenant_id))
            .filter(checkout_inventory_reservation::Column::ReservationId.eq(reservation_id))
            .filter(checkout_inventory_reservation::Column::RetiredUnallocatedAt.is_null())
            .exec(&self.db)
            .await?;
        let saved = self.get(tenant_id, reservation_id).await?;
        if update.rows_affected == 1 || saved.retired_unallocated_at.is_some() {
            return Ok(saved);
        }
        Err(CheckoutInventoryReservationError::Conflict(
            "checkout inventory error checkpoint did not match its identity".into(),
        ))
    }

    async fn mark_terminal_disposition(
        &self,
        tenant_id: Uuid,
        reservation_id: Uuid,
        target: CheckoutInventoryReservationStatus,
    ) -> CheckoutInventoryReservationResult<checkout_inventory_reservation::Model> {
        debug_assert!(matches!(
            target,
            CheckoutInventoryReservationStatus::Released
                | CheckoutInventoryReservationStatus::Consumed
        ));
        let current = self.get(tenant_id, reservation_id).await?;
        if current.status == target.as_str() {
            return Ok(current);
        }
        if current.status != CheckoutInventoryReservationStatus::Reserved.as_str() {
            return Err(invalid_transition(
                reservation_id,
                current.status.as_str(),
                target,
            ));
        }

        let mut update = checkout_inventory_reservation::Entity::update_many()
            .col_expr(
                checkout_inventory_reservation::Column::Status,
                Expr::value(target.as_str()),
            )
            .col_expr(
                checkout_inventory_reservation::Column::LastErrorCode,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                checkout_inventory_reservation::Column::LastErrorMessage,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                checkout_inventory_reservation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(checkout_inventory_reservation::Column::TenantId.eq(tenant_id))
            .filter(checkout_inventory_reservation::Column::ReservationId.eq(reservation_id))
            .filter(
                checkout_inventory_reservation::Column::Status
                    .eq(CheckoutInventoryReservationStatus::Reserved.as_str()),
            );
        update = match target {
            CheckoutInventoryReservationStatus::Released => update.col_expr(
                checkout_inventory_reservation::Column::ReleasedAt,
                Expr::current_timestamp(),
            ),
            CheckoutInventoryReservationStatus::Consumed => update.col_expr(
                checkout_inventory_reservation::Column::ConsumedAt,
                Expr::current_timestamp(),
            ),
            other => {
                return Err(CheckoutInventoryReservationError::Validation(format!(
                    "terminal reservation disposition must be released or consumed, got {}",
                    other.as_str()
                )));
            }
        };
        let result = update.exec(&self.db).await?;
        if result.rows_affected != 1 {
            return self
                .resolve_transition_race(tenant_id, reservation_id, target, current.location_id)
                .await;
        }
        self.get(tenant_id, reservation_id).await
    }

    async fn resolve_transition_race(
        &self,
        tenant_id: Uuid,
        reservation_id: Uuid,
        target: CheckoutInventoryReservationStatus,
        expected_location_id: Option<Uuid>,
    ) -> CheckoutInventoryReservationResult<checkout_inventory_reservation::Model> {
        let current = self.get(tenant_id, reservation_id).await?;
        if current.status == target.as_str()
            && (expected_location_id.is_none() || current.location_id == expected_location_id)
        {
            return Ok(current);
        }
        Err(invalid_transition(
            reservation_id,
            current.status.as_str(),
            target,
        ))
    }
}

fn checkout_reservation_external_id(
    checkout_operation_id: Uuid,
    cart_line_item_id: Uuid,
) -> CheckoutInventoryReservationResult<String> {
    let external_id = format!("checkout:{checkout_operation_id}:line:{cart_line_item_id}");
    if external_id.len() > MAX_EXTERNAL_ID_LENGTH {
        return Err(CheckoutInventoryReservationError::Validation(
            "checkout inventory reservation external id is too long".to_string(),
        ));
    }
    Ok(external_id)
}

fn ensure_same_plan(
    existing: &checkout_inventory_reservation::Model,
    input: &PlanCheckoutInventoryReservation,
) -> CheckoutInventoryReservationResult<()> {
    if existing.tenant_id != input.tenant_id
        || existing.checkout_operation_id != input.checkout_operation_id
        || existing.cart_line_item_id != input.cart_line_item_id
        || existing.variant_id != input.variant_id
        || existing.quantity != input.quantity
    {
        return Err(CheckoutInventoryReservationError::Conflict(format!(
            "reservation {} is already bound to another checkout inventory request",
            existing.reservation_id
        )));
    }
    Ok(())
}

fn invalid_transition(
    reservation_id: Uuid,
    from: &str,
    to: CheckoutInventoryReservationStatus,
) -> CheckoutInventoryReservationError {
    CheckoutInventoryReservationError::Conflict(format!(
        "reservation {reservation_id} cannot transition from `{from}` to `{}`",
        to.as_str()
    ))
}

fn require_plan_lease(
    operation: &checkout_operation::Model,
    lease_owner: &str,
) -> CheckoutInventoryReservationResult<()> {
    if operation.status != CheckoutOperationStatus::Executing.as_str()
        || operation.stage != CheckoutOperationStage::CartLocked.as_str()
        || operation.execution_admission
            != rustok_payment_ports::ProviderExecutionAdmission::Open.as_str()
        || operation.lease_owner.as_deref() != Some(lease_owner)
        || !operation
            .lease_expires_at
            .is_some_and(|expires| expires > Utc::now())
    {
        return Err(CheckoutInventoryReservationError::Conflict(
            "checkout inventory planning requires the current execution lease".into(),
        ));
    }
    Ok(())
}

fn normalize_bounded(
    value: String,
    label: &str,
    max_length: usize,
) -> CheckoutInventoryReservationResult<String> {
    let value = value.trim().to_string();
    if value.is_empty() {
        return Err(CheckoutInventoryReservationError::Validation(format!(
            "{label} must not be empty"
        )));
    }
    if value.len() > max_length {
        return Err(CheckoutInventoryReservationError::Validation(format!(
            "{label} exceeds {max_length} bytes"
        )));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_id_is_stable_for_operation_and_line() {
        let operation_id = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
        let line_id = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();

        assert_eq!(
            checkout_reservation_external_id(operation_id, line_id).unwrap(),
            "checkout:11111111-1111-4111-8111-111111111111:line:22222222-2222-4222-8222-222222222222"
        );
    }

    #[test]
    fn bounded_error_values_reject_empty_and_oversized_input() {
        assert!(normalize_bounded("  ".to_string(), "code", 10).is_err());
        assert!(normalize_bounded("01234567890".to_string(), "code", 10).is_err());
        assert_eq!(
            normalize_bounded("  safe  ".to_string(), "code", 10).unwrap(),
            "safe"
        );
    }

    #[tokio::test]
    async fn plan_rejects_nil_uuids() {
        use sea_orm::Database;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        let journal = CheckoutInventoryReservationJournal::new(db);

        let plan_nil_tenant = PlanCheckoutInventoryReservation {
            tenant_id: Uuid::nil(),
            checkout_operation_id: Uuid::new_v4(),
            cart_line_item_id: Uuid::new_v4(),
            variant_id: Uuid::new_v4(),
            quantity: 1,
        };
        assert!(matches!(
            journal.plan("worker", plan_nil_tenant).await,
            Err(CheckoutInventoryReservationError::Validation(_))
        ));

        let plan_nil_operation = PlanCheckoutInventoryReservation {
            tenant_id: Uuid::new_v4(),
            checkout_operation_id: Uuid::nil(),
            cart_line_item_id: Uuid::new_v4(),
            variant_id: Uuid::new_v4(),
            quantity: 1,
        };
        assert!(matches!(
            journal.plan("worker", plan_nil_operation).await,
            Err(CheckoutInventoryReservationError::Validation(_))
        ));

        let plan_nil_cart_line = PlanCheckoutInventoryReservation {
            tenant_id: Uuid::new_v4(),
            checkout_operation_id: Uuid::new_v4(),
            cart_line_item_id: Uuid::nil(),
            variant_id: Uuid::new_v4(),
            quantity: 1,
        };
        assert!(matches!(
            journal.plan("worker", plan_nil_cart_line).await,
            Err(CheckoutInventoryReservationError::Validation(_))
        ));

        let plan_nil_variant = PlanCheckoutInventoryReservation {
            tenant_id: Uuid::new_v4(),
            checkout_operation_id: Uuid::new_v4(),
            cart_line_item_id: Uuid::new_v4(),
            variant_id: Uuid::nil(),
            quantity: 1,
        };
        assert!(matches!(
            journal.plan("worker", plan_nil_variant).await,
            Err(CheckoutInventoryReservationError::Validation(_))
        ));
    }
}
