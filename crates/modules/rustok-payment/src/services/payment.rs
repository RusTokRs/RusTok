use chrono::Utc;
use rust_decimal::Decimal;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Set,
    Statement, TransactionTrait,
};
use tracing::instrument;
use uuid::Uuid;
use validator::Validate;

use rustok_core::generate_id;

use crate::dto::{
    AuthorizePaymentInput, CancelPaymentInput, CancelRefundInput, CapturePaymentInput,
    CompleteRefundInput, CreatePaymentCollectionInput, ListPaymentCollectionsInput,
    ListRefundsInput, PaymentCollectionResponse, PaymentCollectionStatusKind, PaymentResponse,
    PaymentStatusKind, RefundResponse, RefundStatusKind,
};
use crate::entities;
use crate::error::{PaymentError, PaymentResult};
use crate::services::checkout_admission::checkout_operation_id_from_metadata;

const STATUS_PENDING: &str = "pending";
const STATUS_AUTHORIZED: &str = "authorized";
const STATUS_CAPTURED: &str = "captured";
const STATUS_CANCELLED: &str = "cancelled";
const STATUS_REFUNDED: &str = "refunded";
const STATUS_REFUND_CANCELLED: &str = "cancelled";
const MANUAL_PROVIDER_ID: &str = "manual";
pub(crate) const MAX_PAYMENT_METADATA_BYTES: usize = 64 * 1024;
const MAX_PAYMENT_METADATA_DEPTH: usize = 16;

pub struct PaymentService {
    db: DatabaseConnection,
}

pub(crate) enum CheckoutCollectionLookup {
    Missing,
    Unique(Uuid),
    Ambiguous,
}

struct CartCollectionRecovery {
    tenant_id: Uuid,
    cart_id: Uuid,
    order_id: Option<Uuid>,
    customer_id: Option<Uuid>,
    currency_code: String,
    amount: Decimal,
    metadata: serde_json::Value,
    conflict: sea_orm::DbErr,
}

fn validate_non_nil(id: Uuid, field: &'static str) -> PaymentResult<()> {
    if id.is_nil() {
        Err(PaymentError::Validation(format!(
            "{field} must not be a nil UUID"
        )))
    } else {
        Ok(())
    }
}

impl PaymentService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id))]
    pub async fn create_collection(
        &self,
        tenant_id: Uuid,
        input: CreatePaymentCollectionInput,
    ) -> PaymentResult<PaymentCollectionResponse> {
        validate_non_nil(tenant_id, "tenant_id")?;
        if matches!(input.cart_id, Some(id) if id.is_nil()) {
            return Err(PaymentError::Validation(
                "cart_id must not be a nil UUID".to_string(),
            ));
        }
        if matches!(input.order_id, Some(id) if id.is_nil()) {
            return Err(PaymentError::Validation(
                "order_id must not be a nil UUID".to_string(),
            ));
        }
        if matches!(input.customer_id, Some(id) if id.is_nil()) {
            return Err(PaymentError::Validation(
                "customer_id must not be a nil UUID".to_string(),
            ));
        }
        input
            .validate()
            .map_err(|error| PaymentError::Validation(error.to_string()))?;

        let currency_code = normalize_currency_code(&input.currency_code)?;
        if input.amount <= Decimal::ZERO {
            return Err(PaymentError::Validation(
                "amount must be greater than zero".to_string(),
            ));
        }

        let cart_id = input.cart_id;
        let order_id = input.order_id;
        let customer_id = input.customer_id;
        let amount = input.amount;
        let metadata = input.metadata;
        validate_payment_metadata(&metadata, "create collection")?;
        let collection_id = generate_id();
        let now = Utc::now();

        let insert = entities::payment_collection::ActiveModel {
            id: Set(collection_id),
            tenant_id: Set(tenant_id),
            cart_id: Set(cart_id),
            order_id: Set(order_id),
            customer_id: Set(customer_id),
            status: Set(STATUS_PENDING.to_string()),
            currency_code: Set(currency_code.clone()),
            amount: Set(amount),
            authorized_amount: Set(Decimal::ZERO),
            captured_amount: Set(Decimal::ZERO),
            provider_id: Set(None),
            cancellation_reason: Set(None),
            metadata: Set(metadata.clone()),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
            authorized_at: Set(None),
            captured_at: Set(None),
            cancelled_at: Set(None),
        }
        .insert(&self.db)
        .await;

        match insert {
            Ok(_) => self.get_collection(tenant_id, collection_id).await,
            Err(error) if is_unique_constraint(&error) => {
                let Some(cart_id) = cart_id else {
                    // The unique constraint can only be violated by a cart-scoped collection.
                    return Err(error.into());
                };
                self.recover_active_cart_collection(CartCollectionRecovery {
                    tenant_id,
                    cart_id,
                    order_id,
                    customer_id,
                    currency_code,
                    amount,
                    metadata,
                    conflict: error,
                })
                .await
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn recover_active_cart_collection(
        &self,
        recovery: CartCollectionRecovery,
    ) -> PaymentResult<PaymentCollectionResponse> {
        let CartCollectionRecovery {
            tenant_id,
            cart_id,
            order_id,
            customer_id,
            currency_code,
            amount,
            metadata,
            conflict,
        } = recovery;
        let Some(existing) = self
            .find_reusable_collection_by_cart(tenant_id, cart_id)
            .await?
        else {
            return Err(conflict.into());
        };

        validate_reusable_collection(&existing, cart_id, customer_id, &currency_code, amount)?;

        match order_id {
            Some(order_id) => {
                self.attach_order_to_collection(tenant_id, existing.id, order_id, metadata)
                    .await
            }
            None => Ok(existing),
        }
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id, collection_id = %collection_id))]
    pub async fn get_collection(
        &self,
        tenant_id: Uuid,
        collection_id: Uuid,
    ) -> PaymentResult<PaymentCollectionResponse> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(collection_id, "collection_id")?;
        let collection = self.load_collection(tenant_id, collection_id).await?;
        self.build_response(collection).await
    }

    pub async fn collection_exists_for_tenant(
        &self,
        tenant_id: Uuid,
        collection_id: Uuid,
    ) -> PaymentResult<bool> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(collection_id, "collection_id")?;
        let found = entities::payment_collection::Entity::find_by_id(collection_id)
            .select_only()
            .column(entities::payment_collection::Column::Id)
            .filter(entities::payment_collection::Column::TenantId.eq(tenant_id))
            .into_tuple::<Uuid>()
            .one(&self.db)
            .await?;
        Ok(found.is_some())
    }

    pub async fn find_latest_collection_by_cart(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
    ) -> PaymentResult<Option<PaymentCollectionResponse>> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(cart_id, "cart_id")?;
        let collection = entities::payment_collection::Entity::find()
            .filter(entities::payment_collection::Column::TenantId.eq(tenant_id))
            .filter(entities::payment_collection::Column::CartId.eq(cart_id))
            .order_by_desc(entities::payment_collection::Column::CreatedAt)
            .one(&self.db)
            .await?;

        match collection {
            Some(collection) => self.build_response(collection).await.map(Some),
            None => Ok(None),
        }
    }

    pub async fn find_reusable_collection_by_cart(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
    ) -> PaymentResult<Option<PaymentCollectionResponse>> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(cart_id, "cart_id")?;
        let collection = entities::payment_collection::Entity::find()
            .filter(entities::payment_collection::Column::TenantId.eq(tenant_id))
            .filter(entities::payment_collection::Column::CartId.eq(cart_id))
            .filter(entities::payment_collection::Column::Status.is_in([
                STATUS_PENDING,
                STATUS_AUTHORIZED,
                STATUS_CAPTURED,
            ]))
            .order_by_desc(entities::payment_collection::Column::CreatedAt)
            .one(&self.db)
            .await?;

        match collection {
            Some(collection) => self.build_response(collection).await.map(Some),
            None => Ok(None),
        }
    }

    /// Resolves the collection a checkout attempt owns when the journal has not
    /// recorded the binding yet.
    ///
    /// The payment stage stamps `checkout.operation_id` into the collection's
    /// metadata before any authorization runs, while `checkpoint` copies the
    /// collection id into the checkout journal only once the stage reaches
    /// `payment_authorized` — so this metadata link is what exists in the window
    /// in between, and `checkout_admission::resolve_checkout_operation_id` reads
    /// the same link for the claim gate. Unlike
    /// [`Self::find_reusable_collection_by_cart`] the lookup does not filter by
    /// status: a compensation that already cancelled the collection has to see
    /// it, and `cancelled` is exactly the status the reusable filter hides.
    ///
    /// `pub(crate)`: this is the payment owner's own lookup, not part of the
    /// cross-module surface — callers outside the crate go through the ports.
    pub(crate) async fn find_collection_by_cart_checkout_operation(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
        checkout_operation_id: Uuid,
    ) -> PaymentResult<CheckoutCollectionLookup> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(cart_id, "cart_id")?;
        validate_non_nil(checkout_operation_id, "checkout_operation_id")?;
        use entities::payment_collection::{Column, Entity};

        // A cart can have multiple terminal collections. Keep one query snapshot and stop
        // at the second exact match rather than buffering history or picking the newest.
        let mut candidates = Entity::find()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::CartId.eq(cart_id))
            .select_only()
            .columns([Column::Id, Column::Metadata])
            .into_tuple::<(Uuid, serde_json::Value)>()
            .stream(&self.db)
            .await?;
        let mut matched = None;
        while let Some(row) = std::future::poll_fn(|cx| candidates.as_mut().poll_next(cx)).await {
            let (id, metadata) = row?;
            if checkout_operation_id_from_metadata(&metadata) != Some(checkout_operation_id) {
                continue;
            }
            if matched.is_some() {
                return Ok(CheckoutCollectionLookup::Ambiguous);
            }
            matched = Some(id);
        }

        Ok(match matched {
            Some(id) => CheckoutCollectionLookup::Unique(id),
            None => CheckoutCollectionLookup::Missing,
        })
    }

    pub async fn find_latest_collection_by_order(
        &self,
        tenant_id: Uuid,
        order_id: Uuid,
    ) -> PaymentResult<Option<PaymentCollectionResponse>> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(order_id, "order_id")?;
        let collection = entities::payment_collection::Entity::find()
            .filter(entities::payment_collection::Column::TenantId.eq(tenant_id))
            .filter(entities::payment_collection::Column::OrderId.eq(order_id))
            .order_by_desc(entities::payment_collection::Column::CreatedAt)
            .one(&self.db)
            .await?;

        match collection {
            Some(collection) => self.build_response(collection).await.map(Some),
            None => Ok(None),
        }
    }

    pub async fn list_collections(
        &self,
        tenant_id: Uuid,
        input: ListPaymentCollectionsInput,
    ) -> PaymentResult<(Vec<PaymentCollectionResponse>, u64)> {
        validate_non_nil(tenant_id, "tenant_id")?;
        if matches!(input.order_id, Some(id) if id.is_nil()) {
            return Err(PaymentError::Validation(
                "order_id must not be a nil UUID".to_string(),
            ));
        }
        if matches!(input.cart_id, Some(id) if id.is_nil()) {
            return Err(PaymentError::Validation(
                "cart_id must not be a nil UUID".to_string(),
            ));
        }
        if matches!(input.customer_id, Some(id) if id.is_nil()) {
            return Err(PaymentError::Validation(
                "customer_id must not be a nil UUID".to_string(),
            ));
        }
        let page = input.page.max(1);
        let per_page = input.per_page.clamp(1, 100);
        let offset = (page.saturating_sub(1)) * per_page;

        let mut query = entities::payment_collection::Entity::find()
            .filter(entities::payment_collection::Column::TenantId.eq(tenant_id));

        if let Some(status) = input.status.filter(|s| !s.trim().is_empty()) {
            let normalized_status = Self::normalize_collection_status_filter(&status)?;
            query =
                query.filter(entities::payment_collection::Column::Status.eq(normalized_status));
        }
        if let Some(order_id) = input.order_id {
            query = query.filter(entities::payment_collection::Column::OrderId.eq(order_id));
        }
        if let Some(cart_id) = input.cart_id {
            query = query.filter(entities::payment_collection::Column::CartId.eq(cart_id));
        }
        if let Some(customer_id) = input.customer_id {
            query = query.filter(entities::payment_collection::Column::CustomerId.eq(customer_id));
        }

        let total = query.clone().count(&self.db).await?;
        let rows = query
            .order_by_desc(entities::payment_collection::Column::CreatedAt)
            .offset(offset)
            .limit(per_page)
            .all(&self.db)
            .await?;

        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            items.push(self.build_response(row).await?);
        }

        Ok((items, total))
    }

    pub async fn attach_order_to_collection(
        &self,
        tenant_id: Uuid,
        collection_id: Uuid,
        order_id: Uuid,
        metadata: serde_json::Value,
    ) -> PaymentResult<PaymentCollectionResponse> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(collection_id, "collection_id")?;
        validate_non_nil(order_id, "order_id")?;
        validate_payment_metadata(&metadata, "attach order")?;
        let txn = self.db.begin().await?;
        let collection = self
            .load_collection_for_update_in_tx(&txn, tenant_id, collection_id)
            .await?;
        if !matches!(
            PaymentCollectionStatusKind::from_raw(collection.status.as_str()),
            PaymentCollectionStatusKind::Pending
                | PaymentCollectionStatusKind::Authorized
                | PaymentCollectionStatusKind::Captured
        ) {
            txn.rollback().await?;
            return Err(PaymentError::Validation(format!(
                "payment collection {collection_id} is not reusable in its current lifecycle state"
            )));
        }
        if let Some(existing_order_id) = collection.order_id
            && existing_order_id != order_id
        {
            txn.rollback().await?;
            return Err(PaymentError::Validation(format!(
                "payment collection {collection_id} is already attached to order {existing_order_id}"
            )));
        }

        let mut active: entities::payment_collection::ActiveModel = collection.into();
        let collection_metadata = active.metadata.clone().take().unwrap_or_default();
        let merged_metadata = merge_collection_metadata(collection_metadata, metadata)?;
        validate_payment_metadata(&merged_metadata, "attach order merged metadata")?;
        active.order_id = Set(Some(order_id));
        active.metadata = Set(merged_metadata);
        active.updated_at = Set(Utc::now().into());
        active.update(&txn).await?;

        txn.commit().await?;
        self.get_collection(tenant_id, collection_id).await
    }

    pub async fn get_refund(
        &self,
        tenant_id: Uuid,
        refund_id: Uuid,
    ) -> PaymentResult<RefundResponse> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(refund_id, "refund_id")?;
        let refund = self
            .load_refund_in_tx(&self.db, tenant_id, refund_id)
            .await?;
        Ok(self.build_refund_response(refund))
    }

    pub async fn list_refunds(
        &self,
        tenant_id: Uuid,
        input: ListRefundsInput,
    ) -> PaymentResult<(Vec<RefundResponse>, u64)> {
        validate_non_nil(tenant_id, "tenant_id")?;
        if matches!(input.payment_collection_id, Some(id) if id.is_nil()) {
            return Err(PaymentError::Validation(
                "payment_collection_id must not be a nil UUID".to_string(),
            ));
        }
        if matches!(input.order_id, Some(id) if id.is_nil()) {
            return Err(PaymentError::Validation(
                "order_id must not be a nil UUID".to_string(),
            ));
        }
        let page = input.page.max(1);
        let per_page = input.per_page.clamp(1, 100);
        let offset = (page.saturating_sub(1)) * per_page;

        let mut query = entities::refund::Entity::find()
            .filter(entities::refund::Column::TenantId.eq(tenant_id));

        if let Some(collection_id) = input.payment_collection_id {
            query = query.filter(entities::refund::Column::PaymentCollectionId.eq(collection_id));
        }
        if let Some(order_id) = input.order_id {
            if let Some(collection_id) = input.payment_collection_id {
                let matches_order = self
                    .payment_collection_matches_order(tenant_id, collection_id, order_id)
                    .await?;
                if !matches_order {
                    return Ok((Vec::new(), 0));
                }
            }

            let collection_ids = entities::payment_collection::Entity::find()
                .select_only()
                .column(entities::payment_collection::Column::Id)
                .filter(entities::payment_collection::Column::TenantId.eq(tenant_id))
                .filter(entities::payment_collection::Column::OrderId.eq(order_id))
                .into_tuple::<Uuid>()
                .all(&self.db)
                .await?;

            if collection_ids.is_empty() {
                return Ok((Vec::new(), 0));
            }

            query =
                query.filter(entities::refund::Column::PaymentCollectionId.is_in(collection_ids));
        }
        if let Some(status) = input.status.filter(|s| !s.trim().is_empty()) {
            let normalized_status = Self::normalize_refund_status_filter(&status)?;
            query = query.filter(entities::refund::Column::Status.eq(normalized_status));
        }

        let total = query.clone().count(&self.db).await?;
        let rows = query
            .order_by_desc(entities::refund::Column::CreatedAt)
            .offset(offset)
            .limit(per_page)
            .all(&self.db)
            .await?;

        Ok((
            rows.into_iter()
                .map(|row| self.build_refund_response(row))
                .collect(),
            total,
        ))
    }

    async fn payment_collection_matches_order(
        &self,
        tenant_id: Uuid,
        collection_id: Uuid,
        order_id: Uuid,
    ) -> PaymentResult<bool> {
        let count = entities::payment_collection::Entity::find()
            .filter(entities::payment_collection::Column::TenantId.eq(tenant_id))
            .filter(entities::payment_collection::Column::Id.eq(collection_id))
            .filter(entities::payment_collection::Column::OrderId.eq(order_id))
            .count(&self.db)
            .await?;
        Ok(count > 0)
    }

    fn normalize_collection_status_filter(status: &str) -> PaymentResult<String> {
        let normalized = status.trim().to_ascii_lowercase();
        PaymentCollectionStatusKind::from_raw(normalized.as_str())
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| {
                PaymentError::Validation(
                    "invalid payment collection status filter: expected one of pending, authorized, captured, cancelled"
                        .to_string(),
                )
            })
    }

    fn normalize_refund_status_filter(status: &str) -> PaymentResult<String> {
        let normalized = status.trim().to_ascii_lowercase();
        RefundStatusKind::from_raw(normalized.as_str())
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| {
                PaymentError::Validation(
                    "invalid refund status filter: expected one of pending, refunded, cancelled"
                        .to_string(),
                )
            })
    }

    pub async fn complete_refund(
        &self,
        tenant_id: Uuid,
        refund_id: Uuid,
        input: CompleteRefundInput,
    ) -> PaymentResult<RefundResponse> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(refund_id, "refund_id")?;
        validate_payment_metadata(&input.metadata, "complete refund")?;
        let txn = self.db.begin().await?;
        let refund = self
            .load_refund_for_update_in_tx(&txn, tenant_id, refund_id)
            .await?;
        if !RefundStatusKind::from_raw(refund.status.as_str()).can_complete() {
            txn.rollback().await?;
            return Err(PaymentError::InvalidTransition {
                from: refund.status,
                to: STATUS_REFUNDED.to_string(),
            });
        }

        let now = Utc::now();
        let mut active: entities::refund::ActiveModel = refund.into();
        let current_metadata = active.metadata.clone().take().unwrap_or_default();
        let merged_metadata = merge_metadata(current_metadata, input.metadata);
        validate_payment_metadata(&merged_metadata, "complete refund merged metadata")?;
        active.status = Set(STATUS_REFUNDED.to_string());
        active.metadata = Set(merged_metadata);
        active.updated_at = Set(now.into());
        active.refunded_at = Set(Some(now.into()));
        active.update(&txn).await?;

        txn.commit().await?;
        self.get_refund(tenant_id, refund_id).await
    }

    pub async fn cancel_refund(
        &self,
        tenant_id: Uuid,
        refund_id: Uuid,
        input: CancelRefundInput,
    ) -> PaymentResult<RefundResponse> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(refund_id, "refund_id")?;
        validate_payment_metadata(&input.metadata, "cancel refund")?;
        let txn = self.db.begin().await?;
        let refund = self
            .load_refund_for_update_in_tx(&txn, tenant_id, refund_id)
            .await?;
        if !RefundStatusKind::from_raw(refund.status.as_str()).can_cancel() {
            txn.rollback().await?;
            return Err(PaymentError::InvalidTransition {
                from: refund.status,
                to: STATUS_REFUND_CANCELLED.to_string(),
            });
        }

        let now = Utc::now();
        let normalized_reason = normalize_optional_reason(input.reason)?;
        let fallback_reason = refund.reason.clone();
        let mut active: entities::refund::ActiveModel = refund.into();
        let current_metadata = active.metadata.clone().take().unwrap_or_default();
        let merged_metadata = merge_metadata(current_metadata, input.metadata);
        validate_payment_metadata(&merged_metadata, "cancel refund merged metadata")?;
        active.status = Set(STATUS_REFUND_CANCELLED.to_string());
        active.reason = Set(normalized_reason.or(fallback_reason));
        active.metadata = Set(merged_metadata);
        active.updated_at = Set(now.into());
        active.cancelled_at = Set(Some(now.into()));
        active.update(&txn).await?;

        txn.commit().await?;
        self.get_refund(tenant_id, refund_id).await
    }

    pub async fn authorize_collection(
        &self,
        tenant_id: Uuid,
        collection_id: Uuid,
        input: AuthorizePaymentInput,
    ) -> PaymentResult<PaymentCollectionResponse> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(collection_id, "collection_id")?;
        input
            .validate()
            .map_err(|error| PaymentError::Validation(error.to_string()))?;
        validate_payment_metadata(&input.metadata, "authorize collection")?;

        let txn = self.db.begin().await?;
        let collection = self
            .load_collection_for_update_in_tx(&txn, tenant_id, collection_id)
            .await?;
        if !PaymentCollectionStatusKind::from_raw(collection.status.as_str()).can_authorize() {
            txn.rollback().await?;
            return Err(PaymentError::InvalidTransition {
                from: collection.status,
                to: STATUS_AUTHORIZED.to_string(),
            });
        }

        let authorize_amount = input.amount.unwrap_or(collection.amount);
        if authorize_amount <= Decimal::ZERO || authorize_amount > collection.amount {
            txn.rollback().await?;
            return Err(PaymentError::Validation(
                "authorize amount must be positive and not exceed collection amount".to_string(),
            ));
        }
        let provider_id = normalize_provider_id(input.provider_id)?;
        let provider_payment_id = normalize_provider_payment_id(input.provider_payment_id);

        let now = Utc::now();
        entities::payment::ActiveModel {
            id: Set(generate_id()),
            payment_collection_id: Set(collection_id),
            provider_id: Set(provider_id.clone()),
            provider_payment_id: Set(provider_payment_id),
            status: Set(STATUS_AUTHORIZED.to_string()),
            currency_code: Set(collection.currency_code.clone()),
            amount: Set(authorize_amount),
            captured_amount: Set(Decimal::ZERO),
            error_message: Set(None),
            metadata: Set(input.metadata),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
            authorized_at: Set(Some(now.into())),
            captured_at: Set(None),
            cancelled_at: Set(None),
        }
        .insert(&txn)
        .await?;

        let mut active: entities::payment_collection::ActiveModel = collection.into();
        active.status = Set(STATUS_AUTHORIZED.to_string());
        active.authorized_amount = Set(authorize_amount);
        active.provider_id = Set(Some(provider_id));
        active.authorized_at = Set(Some(now.into()));
        active.updated_at = Set(now.into());
        active.update(&txn).await?;

        txn.commit().await?;
        self.get_collection(tenant_id, collection_id).await
    }

    pub async fn capture_collection(
        &self,
        tenant_id: Uuid,
        collection_id: Uuid,
        input: CapturePaymentInput,
    ) -> PaymentResult<PaymentCollectionResponse> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(collection_id, "collection_id")?;
        let txn = self.db.begin().await?;
        let collection = self
            .load_collection_for_update_in_tx(&txn, tenant_id, collection_id)
            .await?;
        if !PaymentCollectionStatusKind::from_raw(collection.status.as_str()).can_capture() {
            txn.rollback().await?;
            return Err(PaymentError::InvalidTransition {
                from: collection.status,
                to: STATUS_CAPTURED.to_string(),
            });
        }

        let capture_amount = input.amount.unwrap_or(collection.authorized_amount);
        if capture_amount <= Decimal::ZERO || capture_amount > collection.authorized_amount {
            txn.rollback().await?;
            return Err(PaymentError::Validation(
                "capture amount must be positive and not exceed authorized amount".to_string(),
            ));
        }

        let payment = self
            .latest_payment_in_tx(&txn, collection_id, STATUS_AUTHORIZED)
            .await?;
        let now = Utc::now();

        let mut payment_active: entities::payment::ActiveModel = payment.into();
        let payment_metadata = payment_active.metadata.clone().take().unwrap_or_default();
        let merged_payment_metadata = merge_metadata(payment_metadata, input.metadata.clone());
        validate_payment_metadata(&merged_payment_metadata, "capture payment merged metadata")?;
        payment_active.status = Set(STATUS_CAPTURED.to_string());
        payment_active.captured_amount = Set(capture_amount);
        payment_active.metadata = Set(merged_payment_metadata);
        payment_active.updated_at = Set(now.into());
        payment_active.captured_at = Set(Some(now.into()));
        payment_active.update(&txn).await?;

        let mut active: entities::payment_collection::ActiveModel = collection.into();
        let collection_metadata = active.metadata.clone().take().unwrap_or_default();
        let merged_collection_metadata =
            merge_collection_metadata(collection_metadata, input.metadata)?;
        validate_payment_metadata(
            &merged_collection_metadata,
            "capture collection merged metadata",
        )?;
        active.status = Set(STATUS_CAPTURED.to_string());
        active.captured_amount = Set(capture_amount);
        active.metadata = Set(merged_collection_metadata);
        active.captured_at = Set(Some(now.into()));
        active.updated_at = Set(now.into());
        active.update(&txn).await?;

        txn.commit().await?;
        self.get_collection(tenant_id, collection_id).await
    }

    pub async fn cancel_collection(
        &self,
        tenant_id: Uuid,
        collection_id: Uuid,
        input: CancelPaymentInput,
    ) -> PaymentResult<PaymentCollectionResponse> {
        validate_non_nil(tenant_id, "tenant_id")?;
        validate_non_nil(collection_id, "collection_id")?;
        let txn = self.db.begin().await?;
        let collection = self
            .load_collection_for_update_in_tx(&txn, tenant_id, collection_id)
            .await?;
        let collection_status = PaymentCollectionStatusKind::from_raw(collection.status.as_str());
        if !collection_status.can_cancel() {
            txn.rollback().await?;
            return Err(PaymentError::InvalidTransition {
                from: collection.status,
                to: STATUS_CANCELLED.to_string(),
            });
        }

        let payment = match self
            .latest_payment_any_status_in_tx(&txn, collection_id)
            .await
        {
            Ok(payment) => Some(payment),
            Err(PaymentError::PaymentNotFound(_))
                if collection_status == PaymentCollectionStatusKind::Pending =>
            {
                None
            }
            Err(error) => {
                txn.rollback().await?;
                return Err(error);
            }
        };

        let normalized_reason = normalize_optional_reason(input.reason)?;
        let now = Utc::now();
        if let Some(payment) = payment {
            let payment_status = PaymentStatusKind::from_raw(payment.status.as_str());
            if matches!(
                payment_status,
                PaymentStatusKind::Captured | PaymentStatusKind::Unknown
            ) {
                txn.rollback().await?;
                return Err(PaymentError::InvalidTransition {
                    from: payment.status,
                    to: STATUS_CANCELLED.to_string(),
                });
            }
            let mut payment_active: entities::payment::ActiveModel = payment.into();
            let reason = normalized_reason
                .clone()
                .unwrap_or_else(|| "cancelled".to_string());
            let payment_metadata = payment_active.metadata.clone().take().unwrap_or_default();
            let merged_payment_metadata = merge_metadata(payment_metadata, input.metadata.clone());
            validate_payment_metadata(&merged_payment_metadata, "cancel payment merged metadata")?;
            payment_active.status = Set(STATUS_CANCELLED.to_string());
            payment_active.error_message = Set(Some(reason));
            payment_active.metadata = Set(merged_payment_metadata);
            payment_active.updated_at = Set(now.into());
            payment_active.cancelled_at = Set(Some(now.into()));
            payment_active.update(&txn).await?;
        }

        let mut active: entities::payment_collection::ActiveModel = collection.into();
        let collection_metadata = active.metadata.clone().take().unwrap_or_default();
        let merged_collection_metadata =
            merge_collection_metadata(collection_metadata, input.metadata)?;
        validate_payment_metadata(
            &merged_collection_metadata,
            "cancel collection merged metadata",
        )?;
        active.status = Set(STATUS_CANCELLED.to_string());
        active.cancellation_reason = Set(normalized_reason);
        active.metadata = Set(merged_collection_metadata);
        active.cancelled_at = Set(Some(now.into()));
        active.updated_at = Set(now.into());
        active.update(&txn).await?;

        txn.commit().await?;
        self.get_collection(tenant_id, collection_id).await
    }

    async fn load_collection(
        &self,
        tenant_id: Uuid,
        collection_id: Uuid,
    ) -> PaymentResult<entities::payment_collection::Model> {
        self.load_collection_in_tx(&self.db, tenant_id, collection_id)
            .await
    }

    async fn load_collection_for_update_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        collection_id: Uuid,
    ) -> PaymentResult<entities::payment_collection::Model> {
        let query = entities::payment_collection::Entity::find_by_id(collection_id)
            .filter(entities::payment_collection::Column::TenantId.eq(tenant_id));
        let collection = match txn.get_database_backend() {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => {
                query.lock_exclusive().one(txn).await?
            }
            DatabaseBackend::Sqlite => {
                let statement = Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    "UPDATE payment_collections SET updated_at = updated_at WHERE tenant_id = ?1 AND id = ?2",
                    [tenant_id.into(), collection_id.into()],
                );
                txn.execute_raw(statement).await?;
                query.one(txn).await?
            }
            _ => query.one(txn).await?,
        };
        collection.ok_or(PaymentError::PaymentCollectionNotFound(collection_id))
    }

    async fn load_collection_in_tx<C>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        collection_id: Uuid,
    ) -> PaymentResult<entities::payment_collection::Model>
    where
        C: sea_orm::ConnectionTrait,
    {
        entities::payment_collection::Entity::find_by_id(collection_id)
            .filter(entities::payment_collection::Column::TenantId.eq(tenant_id))
            .one(conn)
            .await?
            .ok_or(PaymentError::PaymentCollectionNotFound(collection_id))
    }

    async fn latest_payment_in_tx<C>(
        &self,
        conn: &C,
        collection_id: Uuid,
        status: &str,
    ) -> PaymentResult<entities::payment::Model>
    where
        C: sea_orm::ConnectionTrait,
    {
        entities::payment::Entity::find()
            .filter(entities::payment::Column::PaymentCollectionId.eq(collection_id))
            .filter(entities::payment::Column::Status.eq(status))
            .order_by_desc(entities::payment::Column::CreatedAt)
            .one(conn)
            .await?
            .ok_or(PaymentError::PaymentNotFound(collection_id))
    }

    async fn latest_payment_any_status_in_tx<C>(
        &self,
        conn: &C,
        collection_id: Uuid,
    ) -> PaymentResult<entities::payment::Model>
    where
        C: sea_orm::ConnectionTrait,
    {
        entities::payment::Entity::find()
            .filter(entities::payment::Column::PaymentCollectionId.eq(collection_id))
            .order_by_desc(entities::payment::Column::CreatedAt)
            .one(conn)
            .await?
            .ok_or(PaymentError::PaymentNotFound(collection_id))
    }

    async fn load_refund_for_update_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        refund_id: Uuid,
    ) -> PaymentResult<entities::refund::Model> {
        let query = entities::refund::Entity::find_by_id(refund_id)
            .filter(entities::refund::Column::TenantId.eq(tenant_id));
        let refund = match txn.get_database_backend() {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => {
                query.lock_exclusive().one(txn).await?
            }
            DatabaseBackend::Sqlite => {
                let statement = Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    "UPDATE refunds SET updated_at = updated_at WHERE tenant_id = ?1 AND id = ?2",
                    [tenant_id.into(), refund_id.into()],
                );
                txn.execute_raw(statement).await?;
                query.one(txn).await?
            }
            _ => query.one(txn).await?,
        };
        refund.ok_or(PaymentError::RefundNotFound(refund_id))
    }

    async fn load_refund_in_tx<C>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        refund_id: Uuid,
    ) -> PaymentResult<entities::refund::Model>
    where
        C: sea_orm::ConnectionTrait,
    {
        entities::refund::Entity::find_by_id(refund_id)
            .filter(entities::refund::Column::TenantId.eq(tenant_id))
            .one(conn)
            .await?
            .ok_or(PaymentError::RefundNotFound(refund_id))
    }

    async fn build_response(
        &self,
        collection: entities::payment_collection::Model,
    ) -> PaymentResult<PaymentCollectionResponse> {
        let payments = entities::payment::Entity::find()
            .filter(entities::payment::Column::PaymentCollectionId.eq(collection.id))
            .order_by_asc(entities::payment::Column::CreatedAt)
            .all(&self.db)
            .await?;
        let refunds = entities::refund::Entity::find()
            .filter(entities::refund::Column::PaymentCollectionId.eq(collection.id))
            .order_by_asc(entities::refund::Column::CreatedAt)
            .all(&self.db)
            .await?;
        let refunded_amount = refunds
            .iter()
            .filter(|refund| {
                RefundStatusKind::from_raw(refund.status.as_str()) == RefundStatusKind::Refunded
            })
            .fold(Decimal::ZERO, |sum, refund| sum + refund.amount);

        Ok(PaymentCollectionResponse {
            id: collection.id,
            tenant_id: collection.tenant_id,
            cart_id: collection.cart_id,
            order_id: collection.order_id,
            customer_id: collection.customer_id,
            status: collection.status,
            currency_code: collection.currency_code,
            amount: collection.amount,
            authorized_amount: collection.authorized_amount,
            captured_amount: collection.captured_amount,
            refunded_amount,
            provider_id: collection.provider_id,
            cancellation_reason: collection.cancellation_reason,
            metadata: collection.metadata,
            created_at: collection.created_at.with_timezone(&Utc),
            updated_at: collection.updated_at.with_timezone(&Utc),
            authorized_at: collection
                .authorized_at
                .map(|value| value.with_timezone(&Utc)),
            captured_at: collection
                .captured_at
                .map(|value| value.with_timezone(&Utc)),
            cancelled_at: collection
                .cancelled_at
                .map(|value| value.with_timezone(&Utc)),
            payments: payments
                .into_iter()
                .map(|payment| PaymentResponse {
                    id: payment.id,
                    payment_collection_id: payment.payment_collection_id,
                    provider_id: payment.provider_id,
                    provider_payment_id: payment.provider_payment_id,
                    status: payment.status,
                    currency_code: payment.currency_code,
                    amount: payment.amount,
                    captured_amount: payment.captured_amount,
                    error_message: payment.error_message,
                    metadata: payment.metadata,
                    created_at: payment.created_at.with_timezone(&Utc),
                    updated_at: payment.updated_at.with_timezone(&Utc),
                    authorized_at: payment.authorized_at.map(|value| value.with_timezone(&Utc)),
                    captured_at: payment.captured_at.map(|value| value.with_timezone(&Utc)),
                    cancelled_at: payment.cancelled_at.map(|value| value.with_timezone(&Utc)),
                })
                .collect(),
            refunds: refunds
                .into_iter()
                .map(|refund| self.build_refund_response(refund))
                .collect(),
        })
    }

    fn build_refund_response(&self, refund: entities::refund::Model) -> RefundResponse {
        RefundResponse {
            id: refund.id,
            tenant_id: refund.tenant_id,
            payment_collection_id: refund.payment_collection_id,
            status: refund.status,
            currency_code: refund.currency_code,
            amount: refund.amount,
            reason: refund.reason,
            metadata: refund.metadata,
            created_at: refund.created_at.with_timezone(&Utc),
            updated_at: refund.updated_at.with_timezone(&Utc),
            refunded_at: refund.refunded_at.map(|value| value.with_timezone(&Utc)),
            cancelled_at: refund.cancelled_at.map(|value| value.with_timezone(&Utc)),
        }
    }
}

fn validate_reusable_collection(
    existing: &PaymentCollectionResponse,
    cart_id: Uuid,
    customer_id: Option<Uuid>,
    currency_code: &str,
    amount: Decimal,
) -> PaymentResult<()> {
    if existing.cart_id != Some(cart_id) {
        return Err(PaymentError::Validation(format!(
            "payment collection {} is not bound to cart {cart_id}",
            existing.id
        )));
    }
    if existing.customer_id != customer_id {
        return Err(PaymentError::Validation(format!(
            "active payment collection {} belongs to a different customer",
            existing.id
        )));
    }
    if !existing.currency_code.eq_ignore_ascii_case(currency_code) {
        return Err(PaymentError::Validation(format!(
            "active payment collection {} uses currency {}, expected {}",
            existing.id, existing.currency_code, currency_code
        )));
    }
    if existing.amount != amount {
        return Err(PaymentError::Validation(format!(
            "active payment collection {} has amount {}, expected {}",
            existing.id, existing.amount, amount
        )));
    }
    if matches!(
        existing.status_kind(),
        PaymentCollectionStatusKind::Cancelled | PaymentCollectionStatusKind::Unknown
    ) {
        return Err(PaymentError::InvalidTransition {
            from: existing.status.clone(),
            to: STATUS_PENDING.to_string(),
        });
    }
    Ok(())
}

fn is_unique_constraint(error: &sea_orm::DbErr) -> bool {
    matches!(
        error.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    )
}

fn normalize_currency_code(value: &str) -> PaymentResult<String> {
    let normalized = value.trim().to_ascii_uppercase();
    if normalized.len() != 3 {
        return Err(PaymentError::Validation(
            "currency_code must be a 3-letter code".to_string(),
        ));
    }
    Ok(normalized)
}

fn normalize_provider_id(value: Option<String>) -> PaymentResult<String> {
    let normalized = value
        .map(|provider| provider.trim().to_string())
        .filter(|provider| !provider.is_empty())
        .unwrap_or_else(|| MANUAL_PROVIDER_ID.to_string());
    if normalized.len() > 100 {
        return Err(PaymentError::Validation(
            "provider_id must be at most 100 characters".to_string(),
        ));
    }
    Ok(normalized)
}

fn normalize_provider_payment_id(value: Option<String>) -> String {
    value
        .map(|provider_payment_id| provider_payment_id.trim().to_string())
        .filter(|provider_payment_id| !provider_payment_id.is_empty())
        .unwrap_or_else(|| format!("manual_{}", generate_id()))
}

fn normalize_optional_reason(value: Option<String>) -> PaymentResult<Option<String>> {
    let normalized = value
        .map(|reason| reason.trim().to_string())
        .filter(|reason| !reason.is_empty());
    if let Some(ref reason) = normalized
        && reason.len() > 500
    {
        return Err(PaymentError::Validation(
            "cancellation reason must be at most 500 characters".to_string(),
        ));
    }
    Ok(normalized)
}

pub(crate) fn validate_payment_metadata(
    value: &serde_json::Value,
    operation: &str,
) -> PaymentResult<()> {
    if payment_metadata_exceeds_depth(value, MAX_PAYMENT_METADATA_DEPTH) {
        return Err(PaymentError::Validation(format!(
            "payment {operation} metadata exceeds size or depth limits"
        )));
    }

    let encoded = serde_json::to_vec(value).map_err(|error| {
        PaymentError::Validation(format!(
            "payment {operation} metadata could not be encoded: {error}"
        ))
    })?;
    if encoded.len() > MAX_PAYMENT_METADATA_BYTES {
        return Err(PaymentError::Validation(format!(
            "payment {operation} metadata exceeds size or depth limits"
        )));
    }
    Ok(())
}

fn payment_metadata_exceeds_depth(value: &serde_json::Value, max_depth: usize) -> bool {
    let mut stack = vec![(value, 1usize)];
    while let Some((value, depth)) = stack.pop() {
        if depth > max_depth {
            return true;
        }
        match value {
            serde_json::Value::Array(values) => {
                stack.extend(values.iter().map(|value| (value, depth + 1)));
            }
            serde_json::Value::Object(values) => {
                stack.extend(values.values().map(|value| (value, depth + 1)));
            }
            serde_json::Value::Null
            | serde_json::Value::Bool(_)
            | serde_json::Value::Number(_)
            | serde_json::Value::String(_) => {}
        }
    }
    false
}

/// Once Payment has recorded a checkout operation, ordinary collection metadata writes
/// cannot erase or rebind it. Collection tenant and cart never change in owner commands.
pub(crate) fn merge_collection_metadata(
    current: serde_json::Value,
    mut patch: serde_json::Value,
) -> PaymentResult<serde_json::Value> {
    use serde_json::Value;
    let Some(current_operation) = checkout_operation_id_from_metadata(&current) else {
        return Ok(merge_metadata(current, patch));
    };
    if patch.is_null() {
        // Optional input metadata defaults to null. It is not an identity update.
        return Ok(current);
    }
    let conflicting_operation =
        checkout_operation_id_from_metadata(&patch) != Some(current_operation);
    if !patch.is_object() {
        return Err(PaymentError::Validation(
            "bound checkout payment metadata must remain an object".into(),
        ));
    }
    if let Some(checkout_update) = patch.get_mut("checkout") {
        let extra = checkout_update.as_object().ok_or_else(|| {
            PaymentError::Validation("payment checkout identity cannot be removed".into())
        })?;
        if extra.contains_key("operation_id") && conflicting_operation {
            return Err(PaymentError::Validation(
                "payment checkout identity cannot be rebound".into(),
            ));
        }
        let mut checkout = current
            .get("checkout")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        checkout.extend(
            extra
                .iter()
                .filter(|(key, _)| key.as_str() != "operation_id")
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        *checkout_update = Value::Object(checkout);
    }
    Ok(merge_metadata(current, patch))
}

fn merge_metadata(current: serde_json::Value, patch: serde_json::Value) -> serde_json::Value {
    match (current, patch) {
        (serde_json::Value::Object(mut current), serde_json::Value::Object(patch)) => {
            for (key, value) in patch {
                current.insert(key, value);
            }
            serde_json::Value::Object(current)
        }
        (_, patch) => patch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payment_metadata_is_bounded_by_bytes_and_depth() {
        assert!(validate_payment_metadata(&serde_json::json!({"note": "ok"}), "test").is_ok());

        let oversized = serde_json::json!({"note": "x".repeat(MAX_PAYMENT_METADATA_BYTES)});
        assert!(validate_payment_metadata(&oversized, "test").is_err());

        let mut nested = serde_json::json!({});
        for _ in 0..16 {
            nested = serde_json::json!({"next": nested});
        }
        assert!(validate_payment_metadata(&nested, "test").is_err());
    }

    #[test]
    fn normalize_collection_status_filter_accepts_supported_values() {
        assert_eq!(
            PaymentService::normalize_collection_status_filter("pending").expect("pending status"),
            "pending"
        );
        assert_eq!(
            PaymentService::normalize_collection_status_filter("  AuThOrIzEd  ")
                .expect("authorized status"),
            "authorized"
        );
        assert_eq!(
            PaymentService::normalize_collection_status_filter("CAPTURED")
                .expect("captured status"),
            "captured"
        );
    }

    #[test]
    fn normalize_collection_status_filter_rejects_unknown_values() {
        let error = PaymentService::normalize_collection_status_filter("processing")
            .expect_err("unknown status must fail validation");
        assert!(
            matches!(error, PaymentError::Validation(ref message) if message.contains("invalid payment collection status filter")),
            "expected validation error for unknown collection status, got: {error:?}"
        );
    }

    #[test]
    fn normalize_refund_status_filter_accepts_supported_values() {
        assert_eq!(
            PaymentService::normalize_refund_status_filter("pending").expect("pending status"),
            "pending"
        );
        assert_eq!(
            PaymentService::normalize_refund_status_filter("  ReFuNdEd  ")
                .expect("refunded status"),
            "refunded"
        );
        assert_eq!(
            PaymentService::normalize_refund_status_filter("CANCELLED").expect("cancelled status"),
            "cancelled"
        );
    }

    #[test]
    fn normalize_refund_status_filter_rejects_unknown_values() {
        let error = PaymentService::normalize_refund_status_filter("processing")
            .expect_err("unknown status must fail validation");
        assert!(
            matches!(error, PaymentError::Validation(ref message) if message.contains("invalid refund status filter")),
            "expected validation error for unknown refund status, got: {error:?}"
        );
    }

    #[test]
    fn validate_non_nil_rejects_nil_uuid() {
        assert!(validate_non_nil(Uuid::new_v4(), "field").is_ok());
        let err = validate_non_nil(Uuid::nil(), "field").unwrap_err();
        assert!(
            matches!(err, PaymentError::Validation(msg) if msg.contains("field must not be a nil UUID"))
        );
    }

    #[test]
    fn normalize_optional_reason_trims_and_bounds() {
        assert_eq!(normalize_optional_reason(None).unwrap(), None);
        assert_eq!(
            normalize_optional_reason(Some("   ".to_string())).unwrap(),
            None
        );
        assert_eq!(
            normalize_optional_reason(Some("  customer requested  ".to_string())).unwrap(),
            Some("customer requested".to_string())
        );

        let oversized = "x".repeat(501);
        let err = normalize_optional_reason(Some(oversized)).unwrap_err();
        assert!(
            matches!(err, PaymentError::Validation(msg) if msg.contains("cancellation reason must be at most 500 characters"))
        );
    }
}
