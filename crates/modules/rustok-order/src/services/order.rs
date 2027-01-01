use chrono::Utc;
use flex_ports::{
    FlexAttachedBatchScope, FlexAttachedValueScope, FlexAttachedValuesTransactionPort, FlexDonorId,
    SharedFlexAttachedValuesTransactionPort, delete_verified_all_locales,
    read_verified_exact_locale, read_verified_localized_batch, replace_verified_exact_locale,
};
use rust_decimal::Decimal;
use rustok_core::field_schema::attached_values::{
    AttachedPayloadResolver, PreparedAttachedValuesWrite, canonical_locale,
    merge_reserved_donor_metadata, prepare_attached_values_create,
    prepare_attached_values_update_from_values, prepare_donor_attached_values_create,
    split_donor_metadata,
};
use rustok_core::field_schema::generation::FieldSchemaGeneration;
use sea_orm::{
    AccessMode, ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseBackend,
    DatabaseConnection, DatabaseTransaction, EntityTrait, IsolationLevel, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, Set, Statement, TransactionTrait,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use tracing::instrument;
use uuid::Uuid;
use validator::Validate;

use rustok_api::{impl_field_definition_source, normalize_locale_tag};
use rustok_core::events::TransactionalEventBus;
use rustok_core::field_schema::{
    CustomFieldsSchema, FieldDefinition, field_definition_from_source,
};
use rustok_core::{generate_id, money};
use rustok_events::DomainEvent;

use super::cancellation::{NativeOrderCancellationEffect, OrderCancellationLineRow};
use crate::command_receipts::{
    CommandReceiptAdmission, admit_command, command_request_hash, complete_command,
    normalize_idempotency_key, replay_command, rollback_command,
};
use crate::dto::{
    ApplyOrderChangeInput, CancelOrderChangeInput, CancelOrderReturnInput,
    CompleteOrderReturnInput, CreateOrderAdjustmentInput, CreateOrderChangeInput, CreateOrderInput,
    CreateOrderLineItemInput, CreateOrderReturnInput, CreateOrderTaxLineInput,
    ListOrderChangesInput, ListOrderReturnsInput, ListOrdersInput, OrderAdjustmentResponse,
    OrderChangeResponse, OrderLineFulfillmentRequirement, OrderLineItemResponse, OrderResponse,
    OrderReturnItemResponse, OrderReturnResponse, OrderTaxLineResponse,
};
use crate::entities;
use crate::error::{OrderError, OrderResult};
use crate::order_read::MAX_ORDER_LINE_INVENTORY_BINDINGS;
use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, RuntimeLocale};
use rustok_channel_ports::{
    CHANNEL_LOCALE_POLICY_READ_CLAIM, SharedChannelLocalePolicyTransactionPort,
};
use rustok_order_ports::OrderCancellationScope;

const STATUS_PENDING: &str = "pending";
const STATUS_CONFIRMED: &str = "confirmed";
const STATUS_PAID: &str = "paid";
const STATUS_SHIPPED: &str = "shipped";
const STATUS_DELIVERED: &str = "delivered";
const STATUS_CANCELLED: &str = "cancelled";
const RETURN_STATUS_PENDING: &str = "pending";
const RETURN_STATUS_COMPLETED: &str = "completed";
const RETURN_STATUS_CANCELLED: &str = "cancelled";
const RETURN_RESOLUTION_REFUND: &str = "refund";
const RETURN_RESOLUTION_EXCHANGE: &str = "exchange";
const RETURN_RESOLUTION_CLAIM: &str = "claim";
const RETURN_RESOLUTION_STORE_CREDIT: &str = "store_credit";
const ORDER_CHANGE_STATUS_PENDING: &str = "pending";
const ORDER_CHANGE_STATUS_APPLIED: &str = "applied";
const ORDER_CHANGE_STATUS_CANCELLED: &str = "cancelled";

fn normalize_order_line_item_shipping_profile(
    requirement: OrderLineFulfillmentRequirement,
    value: Option<&str>,
) -> OrderResult<Option<String>> {
    let normalized = value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase());
    match requirement {
        OrderLineFulfillmentRequirement::Digital => {
            if normalized.is_some() {
                return Err(OrderError::Validation(
                    "digital order lines must not have a shipping profile".to_string(),
                ));
            }
            Ok(None)
        }
        OrderLineFulfillmentRequirement::Physical => normalized
            .filter(|value| value.len() <= 100)
            .map(Some)
            .ok_or_else(|| {
                OrderError::Validation(
                    "physical order lines require a non-empty shipping profile".to_string(),
                )
            }),
    }
}

fn order_line_item_fulfillment_requirement(
    value: &str,
) -> OrderResult<OrderLineFulfillmentRequirement> {
    OrderLineFulfillmentRequirement::parse(value)
        .map_err(|err| OrderError::Validation(err.to_string()))
}

/// Returns and order changes are post-order work; a cancelled order has nothing left to return or
/// change, and accepting them would create refund/exchange paths for a voided order.
fn ensure_order_accepts_post_order_work(
    order: &entities::order::Model,
    operation: &str,
) -> OrderResult<()> {
    if order.status == STATUS_CANCELLED {
        return Err(OrderError::InvalidTransition {
            from: order.status.clone(),
            to: operation.to_string(),
        });
    }
    Ok(())
}

async fn find_order_for_update_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    order_id: Uuid,
) -> OrderResult<entities::order::Model> {
    if tenant_id.is_nil() {
        return Err(OrderError::Validation(
            "tenant_id must be a valid non-nil UUID".to_string(),
        ));
    }
    if order_id.is_nil() {
        return Err(OrderError::Validation(
            "order_id must be a valid non-nil UUID".to_string(),
        ));
    }
    let query = entities::order::Entity::find_by_id(order_id)
        .filter(entities::order::Column::TenantId.eq(tenant_id));
    let order = match txn.get_database_backend() {
        DatabaseBackend::Postgres | DatabaseBackend::MySql => {
            query.lock_exclusive().one(txn).await?
        }
        DatabaseBackend::Sqlite => {
            let statement = Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "UPDATE orders SET updated_at = updated_at WHERE tenant_id = ?1 AND id = ?2",
                [tenant_id.into(), order_id.into()],
            );
            txn.execute_raw(statement).await?;
            query.one(txn).await?
        }
        _ => query.one(txn).await?,
    };
    order.ok_or(OrderError::OrderNotFound(order_id))
}

async fn find_order_change_for_update_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    change_id: Uuid,
) -> OrderResult<entities::order_change::Model> {
    if tenant_id.is_nil() {
        return Err(OrderError::Validation(
            "tenant_id must be a valid non-nil UUID".to_string(),
        ));
    }
    if change_id.is_nil() {
        return Err(OrderError::Validation(
            "change_id must be a valid non-nil UUID".to_string(),
        ));
    }
    let query = entities::order_change::Entity::find_by_id(change_id)
        .filter(entities::order_change::Column::TenantId.eq(tenant_id));
    let change = match txn.get_database_backend() {
        DatabaseBackend::Postgres | DatabaseBackend::MySql => {
            query.lock_exclusive().one(txn).await?
        }
        DatabaseBackend::Sqlite => {
            let statement = Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "UPDATE order_changes SET updated_at = updated_at WHERE tenant_id = ?1 AND id = ?2",
                [tenant_id.into(), change_id.into()],
            );
            txn.execute_raw(statement).await?;
            query.one(txn).await?
        }
        _ => query.one(txn).await?,
    };
    change.ok_or(OrderError::OrderChangeNotFound(change_id))
}

async fn find_order_return_for_update_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    return_id: Uuid,
) -> OrderResult<entities::order_return::Model> {
    if tenant_id.is_nil() {
        return Err(OrderError::Validation(
            "tenant_id must be a valid non-nil UUID".to_string(),
        ));
    }
    if return_id.is_nil() {
        return Err(OrderError::Validation(
            "return_id must be a valid non-nil UUID".to_string(),
        ));
    }
    let query = entities::order_return::Entity::find_by_id(return_id)
        .filter(entities::order_return::Column::TenantId.eq(tenant_id));
    let order_return = match txn.get_database_backend() {
        DatabaseBackend::Postgres | DatabaseBackend::MySql => {
            query.lock_exclusive().one(txn).await?
        }
        DatabaseBackend::Sqlite => {
            let statement = Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "UPDATE order_returns SET updated_at = updated_at WHERE tenant_id = ?1 AND id = ?2",
                [tenant_id.into(), return_id.into()],
            );
            txn.execute_raw(statement).await?;
            query.one(txn).await?
        }
        _ => query.one(txn).await?,
    };
    order_return.ok_or(OrderError::OrderReturnNotFound(return_id))
}

mod order_field_definitions_storage {
    rustok_core::define_field_definitions_entity!("order_field_definitions");
}
impl_field_definition_source!(order_field_definitions_storage::Model);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateCheckoutOrderIdentityInput {
    pub checkout_operation_id: Uuid,
    pub source_cart_id: Uuid,
    pub payment_collection_id: Option<Uuid>,
    pub shipping_option_id: Option<Uuid>,
    pub snapshot_hash: String,
    pub request_hash: String,
}

enum OrderCancellationAdmission {
    Ordinary,
    CheckoutCompensation,
}

impl OrderCancellationAdmission {
    fn allows(&self, status: &str) -> bool {
        match self {
            Self::Ordinary => can_cancel(status),
            Self::CheckoutCompensation => matches!(status, STATUS_PENDING | STATUS_CONFIRMED),
        }
    }
}

/// Explicit native Order composition binding. Its Flex dependency is hidden
/// behind the Order owner: consumers cannot select or construct Flex locally.
#[derive(Clone)]
pub struct OrderServiceRuntime {
    attached_values: Option<SharedFlexAttachedValuesTransactionPort<DatabaseTransaction>>,
    locales: Option<SharedChannelLocalePolicyTransactionPort<DatabaseTransaction>>,
}

impl OrderServiceRuntime {
    pub fn new(
        attached_values: Option<SharedFlexAttachedValuesTransactionPort<DatabaseTransaction>>,
        locales: Option<SharedChannelLocalePolicyTransactionPort<DatabaseTransaction>>,
    ) -> Self {
        Self {
            attached_values,
            locales,
        }
    }

    pub fn service(
        &self,
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> OrderService {
        OrderService::new(db, event_bus).with_native_runtime(Some(self.clone()))
    }
}

pub struct OrderService {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    attached_values: Option<SharedFlexAttachedValuesTransactionPort<DatabaseTransaction>>,
    locales: Option<SharedChannelLocalePolicyTransactionPort<DatabaseTransaction>>,
}

impl OrderService {
    /// Embedded owner read for attached Flex values on the caller's snapshot.
    /// The host supplies tenant, order and locale, never persistence models.
    pub async fn read_flex_attached_values_on(
        db: &DatabaseTransaction,
        port: &dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>,
        tenant_id: Uuid,
        order_id: Uuid,
        preferred_locale: &str,
        tenant_default_locale: &str,
    ) -> Result<Option<Value>, rustok_core::field_schema::FlexError> {
        use rustok_core::field_schema::FlexError;
        let order = entities::order::Entity::find_by_id(order_id)
            .filter(entities::order::Column::TenantId.eq(tenant_id))
            .one(db)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
            .ok_or(FlexError::NotFound(order_id))?;
        let schema = load_order_custom_fields_schema(db, tenant_id)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let scope = FlexAttachedBatchScope {
            tenant_id,
            donor: FlexDonorId("order".into()),
            entity_ids: vec![order_id],
        };
        let resolver =
            AttachedPayloadResolver::new(&schema, preferred_locale, tenant_default_locale);
        if !schema
            .active_definitions()
            .iter()
            .any(|definition| definition.is_localized)
        {
            return resolver.resolve_active(&order.metadata, None);
        }
        let localized = read_verified_localized_batch(port, db, &scope)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        resolver.resolve_active(&order.metadata, localized.get(&order_id))
    }

    /// Embedded transaction participant for Flex administration. The host
    /// owns lifecycle admission and commit; this owner controls its row lock
    /// and the mutation of its aggregate and locale-specific attached values.
    pub async fn update_flex_attached_values_in_tx(
        txn: &DatabaseTransaction,
        port: &dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>,
        tenant_id: Uuid,
        order_id: Uuid,
        locale: &str,
        payload: Option<Value>,
    ) -> Result<(), rustok_core::field_schema::FlexError> {
        use rustok_core::field_schema::FlexError;

        let order = find_order_for_update_in_tx(txn, tenant_id, order_id)
            .await
            .map_err(|error| match error {
                OrderError::OrderNotFound(_) => FlexError::NotFound(order_id),
                error => FlexError::Database(error.to_string()),
            })?;
        let flex_fence = FieldSchemaGeneration::observe_in_tx(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let schema = load_order_custom_fields_schema(txn, tenant_id)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        if let Some(payload) = &payload {
            rustok_core::field_schema::attached_values::validate_explicit_field_patch(
                &schema, payload,
            )?;
        }
        let scope = FlexAttachedValueScope {
            tenant_id,
            donor: FlexDonorId("order".into()),
            entity_id: order_id,
        };
        let locale = canonical_locale(locale)?;
        let exact = read_verified_exact_locale(port, txn, &scope, &locale)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let prepared = prepare_attached_values_update_from_values(
            schema.clone(),
            &locale,
            &order.metadata,
            Value::Object(exact),
            payload,
        )?;
        let (reserved, _) = split_donor_metadata(&schema, &order.metadata);
        let metadata = merge_reserved_donor_metadata(reserved, prepared.metadata);
        let mut active: entities::order::ActiveModel = order.into();
        active.metadata = Set(metadata);
        active.updated_at = Set(Utc::now().into());
        active
            .update(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        if let (Some(locale), Some(values)) = (
            prepared.locale.as_deref(),
            prepared.localized_values.as_ref(),
        ) {
            replace_verified_exact_locale(port, txn, &scope, locale, values)
                .await
                .map_err(|error| FlexError::Database(error.to_string()))?;
        }
        flex_fence
            .verify_before_commit(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(())
    }

    /// Remove only attached Flex values in the admitted owner transaction.
    /// Non-Flex operational metadata remains with the aggregate.
    pub async fn delete_flex_attached_values_in_tx(
        txn: &DatabaseTransaction,
        port: &dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>,
        tenant_id: Uuid,
        order_id: Uuid,
    ) -> Result<(), rustok_core::field_schema::FlexError> {
        use rustok_core::field_schema::FlexError;

        let order = find_order_for_update_in_tx(txn, tenant_id, order_id)
            .await
            .map_err(|error| match error {
                OrderError::OrderNotFound(_) => FlexError::NotFound(order_id),
                error => FlexError::Database(error.to_string()),
            })?;
        let flex_fence = FieldSchemaGeneration::observe_in_tx(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let schema = load_order_custom_fields_schema(txn, tenant_id)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let (reserved, _) = split_donor_metadata(&schema, &order.metadata);
        let mut active: entities::order::ActiveModel = order.into();
        active.metadata = Set(Value::Object(reserved));
        active.updated_at = Set(Utc::now().into());
        active
            .update(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let scope = FlexAttachedValueScope {
            tenant_id,
            donor: FlexDonorId("order".into()),
            entity_id: order_id,
        };
        delete_verified_all_locales(port, txn, &scope)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        flex_fence
            .verify_before_commit(txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(())
    }

    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            db,
            event_bus,
            attached_values: None,
            locales: None,
        }
    }

    /// Select independent native authority slots. Explicit absence cannot
    /// reconstruct the Channel or Flex owner. Historical reads retain saved
    /// locale evidence without acquiring a new publication grant.
    pub fn with_native_runtime(mut self, runtime: Option<OrderServiceRuntime>) -> Self {
        let (attached_values, locales) = runtime
            .map(|value| (value.attached_values, value.locales))
            .unwrap_or_default();
        self.attached_values = attached_values;
        self.locales = locales;
        self
    }

    /// Fresh direct authoring must pin the exact selected Channel. Checkout
    /// creation consumes the already admitted immutable Cart language instead.
    async fn creation_locale_on(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        channel_id: Option<Uuid>,
        channel_slug: Option<&str>,
        metadata: &Value,
        receipt_bound: bool,
    ) -> OrderResult<String> {
        if !rustok_api::storage_namespace::lock_active_storage_namespace(txn, tenant_id).await? {
            return Err(OrderError::Validation(
                "Active Order storage namespace required".into(),
            ));
        }
        if channel_id.is_none() && channel_slug.is_some() {
            return Err(OrderError::Validation(
                "Exact Order Channel ID required".into(),
            ));
        }
        if receipt_bound {
            return rustok_order_ports::checkout_order_snapshot_locale(metadata, channel_id)
                .map(|locale| locale.as_str().to_owned())
                .map_err(Self::map_locale_policy_error);
        }
        let requested = Self::order_locale_from_metadata(metadata)
            .map(|value| {
                RuntimeLocale::new(value.as_str().ok_or_else(|| {
                    OrderError::Validation("Order authoring locale must be a string".into())
                })?)
                .map_err(|error| OrderError::Validation(error.to_string()))
            })
            .transpose()?;
        if channel_id.is_none() {
            return Ok(requested
                .map(|locale| locale.as_str().to_owned())
                .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_owned()));
        }
        let channel_id = channel_id.expect("checked Channel identity");
        let selected = self.locales.as_deref().ok_or_else(|| {
            OrderError::Database(sea_orm::DbErr::Custom(
                "Selected Order Channel locale authority is unavailable".into(),
            ))
        })?;
        let mut context = PortContext::new(
            tenant_id.to_string(),
            PortActor::service("order"),
            PLATFORM_FALLBACK_LOCALE,
            format!("order-locale:{channel_id}"),
        )
        .with_deadline(std::time::Duration::from_secs(5))
        .with_claim(CHANNEL_LOCALE_POLICY_READ_CLAIM);
        if let Some(slug) = channel_slug {
            context = context.with_channel(slug);
        }
        let proof = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            selected.read_for_authoring_in(txn, context, channel_id, channel_slug),
        )
        .await
        .map_err(|_| {
            OrderError::Database(sea_orm::DbErr::Custom(
                "Order Channel locale authority timed out".into(),
            ))
        })?
        .map_err(Self::map_locale_policy_error)?;
        let locale = proof
            .authoring_locale_for(tenant_id, channel_id, channel_slug, requested.as_ref())
            .map_err(Self::map_locale_policy_error)?;
        Ok(locale.as_str().to_owned())
    }

    fn map_locale_policy_error(error: rustok_api::PortError) -> OrderError {
        match error.kind {
            rustok_api::PortErrorKind::Validation | rustok_api::PortErrorKind::Forbidden => {
                OrderError::Validation(error.message)
            }
            _ => OrderError::Database(sea_orm::DbErr::Custom(error.code)),
        }
    }

    fn attached_values(
        &self,
    ) -> OrderResult<&dyn FlexAttachedValuesTransactionPort<DatabaseTransaction>> {
        self.attached_values.as_deref().ok_or_else(|| {
            OrderError::Database(sea_orm::DbErr::Custom(
                "Selected Order attached-value participant is unavailable".into(),
            ))
        })
    }

    fn map_attached_storage_error(error: rustok_api::PortError) -> OrderError {
        match error.kind {
            rustok_api::PortErrorKind::InvariantViolation => {
                OrderError::Core(rustok_core::Error::Internal(error.code))
            }
            _ => OrderError::Database(sea_orm::DbErr::Custom(error.code)),
        }
    }

    async fn read_snapshot(&self) -> OrderResult<DatabaseTransaction> {
        if self.db.get_database_backend() == DatabaseBackend::Postgres {
            Ok(self
                .db
                .begin_with_config(
                    Some(IsolationLevel::RepeatableRead),
                    Some(AccessMode::ReadOnly),
                )
                .await?)
        } else {
            Ok(self.db.begin().await?)
        }
    }

    pub(crate) async fn read_order_line_inventory_bindings(
        &self,
        tenant_id: Uuid,
        request: crate::ReadOrderLineInventoryBindingsRequest,
    ) -> OrderResult<crate::OrderLineInventoryBindingsSnapshot> {
        crate::order_line_inventory::read_order_line_inventory_bindings(
            &self.db, tenant_id, request,
        )
        .await
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id))]
    pub async fn create_order(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CreateOrderInput,
    ) -> OrderResult<OrderResponse> {
        self.create_order_with_channel(tenant_id, actor_id, input, None, None)
            .await
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, channel_id = ?channel_id, channel_slug = ?channel_slug))]
    pub async fn create_order_with_channel(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CreateOrderInput,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
    ) -> OrderResult<OrderResponse> {
        self.create_order_with_channel_internal(
            tenant_id,
            actor_id,
            input,
            channel_id,
            channel_slug,
            None,
        )
        .await
    }

    #[instrument(skip(self, input, checkout_identity), fields(tenant_id = %tenant_id, channel_id = ?channel_id, channel_slug = ?channel_slug))]
    pub async fn create_checkout_order_with_channel(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CreateOrderInput,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
        checkout_identity: CreateCheckoutOrderIdentityInput,
    ) -> OrderResult<OrderResponse> {
        self.create_order_with_channel_internal(
            tenant_id,
            actor_id,
            input,
            channel_id,
            channel_slug,
            Some(checkout_identity),
        )
        .await
    }

    async fn create_order_with_channel_internal(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CreateOrderInput,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
        checkout_identity: Option<CreateCheckoutOrderIdentityInput>,
    ) -> OrderResult<OrderResponse> {
        tracing::debug!(
            tenant_id = %tenant_id,
            actor_id = %actor_id,
            channel_id = ?channel_id,
            line_item_count = input.line_items.len(),
            "creating order"
        );

        if tenant_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id must be a valid non-nil UUID".to_string(),
            ));
        }
        if matches!(channel_id, Some(id) if id.is_nil()) {
            return Err(OrderError::Validation(
                "channel_id must be a valid non-nil UUID when provided".to_string(),
            ));
        }
        if matches!(input.customer_id, Some(id) if id.is_nil()) {
            return Err(OrderError::Validation(
                "customer_id must be a valid non-nil UUID when provided".to_string(),
            ));
        }

        input
            .validate()
            .map_err(|error| OrderError::Validation(error.to_string()))?;

        if let Some(identity) = &checkout_identity {
            if identity.checkout_operation_id.is_nil()
                || identity.source_cart_id.is_nil()
                || identity.payment_collection_id.is_some_and(|id| id.is_nil())
                || identity.shipping_option_id.is_some_and(|id| id.is_nil())
            {
                return Err(OrderError::Validation(
                    "checkout operation, cart, payment, and shipping identities must be valid UUIDs"
                        .to_string(),
                ));
            }
            if identity.snapshot_hash.trim().is_empty() || identity.request_hash.trim().is_empty() {
                return Err(OrderError::Validation(
                    "snapshot_hash and request_hash cannot be empty".to_string(),
                ));
            }
        }

        let currency_code = input.currency_code.trim().to_ascii_uppercase();
        if currency_code.len() != 3 {
            return Err(OrderError::Validation(
                "currency_code must be a 3-letter code".to_string(),
            ));
        }
        let channel_slug = channel_slug
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let mut subtotal_amount = Decimal::ZERO;
        for item in &input.line_items {
            Self::validate_line_item(item)?;
            subtotal_amount += item.unit_price * Decimal::from(item.quantity);
        }
        if input.shipping_total < Decimal::ZERO {
            return Err(OrderError::Validation(
                "shipping_total cannot be negative".to_string(),
            ));
        }
        let adjustment_total =
            Self::validate_adjustments(&input.adjustments, input.line_items.len())?;
        let tax_total = Self::validate_tax_lines(
            &input.tax_lines,
            input.line_items.len(),
            currency_code.as_str(),
        )?;
        let tax_included = input.tax_lines.iter().any(|line| {
            line.metadata
                .get("tax_included")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        });
        // Shipping-scoped adjustments discount the shipping charge, not the goods subtotal; the cart
        // clamps both bases independently, so the order must validate them the same way.
        let shipping_adjustment_total = Self::shipping_adjustment_total(&input.adjustments);
        let goods_adjustment_total = adjustment_total - shipping_adjustment_total;
        if goods_adjustment_total > subtotal_amount {
            return Err(OrderError::Validation(
                "adjustment total cannot exceed order subtotal".to_string(),
            ));
        }
        if shipping_adjustment_total > input.shipping_total {
            return Err(OrderError::Validation(
                "shipping adjustment total cannot exceed order shipping total".to_string(),
            ));
        }
        let base_total = subtotal_amount - goods_adjustment_total + input.shipping_total
            - shipping_adjustment_total;
        let total_amount = if tax_included {
            base_total
        } else {
            base_total + tax_total
        };

        let order_id = generate_id();
        let now = Utc::now();
        let txn = self.db.begin().await?;
        let preferred_locale = match self
            .creation_locale_on(
                &txn,
                tenant_id,
                channel_id,
                channel_slug.as_deref(),
                &input.metadata,
                checkout_identity.is_some(),
            )
            .await
        {
            Ok(locale) => locale,
            Err(error) => {
                txn.rollback().await?;
                return Err(error);
            }
        };
        let flex_fence = FieldSchemaGeneration::observe_in_tx(&txn).await?;
        let prepared_custom_fields = self
            .prepare_order_custom_fields_for_create(
                &txn,
                tenant_id,
                preferred_locale.as_str(),
                input.metadata.clone(),
            )
            .await?;
        let mut order_metadata = prepared_custom_fields
            .metadata
            .clone()
            .unwrap_or_else(|| serde_json::json!({}));
        order_metadata["locale"] = Value::String(preferred_locale.clone());

        entities::order::ActiveModel {
            id: Set(order_id),
            tenant_id: Set(tenant_id),
            channel_id: Set(channel_id),
            channel_slug: Set(channel_slug),
            customer_id: Set(input.customer_id),
            status: Set(STATUS_PENDING.to_string()),
            currency_code: Set(currency_code.clone()),
            shipping_total: Set(input.shipping_total),
            total_amount: Set(total_amount),
            tax_total: Set(tax_total),
            tax_included: Set(tax_included),
            metadata: Set(order_metadata),
            payment_id: Set(None),
            payment_method: Set(None),
            tracking_number: Set(None),
            carrier: Set(None),
            cancellation_reason: Set(None),
            delivered_signature: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
            confirmed_at: Set(None),
            paid_at: Set(None),
            shipped_at: Set(None),
            delivered_at: Set(None),
            cancelled_at: Set(None),
        }
        .insert(&txn)
        .await?;

        if let (Some(locale), Some(values)) = (
            prepared_custom_fields.locale.as_deref(),
            prepared_custom_fields.localized_values.as_ref(),
        ) {
            let scope = FlexAttachedValueScope {
                tenant_id,
                donor: FlexDonorId("order".into()),
                entity_id: order_id,
            };
            replace_verified_exact_locale(self.attached_values()?, &txn, &scope, locale, values)
                .await
                .map_err(Self::map_attached_storage_error)?;
        }

        let mut order_line_item_ids = Vec::with_capacity(input.line_items.len());
        for item in &input.line_items {
            let order_line_item_id = generate_id();
            let shipping_profile_slug = normalize_order_line_item_shipping_profile(
                item.fulfillment_requirement,
                item.shipping_profile_slug.as_deref(),
            )?;
            let item_metadata = sanitize_line_item_metadata(item.metadata.clone());
            entities::order_line_item::ActiveModel {
                id: Set(order_line_item_id),
                order_id: Set(order_id),
                product_id: Set(item.product_id),
                variant_id: Set(item.variant_id),
                fulfillment_requirement: Set(item.fulfillment_requirement.as_str().to_string()),
                shipping_profile_slug: Set(shipping_profile_slug.unwrap_or_default()),
                seller_id: Set(normalize_seller_id(item.seller_id.as_deref())),
                sku: Set(item.sku.clone()),
                quantity: Set(item.quantity),
                unit_price: Set(item.unit_price),
                total_price: Set(item.unit_price * Decimal::from(item.quantity)),
                currency_code: Set(currency_code.clone()),
                metadata: Set(item_metadata),
                created_at: Set(now.into()),
            }
            .insert(&txn)
            .await?;
            order_line_item_ids.push(order_line_item_id);

            entities::order_line_item_translation::ActiveModel {
                id: Set(generate_id()),
                order_line_item_id: Set(order_line_item_id),
                locale: Set(preferred_locale.clone()),
                title: Set(item.title.clone()),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }
            .insert(&txn)
            .await?;
        }

        for adjustment in &input.adjustments {
            entities::order_adjustment::ActiveModel {
                id: Set(generate_id()),
                order_id: Set(order_id),
                order_line_item_id: Set(adjustment
                    .line_item_index
                    .map(|index| order_line_item_ids[index])),
                source_type: Set(normalize_adjustment_source_type(&adjustment.source_type)?),
                source_id: Set(normalize_adjustment_source_id(
                    adjustment.source_id.as_deref(),
                )),
                amount: Set(adjustment.amount),
                currency_code: Set(currency_code.clone()),
                metadata: Set(sanitize_adjustment_metadata(adjustment.metadata.clone())),
                created_at: Set(now.into()),
            }
            .insert(&txn)
            .await?;
        }

        for tax_line in &input.tax_lines {
            entities::order_tax_line::ActiveModel {
                id: Set(generate_id()),
                order_id: Set(order_id),
                order_line_item_id: Set(tax_line
                    .line_item_index
                    .map(|index| order_line_item_ids[index])),
                shipping_option_id: Set(tax_line.shipping_option_id),
                description: Set(normalize_tax_line_description(
                    tax_line.description.as_deref(),
                )),
                provider_id: Set(normalize_tax_provider_id(&tax_line.provider_id)?),
                rate: Set(tax_line.rate),
                amount: Set(tax_line.amount),
                currency_code: Set(currency_code.clone()),
                metadata: Set(sanitize_tax_line_metadata(tax_line.metadata.clone())),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }
            .insert(&txn)
            .await?;
        }

        if let Some(identity) = checkout_identity {
            let normalized_snapshot_hash = identity.snapshot_hash.trim().to_ascii_lowercase();
            let normalized_request_hash = identity.request_hash.trim().to_ascii_lowercase();
            entities::order_checkout_identity::ActiveModel {
                checkout_operation_id: Set(identity.checkout_operation_id),
                tenant_id: Set(tenant_id),
                order_id: Set(order_id),
                source_cart_id: Set(Some(identity.source_cart_id)),
                payment_collection_id: Set(identity.payment_collection_id),
                shipping_option_id: Set(identity.shipping_option_id),
                snapshot_hash: Set(Some(normalized_snapshot_hash)),
                request_hash: Set(Some(normalized_request_hash)),
                created_at: Set(now.into()),
            }
            .insert(&txn)
            .await?;
        }

        // The event carries the order total in the currency's minor units. A total that cannot be
        // represented in minor units must fail the transaction instead of being published as a
        // silently wrong value.
        let total_minor_units = money::to_minor_units(total_amount, currency_code.as_str())
            .map_err(|error| {
                OrderError::Validation(format!(
                    "order total {total_amount} has no minor-unit form in {currency_code}: {error}"
                ))
            })?;

        self.event_bus
            .publish_in_tx(
                &txn,
                tenant_id,
                (!actor_id.is_nil()).then_some(actor_id),
                DomainEvent::OrderPlaced {
                    order_id,
                    customer_id: input.customer_id,
                    total: total_minor_units,
                    currency: currency_code,
                },
            )
            .await?;

        let response = self
            .get_order_response_in_tx(&txn, tenant_id, order_id, preferred_locale.as_str(), None)
            .await?;
        flex_fence.verify_before_commit(&txn).await?;
        txn.commit().await?;
        Ok(response)
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id, order_id = %order_id))]
    pub async fn get_order(&self, tenant_id: Uuid, order_id: Uuid) -> OrderResult<OrderResponse> {
        let txn = self.read_snapshot().await?;
        if tenant_id.is_nil() || order_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id and order_id must be valid non-nil UUIDs".into(),
            ));
        }
        let order = self
            .load_order_model_in_tx(&txn, tenant_id, order_id)
            .await?;
        let locale = Self::saved_order_locale(&order.metadata);
        let result = self.build_response(&txn, order, &locale, None).await?;
        txn.commit().await?;
        Ok(result)
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id, order_id = %order_id, locale = %locale, fallback_locale = ?fallback_locale))]
    pub async fn get_order_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        order_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> OrderResult<OrderResponse> {
        if tenant_id.is_nil() || order_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id and order_id must be valid non-nil UUIDs".to_string(),
            ));
        }
        let txn = self.read_snapshot().await?;
        let response = self
            .get_order_response_in_tx(&txn, tenant_id, order_id, locale, fallback_locale)
            .await?;
        txn.commit().await?;
        Ok(response)
    }

    pub async fn list_orders(
        &self,
        tenant_id: Uuid,
        input: ListOrdersInput,
    ) -> OrderResult<(Vec<OrderResponse>, u64)> {
        let txn = self.read_snapshot().await?;
        let result = self
            .list_orders_in_tx(&txn, tenant_id, input, None, None)
            .await?;
        txn.commit().await?;
        Ok(result)
    }

    pub async fn list_orders_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        input: ListOrdersInput,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> OrderResult<(Vec<OrderResponse>, u64)> {
        let txn = self.read_snapshot().await?;
        let result = self
            .list_orders_in_tx(&txn, tenant_id, input, Some(locale), fallback_locale)
            .await?;
        txn.commit().await?;
        Ok(result)
    }

    async fn list_orders_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        input: ListOrdersInput,
        locale: Option<&str>,
        fallback_locale: Option<&str>,
    ) -> OrderResult<(Vec<OrderResponse>, u64)> {
        if tenant_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id must be a valid non-nil UUID".to_string(),
            ));
        }
        if matches!(input.customer_id, Some(id) if id.is_nil()) {
            return Err(OrderError::Validation(
                "customer_id cannot be a nil UUID".to_string(),
            ));
        }

        let page = input.page.max(1);
        let per_page = input.per_page.clamp(1, 100);

        let mut query =
            entities::order::Entity::find().filter(entities::order::Column::TenantId.eq(tenant_id));

        if let Some(status) = input
            .status
            .as_ref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        {
            query = query.filter(entities::order::Column::Status.eq(status));
        }
        if let Some(customer_id) = input.customer_id {
            query = query.filter(entities::order::Column::CustomerId.eq(customer_id));
        }

        let total = query.clone().count(txn).await?;
        let offset = page.saturating_sub(1).saturating_mul(per_page);
        if offset >= total {
            return Ok((Vec::new(), total));
        }
        let orders = query
            .order_by_desc(entities::order::Column::CreatedAt)
            .order_by_desc(entities::order::Column::Id)
            .offset(offset)
            .limit(per_page)
            .all(txn)
            .await?;

        let mut items = Vec::with_capacity(orders.len());
        for order in orders {
            let saved = Self::saved_order_locale(&order.metadata);
            items.push(
                self.build_response(txn, order, locale.unwrap_or(&saved), fallback_locale)
                    .await?,
            );
        }

        Ok((items, total))
    }

    pub async fn confirm_order(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
    ) -> OrderResult<OrderResponse> {
        self.transition_order(
            tenant_id,
            actor_id,
            order_id,
            STATUS_PENDING,
            STATUS_CONFIRMED,
            |active, now| {
                active.confirmed_at = Set(Some(now.into()));
            },
        )
        .await
    }

    pub async fn mark_paid(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        payment_id: String,
        payment_method: String,
    ) -> OrderResult<OrderResponse> {
        let payment_id = payment_id.trim();
        let payment_method = payment_method.trim();
        if payment_id.is_empty() || payment_method.is_empty() {
            return Err(OrderError::Validation(
                "payment_id and payment_method are required".to_string(),
            ));
        }
        if payment_id.len() > 100 {
            return Err(OrderError::Validation(
                "payment_id must not exceed 100 characters".to_string(),
            ));
        }
        if payment_method.len() > 100 {
            return Err(OrderError::Validation(
                "payment_method must not exceed 100 characters".to_string(),
            ));
        }
        let payment_id = payment_id.to_string();
        let payment_method = payment_method.to_string();

        self.transition_order(
            tenant_id,
            actor_id,
            order_id,
            STATUS_CONFIRMED,
            STATUS_PAID,
            move |active, now| {
                active.payment_id = Set(Some(payment_id.clone()));
                active.payment_method = Set(Some(payment_method.clone()));
                active.paid_at = Set(Some(now.into()));
            },
        )
        .await
    }

    pub async fn ship_order(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        tracking_number: String,
        carrier: String,
    ) -> OrderResult<OrderResponse> {
        let tracking_number = tracking_number.trim();
        let carrier = carrier.trim();
        if tracking_number.is_empty() || carrier.is_empty() {
            return Err(OrderError::Validation(
                "tracking_number and carrier are required".to_string(),
            ));
        }
        if tracking_number.len() > 100 {
            return Err(OrderError::Validation(
                "tracking_number must not exceed 100 characters".to_string(),
            ));
        }
        if carrier.len() > 100 {
            return Err(OrderError::Validation(
                "carrier must not exceed 100 characters".to_string(),
            ));
        }
        let tracking_number = tracking_number.to_string();
        let carrier = carrier.to_string();

        self.transition_order(
            tenant_id,
            actor_id,
            order_id,
            STATUS_PAID,
            STATUS_SHIPPED,
            move |active, now| {
                active.tracking_number = Set(Some(tracking_number.clone()));
                active.carrier = Set(Some(carrier.clone()));
                active.shipped_at = Set(Some(now.into()));
            },
        )
        .await
    }

    pub async fn deliver_order(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        delivered_signature: Option<String>,
    ) -> OrderResult<OrderResponse> {
        tracing::debug!(
            tenant_id = %tenant_id,
            actor_id = %actor_id,
            order_id = %order_id,
            "delivering order"
        );
        if tenant_id.is_nil() || order_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id and order_id must be valid non-nil UUIDs".to_string(),
            ));
        }
        let delivered_signature = trim_optional_text(delivered_signature);
        if let Some(ref sig) = delivered_signature
            && sig.len() > 255
        {
            return Err(OrderError::Validation(
                "delivered_signature must not exceed 255 characters".to_string(),
            ));
        }

        let txn = self.db.begin().await?;
        let existing = find_order_for_update_in_tx(&txn, tenant_id, order_id).await?;
        let preferred_locale = Self::saved_order_locale(&existing.metadata);
        if existing.status != STATUS_SHIPPED {
            txn.rollback().await?;
            return Err(OrderError::InvalidTransition {
                from: existing.status,
                to: STATUS_DELIVERED.to_string(),
            });
        }

        let old_status = existing.status.clone();
        let mut active: entities::order::ActiveModel = existing.into();
        let now = Utc::now();
        active.status = Set(STATUS_DELIVERED.to_string());
        active.delivered_signature = Set(delivered_signature);
        active.delivered_at = Set(Some(now.into()));
        active.updated_at = Set(now.into());
        active.update(&txn).await?;

        self.publish_status_changed(
            &txn,
            tenant_id,
            actor_id,
            order_id,
            &old_status,
            STATUS_DELIVERED,
        )
        .await?;
        self.event_bus
            .publish_in_tx(
                &txn,
                tenant_id,
                (!actor_id.is_nil()).then_some(actor_id),
                DomainEvent::OrderCompleted { order_id },
            )
            .await?;

        let response = self
            .get_order_response_in_tx(&txn, tenant_id, order_id, preferred_locale.as_str(), None)
            .await?;
        txn.commit().await?;
        Ok(response)
    }

    pub async fn cancel_order(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        reason: Option<String>,
    ) -> OrderResult<OrderResponse> {
        self.cancel_order_inner(
            tenant_id,
            actor_id,
            order_id,
            reason,
            OrderCancellationAdmission::Ordinary,
            None,
        )
        .await
    }

    /// Compensation has no authority to unwind payment or fulfillment. Recheck
    /// the unpaid lifecycle admission under the same lock that owns cancellation.
    pub(crate) async fn cancel_order_for_checkout_compensation(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        reason: Option<String>,
    ) -> OrderResult<OrderResponse> {
        self.cancel_order_inner(
            tenant_id,
            actor_id,
            order_id,
            reason,
            OrderCancellationAdmission::CheckoutCompensation,
            None,
        )
        .await
    }

    pub(crate) async fn cancel_order_for_checkout_compensation_with_local_effect<E>(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        reason: Option<String>,
        effect: &dyn NativeOrderCancellationEffect<Error = E>,
    ) -> Result<OrderResponse, E>
    where
        E: From<OrderError> + Send,
    {
        self.cancel_order_inner(
            tenant_id,
            actor_id,
            order_id,
            reason,
            OrderCancellationAdmission::CheckoutCompensation,
            Some(effect),
        )
        .await
    }

    /// Run the embedded effect after Order accepts the transition and before writing status
    /// and events. The host must install only one release writer for this cancellation path.
    pub(crate) async fn cancel_order_with_local_effect<E>(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        reason: Option<String>,
        effect: &dyn NativeOrderCancellationEffect<Error = E>,
    ) -> Result<OrderResponse, E>
    where
        E: From<OrderError> + Send,
    {
        self.cancel_order_inner(
            tenant_id,
            actor_id,
            order_id,
            reason,
            OrderCancellationAdmission::Ordinary,
            Some(effect),
        )
        .await
    }

    async fn cancel_order_inner<E>(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        reason: Option<String>,
        admission: OrderCancellationAdmission,
        effect: Option<&dyn NativeOrderCancellationEffect<Error = E>>,
    ) -> Result<OrderResponse, E>
    where
        E: From<OrderError> + Send,
    {
        tracing::debug!(
            tenant_id = %tenant_id,
            actor_id = %actor_id,
            order_id = %order_id,
            "cancelling order"
        );
        if tenant_id.is_nil() || order_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id and order_id must be valid non-nil UUIDs".to_string(),
            )
            .into());
        }
        let cancel_reason = trim_optional_text(reason);
        if let Some(ref r) = cancel_reason
            && r.len() > 500
        {
            return Err(OrderError::Validation(
                "cancellation reason must not exceed 500 characters".to_string(),
            )
            .into());
        }

        let txn = self.db.begin().await.map_err(OrderError::from)?;
        let existing = find_order_for_update_in_tx(&txn, tenant_id, order_id).await?;
        let preferred_locale = Self::saved_order_locale(&existing.metadata);
        if !admission.allows(&existing.status) {
            txn.rollback().await.map_err(OrderError::from)?;
            return Err(OrderError::InvalidTransition {
                from: existing.status,
                to: STATUS_CANCELLED.to_string(),
            }
            .into());
        }

        if let Some(effect) = effect {
            // The parent Order is already locked (SQLite has the writer fence). No price,
            // localization, or peer reads enter this embedded hook.
            use entities::order_line_item as line;
            let lines = line::Entity::find()
                .filter(line::Column::OrderId.eq(order_id))
                .select_only()
                .column(line::Column::Id)
                .column(line::Column::VariantId)
                .column(line::Column::Quantity)
                .column(line::Column::Metadata)
                .order_by_asc(line::Column::Id)
                .limit((MAX_ORDER_LINE_INVENTORY_BINDINGS + 1) as u64)
                .into_model::<OrderCancellationLineRow>()
                .all(&txn)
                .await
                .map_err(OrderError::from)?;
            if lines.len() > MAX_ORDER_LINE_INVENTORY_BINDINGS {
                return Err(OrderError::Validation(
                    "order exceeds the embedded cancellation line limit".into(),
                )
                .into());
            }
            let scope = OrderCancellationScope {
                order_id,
                tenant_id,
                actor_id,
                metadata: existing.metadata.clone(),
                lines: lines.into_iter().map(Into::into).collect(),
            };
            effect.apply(&txn, &scope).await?;
        }

        let old_status = existing.status.clone();
        let mut active: entities::order::ActiveModel = existing.into();
        let now = Utc::now();
        active.status = Set(STATUS_CANCELLED.to_string());
        active.cancellation_reason = Set(cancel_reason.clone());
        active.cancelled_at = Set(Some(now.into()));
        active.updated_at = Set(now.into());
        active.update(&txn).await.map_err(OrderError::from)?;

        self.publish_status_changed(
            &txn,
            tenant_id,
            actor_id,
            order_id,
            &old_status,
            STATUS_CANCELLED,
        )
        .await?;
        self.event_bus
            .publish_in_tx(
                &txn,
                tenant_id,
                (!actor_id.is_nil()).then_some(actor_id),
                DomainEvent::OrderCancelled {
                    order_id,
                    reason: cancel_reason,
                },
            )
            .await
            .map_err(OrderError::from)?;

        let response = self
            .get_order_response_in_tx(&txn, tenant_id, order_id, preferred_locale.as_str(), None)
            .await
            .map_err(E::from)?;
        txn.commit().await.map_err(OrderError::from)?;
        Ok(response)
    }

    async fn transition_order<F>(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        expected_from: &str,
        next_status: &str,
        mutate: F,
    ) -> OrderResult<OrderResponse>
    where
        F: FnOnce(&mut entities::order::ActiveModel, chrono::DateTime<Utc>),
    {
        tracing::debug!(
            tenant_id = %tenant_id,
            actor_id = %actor_id,
            order_id = %order_id,
            expected_from,
            next_status,
            "transitioning order status"
        );
        if tenant_id.is_nil() || order_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id and order_id must be valid non-nil UUIDs".to_string(),
            ));
        }

        let txn = self.db.begin().await?;
        let existing = find_order_for_update_in_tx(&txn, tenant_id, order_id).await?;
        let preferred_locale = Self::saved_order_locale(&existing.metadata);
        if existing.status != expected_from {
            txn.rollback().await?;
            return Err(OrderError::InvalidTransition {
                from: existing.status,
                to: next_status.to_string(),
            });
        }

        let old_status = existing.status.clone();
        let mut active: entities::order::ActiveModel = existing.into();
        let now = Utc::now();
        active.status = Set(next_status.to_string());
        active.updated_at = Set(now.into());
        mutate(&mut active, now);
        active.update(&txn).await?;

        self.publish_status_changed(
            &txn,
            tenant_id,
            actor_id,
            order_id,
            &old_status,
            next_status,
        )
        .await?;

        let response = self
            .get_order_response_in_tx(&txn, tenant_id, order_id, preferred_locale.as_str(), None)
            .await?;
        txn.commit().await?;
        Ok(response)
    }

    async fn publish_status_changed(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        old_status: &str,
        new_status: &str,
    ) -> OrderResult<()> {
        self.event_bus
            .publish_in_tx(
                txn,
                tenant_id,
                (!actor_id.is_nil()).then_some(actor_id),
                DomainEvent::OrderStatusChanged {
                    order_id,
                    old_status: old_status.to_string(),
                    new_status: new_status.to_string(),
                },
            )
            .await?;

        Ok(())
    }

    async fn load_order_model_in_tx<C>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        order_id: Uuid,
    ) -> OrderResult<entities::order::Model>
    where
        C: sea_orm::ConnectionTrait,
    {
        entities::order::Entity::find_by_id(order_id)
            .filter(entities::order::Column::TenantId.eq(tenant_id))
            .one(conn)
            .await?
            .ok_or(OrderError::OrderNotFound(order_id))
    }

    async fn get_order_response_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        order_id: Uuid,
        locale: &str,
        fallback: Option<&str>,
    ) -> OrderResult<OrderResponse> {
        if tenant_id.is_nil() || order_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id and order_id must be valid non-nil UUIDs".into(),
            ));
        }
        let order = self
            .load_order_model_in_tx(txn, tenant_id, order_id)
            .await?;
        self.build_response(txn, order, locale, fallback).await
    }

    async fn build_response(
        &self,
        txn: &DatabaseTransaction,
        order: entities::order::Model,
        preferred_locale: &str,
        fallback_locale: Option<&str>,
    ) -> OrderResult<OrderResponse> {
        let line_items = entities::order_line_item::Entity::find()
            .filter(entities::order_line_item::Column::OrderId.eq(order.id))
            .order_by_asc(entities::order_line_item::Column::CreatedAt)
            .all(txn)
            .await?;
        let title_map =
            load_line_item_titles(txn, &line_items, preferred_locale, fallback_locale).await?;
        let adjustments = entities::order_adjustment::Entity::find()
            .filter(entities::order_adjustment::Column::OrderId.eq(order.id))
            .order_by_asc(entities::order_adjustment::Column::CreatedAt)
            .all(txn)
            .await?;
        let tax_lines = entities::order_tax_line::Entity::find()
            .filter(entities::order_tax_line::Column::OrderId.eq(order.id))
            .order_by_asc(entities::order_tax_line::Column::CreatedAt)
            .all(txn)
            .await?;
        let resolved_metadata = self
            .resolve_order_metadata(
                txn,
                order.tenant_id,
                order.id,
                preferred_locale,
                fallback_locale,
                &order.metadata,
            )
            .await?;
        let subtotal_amount = subtotal_amount(&line_items);
        let adjustment_total = adjustment_total(&adjustments);

        Ok(OrderResponse {
            id: order.id,
            tenant_id: order.tenant_id,
            channel_id: order.channel_id,
            channel_slug: order.channel_slug,
            customer_id: order.customer_id,
            status: order.status,
            currency_code: order.currency_code,
            subtotal_amount,
            adjustment_total,
            shipping_total: order.shipping_total,
            total_amount: order.total_amount,
            tax_total: order.tax_total,
            tax_included: order.tax_included,
            metadata: resolved_metadata,
            payment_id: order.payment_id,
            payment_method: order.payment_method,
            tracking_number: order.tracking_number,
            carrier: order.carrier,
            cancellation_reason: order.cancellation_reason,
            delivered_signature: order.delivered_signature,
            created_at: order.created_at.with_timezone(&Utc),
            updated_at: order.updated_at.with_timezone(&Utc),
            confirmed_at: order.confirmed_at.map(|value| value.with_timezone(&Utc)),
            paid_at: order.paid_at.map(|value| value.with_timezone(&Utc)),
            shipped_at: order.shipped_at.map(|value| value.with_timezone(&Utc)),
            delivered_at: order.delivered_at.map(|value| value.with_timezone(&Utc)),
            cancelled_at: order.cancelled_at.map(|value| value.with_timezone(&Utc)),
            line_items: {
                let mut projected = Vec::with_capacity(line_items.len());
                for item in line_items {
                    let fulfillment_requirement =
                        order_line_item_fulfillment_requirement(&item.fulfillment_requirement)?;
                    let shipping_profile_slug = match fulfillment_requirement {
                        OrderLineFulfillmentRequirement::Digital => None,
                        OrderLineFulfillmentRequirement::Physical => {
                            Some(item.shipping_profile_slug.trim().to_ascii_lowercase())
                        }
                    };
                    if fulfillment_requirement == OrderLineFulfillmentRequirement::Physical
                        && shipping_profile_slug.as_deref().is_none_or(str::is_empty)
                    {
                        return Err(OrderError::Validation(format!(
                            "physical order line {} has no shipping profile",
                            item.id
                        )));
                    }
                    if fulfillment_requirement == OrderLineFulfillmentRequirement::Digital
                        && !item.shipping_profile_slug.trim().is_empty()
                    {
                        return Err(OrderError::Validation(format!(
                            "digital order line {} has a shipping profile",
                            item.id
                        )));
                    }
                    projected.push(OrderLineItemResponse {
                        id: item.id,
                        order_id: item.order_id,
                        product_id: item.product_id,
                        variant_id: item.variant_id,
                        fulfillment_requirement,
                        shipping_profile_slug,
                        seller_id: item.seller_id,
                        sku: item.sku,
                        title: title_map.get(&item.id).cloned().unwrap_or_default(),
                        quantity: item.quantity,
                        unit_price: item.unit_price,
                        total_price: item.total_price,
                        currency_code: item.currency_code,
                        metadata: item.metadata,
                        created_at: item.created_at.with_timezone(&Utc),
                    });
                }
                Ok::<_, OrderError>(projected)?
            },
            adjustments: adjustments
                .into_iter()
                .map(|adjustment| OrderAdjustmentResponse {
                    id: adjustment.id,
                    order_id: adjustment.order_id,
                    line_item_id: adjustment.order_line_item_id,
                    source_type: adjustment.source_type,
                    source_id: adjustment.source_id,
                    amount: adjustment.amount,
                    currency_code: adjustment.currency_code,
                    metadata: adjustment.metadata,
                    created_at: adjustment.created_at.with_timezone(&Utc),
                })
                .collect(),
            tax_lines: tax_lines
                .into_iter()
                .map(|line| OrderTaxLineResponse {
                    id: line.id,
                    order_id: line.order_id,
                    line_item_id: line.order_line_item_id,
                    shipping_option_id: line.shipping_option_id,
                    description: line.description,
                    provider_id: line.provider_id,
                    rate: line.rate,
                    amount: line.amount,
                    currency_code: line.currency_code,
                    metadata: line.metadata,
                    created_at: line.created_at.with_timezone(&Utc),
                    updated_at: line.updated_at.with_timezone(&Utc),
                })
                .collect(),
        })
    }

    fn validate_line_item(item: &CreateOrderLineItemInput) -> OrderResult<()> {
        item.validate()
            .map_err(|error| OrderError::Validation(error.to_string()))?;
        if matches!(item.product_id, Some(id) if id.is_nil()) {
            return Err(OrderError::Validation(
                "item product_id cannot be a nil UUID".to_string(),
            ));
        }
        if matches!(item.variant_id, Some(id) if id.is_nil()) {
            return Err(OrderError::Validation(
                "item variant_id cannot be a nil UUID".to_string(),
            ));
        }
        normalize_order_line_item_shipping_profile(
            item.fulfillment_requirement,
            item.shipping_profile_slug.as_deref(),
        )?;
        if item.unit_price < Decimal::ZERO {
            return Err(OrderError::Validation(
                "unit_price cannot be negative".to_string(),
            ));
        }
        Ok(())
    }

    fn validate_adjustments(
        adjustments: &[CreateOrderAdjustmentInput],
        line_item_count: usize,
    ) -> OrderResult<Decimal> {
        let mut adjustment_total = Decimal::ZERO;
        for adjustment in adjustments {
            adjustment
                .validate()
                .map_err(|error| OrderError::Validation(error.to_string()))?;
            if adjustment.amount <= Decimal::ZERO {
                return Err(OrderError::Validation(
                    "adjustment amount must be greater than zero".to_string(),
                ));
            }
            if let Some(index) = adjustment.line_item_index
                && index >= line_item_count
            {
                return Err(OrderError::Validation(format!(
                    "adjustment line_item_index {index} is out of range"
                )));
            }
            adjustment_total += adjustment.amount;
        }
        Ok(adjustment_total)
    }

    /// Sum of order-level adjustments scoped to shipping (`metadata.scope == "shipping"`).
    fn shipping_adjustment_total(adjustments: &[CreateOrderAdjustmentInput]) -> Decimal {
        adjustments
            .iter()
            .filter(|adjustment| {
                adjustment.line_item_index.is_none()
                    && adjustment
                        .metadata
                        .get("scope")
                        .and_then(serde_json::Value::as_str)
                        == Some("shipping")
            })
            .fold(Decimal::ZERO, |acc, adjustment| acc + adjustment.amount)
    }

    fn validate_tax_lines(
        tax_lines: &[CreateOrderTaxLineInput],
        line_item_count: usize,
        currency_code: &str,
    ) -> OrderResult<Decimal> {
        let mut tax_total = Decimal::ZERO;
        for tax_line in tax_lines {
            tax_line
                .validate()
                .map_err(|error| OrderError::Validation(error.to_string()))?;
            if matches!(tax_line.shipping_option_id, Some(id) if id.is_nil()) {
                return Err(OrderError::Validation(
                    "tax line shipping_option_id cannot be a nil UUID".to_string(),
                ));
            }
            if tax_line.amount <= Decimal::ZERO {
                return Err(OrderError::Validation(
                    "tax line amount must be greater than zero".to_string(),
                ));
            }
            if tax_line.rate < Decimal::ZERO {
                return Err(OrderError::Validation(
                    "tax line rate must be zero or greater".to_string(),
                ));
            }
            if let Some(index) = tax_line.line_item_index
                && index >= line_item_count
            {
                return Err(OrderError::Validation(format!(
                    "tax line line_item_index {index} is out of range"
                )));
            }
            if tax_line.currency_code.trim().to_ascii_uppercase() != currency_code {
                return Err(OrderError::Validation(
                    "tax line currency_code must match order currency".to_string(),
                ));
            }
            tax_total += tax_line.amount;
        }
        Ok(tax_total)
    }

    async fn prepare_order_custom_fields_for_create(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        locale: &str,
        metadata: Value,
    ) -> OrderResult<PreparedAttachedValuesWrite> {
        let schema = load_order_custom_fields_schema(txn, tenant_id).await?;
        if schema.active_definitions().is_empty() {
            return prepare_attached_values_create(schema, Some(metadata), locale)
                .map_err(|error| OrderError::Validation(error.to_string()));
        }

        prepare_donor_attached_values_create(schema, &metadata, locale)
            .map_err(|error| OrderError::Validation(error.to_string()))
    }

    async fn resolve_order_metadata(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        order_id: Uuid,
        preferred_locale: &str,
        fallback_locale: Option<&str>,
        metadata: &Value,
    ) -> OrderResult<Value> {
        let schema = load_order_custom_fields_schema(txn, tenant_id).await?;
        let resolver = AttachedPayloadResolver::new(
            &schema,
            preferred_locale,
            fallback_locale.unwrap_or(preferred_locale),
        );
        if !schema
            .active_definitions()
            .iter()
            .any(|definition| definition.is_localized)
        {
            return Ok(resolver
                .resolve(metadata, None)
                .unwrap_or_else(|| serde_json::json!({})));
        }
        let scope = FlexAttachedBatchScope {
            tenant_id,
            donor: FlexDonorId("order".into()),
            entity_ids: vec![order_id],
        };
        let values = read_verified_localized_batch(self.attached_values()?, txn, &scope)
            .await
            .map_err(Self::map_attached_storage_error)?;
        Ok(resolver
            .resolve(metadata, values.get(&order_id))
            .unwrap_or_else(|| serde_json::json!({})))
    }

    fn saved_order_locale(metadata: &Value) -> String {
        Self::order_locale_from_metadata(metadata)
            .and_then(Value::as_str)
            .and_then(normalize_locale_tag)
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_owned())
    }

    fn order_locale_from_metadata(metadata: &Value) -> Option<&Value> {
        metadata
            .get("locale")
            .or_else(|| metadata.get("locale_code"))
            .or_else(|| {
                metadata
                    .get("cart_context")
                    .and_then(Value::as_object)
                    .and_then(|context| context.get("locale"))
            })
            .or_else(|| {
                metadata
                    .get("context")
                    .and_then(Value::as_object)
                    .and_then(|context| context.get("locale"))
            })
            .or_else(|| {
                metadata
                    .get("store_context")
                    .and_then(Value::as_object)
                    .and_then(|context| context.get("locale"))
            })
    }
}

fn can_cancel(status: &str) -> bool {
    matches!(
        status,
        STATUS_PENDING | STATUS_CONFIRMED | STATUS_PAID | STATUS_SHIPPED
    )
}

fn subtotal_amount(line_items: &[entities::order_line_item::Model]) -> Decimal {
    line_items
        .iter()
        .fold(Decimal::ZERO, |acc, item| acc + item.total_price)
}

fn adjustment_total(adjustments: &[entities::order_adjustment::Model]) -> Decimal {
    adjustments
        .iter()
        .fold(Decimal::ZERO, |acc, adjustment| acc + adjustment.amount)
}

fn map_order_change_response(change: entities::order_change::Model) -> OrderChangeResponse {
    OrderChangeResponse {
        id: change.id,
        tenant_id: change.tenant_id,
        order_id: change.order_id,
        created_by: change.created_by,
        change_type: change.change_type,
        status: change.status,
        description: change.description,
        preview: change.preview,
        metadata: change.metadata,
        created_at: change.created_at.into(),
        updated_at: change.updated_at.into(),
        applied_at: change.applied_at.map(Into::into),
        cancelled_at: change.cancelled_at.map(Into::into),
    }
}

fn map_order_return_response(
    value: entities::order_return::Model,
    items: Vec<entities::order_return_item::Model>,
) -> OrderReturnResponse {
    OrderReturnResponse {
        id: value.id,
        tenant_id: value.tenant_id,
        order_id: value.order_id,
        reason: value.reason,
        note: value.note,
        status: value.status,
        resolution_type: value.resolution_type,
        refund_id: value.refund_id,
        order_change_id: value.order_change_id,
        metadata: value.metadata,
        items: items
            .into_iter()
            .map(map_order_return_item_response)
            .collect(),
        created_at: value.created_at.with_timezone(&Utc),
        updated_at: value.updated_at.with_timezone(&Utc),
        completed_at: value.completed_at.map(|ts| ts.with_timezone(&Utc)),
        cancelled_at: value.cancelled_at.map(|ts| ts.with_timezone(&Utc)),
    }
}

fn normalize_return_resolution_type(value: Option<String>) -> OrderResult<Option<String>> {
    let Some(value) = trim_optional_text(value) else {
        return Ok(None);
    };
    let normalized = value.to_ascii_lowercase();
    match normalized.as_str() {
        RETURN_RESOLUTION_REFUND
        | RETURN_RESOLUTION_EXCHANGE
        | RETURN_RESOLUTION_CLAIM
        | RETURN_RESOLUTION_STORE_CREDIT => Ok(Some(normalized)),
        _ => Err(OrderError::Validation(format!(
            "invalid return resolution_type `{value}`; expected refund, exchange, claim, or store_credit"
        ))),
    }
}

fn validate_return_resolution_links(
    resolution_type: Option<&str>,
    refund_id: Option<Uuid>,
    order_change_id: Option<Uuid>,
) -> OrderResult<()> {
    if matches!(refund_id, Some(id) if id.is_nil()) {
        return Err(OrderError::Validation(
            "refund_id cannot be a nil UUID".to_string(),
        ));
    }
    if matches!(order_change_id, Some(id) if id.is_nil()) {
        return Err(OrderError::Validation(
            "order_change_id cannot be a nil UUID".to_string(),
        ));
    }

    match resolution_type {
        None => {
            if refund_id.is_some() || order_change_id.is_some() {
                return Err(OrderError::Validation(
                    "return resolution links require resolution_type".to_string(),
                ));
            }
        }
        Some(RETURN_RESOLUTION_REFUND) => {
            if refund_id.is_none() {
                return Err(OrderError::Validation(
                    "refund return resolution requires refund_id".to_string(),
                ));
            }
            if order_change_id.is_some() {
                return Err(OrderError::Validation(
                    "refund return resolution must not include order_change_id".to_string(),
                ));
            }
        }
        Some(RETURN_RESOLUTION_EXCHANGE) => {
            if order_change_id.is_none() {
                return Err(OrderError::Validation(
                    "exchange return resolution requires order_change_id".to_string(),
                ));
            }
        }
        Some(RETURN_RESOLUTION_CLAIM) => {
            if order_change_id.is_none() {
                return Err(OrderError::Validation(
                    "claim return resolution requires order_change_id".to_string(),
                ));
            }
            if refund_id.is_some() {
                return Err(OrderError::Validation(
                    "claim return resolution must not include refund_id".to_string(),
                ));
            }
        }
        Some(RETURN_RESOLUTION_STORE_CREDIT) => {
            if refund_id.is_some() || order_change_id.is_some() {
                return Err(OrderError::Validation(
                    "store_credit return resolution must not include refund_id or order_change_id"
                        .to_string(),
                ));
            }
        }
        Some(other) => {
            return Err(OrderError::Validation(format!(
                "unsupported return resolution type: {other}"
            )));
        }
    }
    Ok(())
}

fn map_order_return_item_response(
    value: entities::order_return_item::Model,
) -> OrderReturnItemResponse {
    OrderReturnItemResponse {
        id: value.id,
        tenant_id: value.tenant_id,
        return_id: value.return_id,
        order_id: value.order_id,
        line_item_id: value.line_item_id,
        quantity: value.quantity,
        reason: value.reason,
        note: value.note,
        metadata: value.metadata,
        created_at: value.created_at.with_timezone(&Utc),
        updated_at: value.updated_at.with_timezone(&Utc),
    }
}

async fn load_order_custom_fields_schema(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
) -> OrderResult<CustomFieldsSchema> {
    let rows = order_field_definitions_storage::Entity::find()
        .filter(order_field_definitions_storage::Column::TenantId.eq(tenant_id))
        .filter(order_field_definitions_storage::Column::IsActive.eq(true))
        .order_by_asc(order_field_definitions_storage::Column::Position)
        .all(db)
        .await?;

    let definitions = rows
        .into_iter()
        .map(order_field_definition_from_row)
        .collect::<Result<Vec<_>, _>>()?;

    Ok(CustomFieldsSchema::new(definitions))
}

fn order_field_definition_from_row(
    row: order_field_definitions_storage::Model,
) -> OrderResult<FieldDefinition> {
    field_definition_from_source(&row).map_err(|err| OrderError::Validation(err.to_string()))
}

fn normalize_seller_id(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_owned())
}

fn normalize_adjustment_source_type(value: &str) -> OrderResult<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized.len() > 64 {
        return Err(OrderError::Validation(
            "adjustment source_type must be 1-64 characters".to_string(),
        ));
    }
    Ok(normalized)
}

fn normalize_adjustment_source_id(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_owned())
}

fn sanitize_adjustment_metadata(metadata: Value) -> Value {
    let mut metadata = match metadata {
        Value::Object(object) => object,
        value => return value,
    };

    metadata.remove("label");
    metadata.remove("display_label");
    metadata.remove("localized_label");

    Value::Object(metadata)
}

fn sanitize_line_item_metadata(metadata: Value) -> Value {
    let mut metadata = match metadata {
        Value::Object(object) => object,
        value => return value,
    };

    metadata.remove("seller_label");

    if let Some(Value::Object(mut seller)) = metadata.remove("seller") {
        seller.remove("label");
        metadata.insert("seller".to_string(), Value::Object(seller));
    }

    Value::Object(metadata)
}

fn sanitize_tax_line_metadata(metadata: Value) -> Value {
    let mut metadata = match metadata {
        Value::Object(object) => object,
        value => return value,
    };

    metadata.remove("label");
    metadata.remove("display_label");
    metadata.remove("localized_label");
    metadata.remove("title");
    metadata.remove("name");
    metadata.remove("description");
    metadata.remove("seller_label");

    Value::Object(metadata)
}

fn normalize_tax_line_description(value: Option<&str>) -> Option<String> {
    let normalized = value.map(str::trim)?.to_ascii_lowercase();
    if normalized.is_empty() || normalized.len() > 64 {
        return None;
    }
    if !normalized
        .chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
    {
        return None;
    }
    Some(normalized)
}

fn normalize_tax_provider_id(value: &str) -> OrderResult<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized.len() > 64 {
        return Err(OrderError::Validation(
            "tax line provider_id must be 1-64 characters".to_string(),
        ));
    }
    if !normalized
        .chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
    {
        return Err(OrderError::Validation(
            "tax line provider_id must use lowercase ASCII, digits, underscore, or hyphen"
                .to_string(),
        ));
    }
    Ok(normalized)
}

fn normalize_json_object(value: Value, field_name: &str) -> OrderResult<Value> {
    match value {
        Value::Null => Ok(serde_json::json!({})),
        Value::Object(_) => Ok(value),
        _ => Err(OrderError::Validation(format!(
            "{field_name} must be a JSON object"
        ))),
    }
}

fn normalize_order_change_type(value: &str) -> OrderResult<String> {
    let normalized = value.trim().to_ascii_lowercase().replace('-', "_");
    if normalized.is_empty() {
        return Err(OrderError::Validation(
            "change_type must not be empty".to_string(),
        ));
    }
    if normalized.len() > 64
        || !normalized
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
    {
        return Err(OrderError::Validation(
            "change_type must use lowercase ASCII, digits, underscore, or hyphen".to_string(),
        ));
    }
    Ok(normalized)
}

fn normalize_optional_order_change_type(value: &str) -> OrderResult<Option<String>> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    normalize_order_change_type(value).map(Some)
}

fn normalize_order_change_status_filter(status: &str) -> OrderResult<String> {
    let normalized = status.trim().to_ascii_lowercase();
    if normalized.is_empty()
        || matches!(
            normalized.as_str(),
            ORDER_CHANGE_STATUS_PENDING
                | ORDER_CHANGE_STATUS_APPLIED
                | ORDER_CHANGE_STATUS_CANCELLED
        )
    {
        return Ok(normalized);
    }

    Err(OrderError::Validation(
        "invalid order change status filter: expected one of pending, applied, cancelled"
            .to_string(),
    ))
}

fn trim_optional_text(value: Option<String>) -> Option<String> {
    value.and_then(|raw| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn merge_metadata_patch(existing: Option<Value>, patch: Value) -> Value {
    if patch.is_null() {
        return existing.unwrap_or_else(|| serde_json::json!({}));
    }

    match (existing, patch) {
        (Some(Value::Object(mut existing)), Value::Object(patch)) => {
            existing.extend(patch);
            Value::Object(existing)
        }
        (_, patch) => patch,
    }
}

async fn load_line_item_titles<C>(
    conn: &C,
    line_items: &[entities::order_line_item::Model],
    preferred_locale: &str,
    fallback_locale: Option<&str>,
) -> OrderResult<std::collections::HashMap<Uuid, String>>
where
    C: sea_orm::ConnectionTrait,
{
    let mut titles = std::collections::HashMap::new();
    if line_items.is_empty() {
        return Ok(titles);
    }
    let line_item_ids = line_items.iter().map(|item| item.id).collect::<Vec<_>>();
    let rows = entities::order_line_item_translation::Entity::find()
        .filter(
            entities::order_line_item_translation::Column::OrderLineItemId
                .is_in(line_item_ids.clone()),
        )
        .all(conn)
        .await?;

    let mut rows_by_item =
        std::collections::HashMap::<Uuid, Vec<entities::order_line_item_translation::Model>>::new();
    for row in rows {
        rows_by_item
            .entry(row.order_line_item_id)
            .or_default()
            .push(row);
    }

    for line_item in line_items {
        if let Some(title) = rows_by_item
            .remove(&line_item.id)
            .and_then(|rows| select_order_line_item_title(&rows, preferred_locale, fallback_locale))
        {
            titles.insert(line_item.id, title);
        }
    }

    Ok(titles)
}

fn select_order_line_item_title(
    rows: &[entities::order_line_item_translation::Model],
    preferred_locale: &str,
    fallback_locale: Option<&str>,
) -> Option<String> {
    let preferred_locale = normalize_locale_tag(preferred_locale)?;
    let fallback_locale = fallback_locale.and_then(normalize_locale_tag);

    rows.iter()
        .find(|row| normalize_locale_tag(&row.locale).as_deref() == Some(preferred_locale.as_str()))
        .or_else(|| {
            fallback_locale.as_deref().and_then(|fallback_locale| {
                rows.iter().find(|row| {
                    normalize_locale_tag(&row.locale).as_deref() == Some(fallback_locale)
                })
            })
        })
        .or_else(|| rows.first())
        .map(|row| row.title.clone())
}

impl OrderService {
    #[instrument(skip(self, input, idempotency_key), fields(tenant_id = %tenant_id, order_id = %order_id, actor_id = %actor_id))]
    pub async fn create_order_change(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        idempotency_key: impl Into<String>,
        input: CreateOrderChangeInput,
    ) -> OrderResult<OrderChangeResponse> {
        if tenant_id.is_nil() || actor_id.is_nil() || order_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id, actor_id, and order_id must be valid non-nil UUIDs".to_string(),
            ));
        }

        input
            .validate()
            .map_err(|error| OrderError::Validation(error.to_string()))?;

        let change_type = normalize_order_change_type(&input.change_type)?;
        let description = trim_optional_text(input.description.clone());
        let preview = normalize_json_object(input.preview.clone(), "preview")?;
        let metadata = normalize_json_object(input.metadata.clone(), "metadata")?;
        let key = normalize_idempotency_key(idempotency_key)?;
        let hash = command_request_hash(
            "create_order_change",
            actor_id,
            &serde_json::json!({
                "order_id": order_id,
                "change_type": change_type,
                "description": description,
                "preview": preview,
                "metadata": metadata,
            }),
        )?;

        match admit_command(
            &self.db,
            tenant_id,
            actor_id,
            key,
            "create_order_change",
            hash.as_str(),
        )
        .await?
        {
            CommandReceiptAdmission::Replay(receipt) => replay_command(
                receipt,
                "create_order_change",
                hash.as_str(),
                "order_change",
            ),
            CommandReceiptAdmission::New(receipt) => {
                let result = async {
                    let existing_order =
                        find_order_for_update_in_tx(&receipt.transaction, tenant_id, order_id)
                            .await?;
                    ensure_order_accepts_post_order_work(&existing_order, "create_order_change")?;

                    let now = Utc::now();
                    let row = entities::order_change::ActiveModel {
                        id: Set(generate_id()),
                        tenant_id: Set(tenant_id),
                        order_id: Set(order_id),
                        created_by: Set(actor_id),
                        change_type: Set(change_type),
                        status: Set(ORDER_CHANGE_STATUS_PENDING.to_string()),
                        description: Set(description),
                        preview: Set(preview),
                        metadata: Set(metadata),
                        created_at: Set(now.into()),
                        updated_at: Set(now.into()),
                        applied_at: Set(None),
                        cancelled_at: Set(None),
                    }
                    .insert(&receipt.transaction)
                    .await?;

                    Ok::<_, OrderError>(map_order_change_response(row))
                }
                .await;

                match result {
                    Ok(response) => complete_command(receipt, "order_change", &response).await,
                    Err(error) => rollback_command(receipt, error).await,
                }
            }
        }
    }

    pub async fn get_order_change(
        &self,
        tenant_id: Uuid,
        change_id: Uuid,
    ) -> OrderResult<OrderChangeResponse> {
        if tenant_id.is_nil() || change_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id and change_id must be valid non-nil UUIDs".to_string(),
            ));
        }
        let row = self.load_order_change_model(tenant_id, change_id).await?;
        Ok(map_order_change_response(row))
    }

    pub async fn list_order_changes(
        &self,
        tenant_id: Uuid,
        input: ListOrderChangesInput,
    ) -> OrderResult<(Vec<OrderChangeResponse>, u64)> {
        if tenant_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id must be a valid non-nil UUID".to_string(),
            ));
        }
        if matches!(input.order_id, Some(id) if id.is_nil()) {
            return Err(OrderError::Validation(
                "order_id cannot be a nil UUID".to_string(),
            ));
        }

        let page = input.page.max(1);
        let per_page = input.per_page.clamp(1, 100);
        let mut query = entities::order_change::Entity::find()
            .filter(entities::order_change::Column::TenantId.eq(tenant_id))
            .order_by_desc(entities::order_change::Column::CreatedAt);

        if let Some(order_id) = input.order_id {
            query = query.filter(entities::order_change::Column::OrderId.eq(order_id));
        }
        if let Some(status) = input.status {
            let normalized = normalize_order_change_status_filter(&status)?;
            if !normalized.is_empty() {
                query = query.filter(entities::order_change::Column::Status.eq(normalized));
            }
        }
        if let Some(change_type) = input.change_type {
            let normalized = normalize_optional_order_change_type(&change_type)?;
            if let Some(normalized) = normalized {
                query = query.filter(entities::order_change::Column::ChangeType.eq(normalized));
            }
        }

        let paginator = query.paginate(&self.db, per_page);
        let total = paginator.num_items().await?;
        let rows = paginator.fetch_page(page.saturating_sub(1)).await?;
        Ok((
            rows.into_iter().map(map_order_change_response).collect(),
            total,
        ))
    }

    pub async fn apply_order_change(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        change_id: Uuid,
        idempotency_key: impl Into<String>,
        input: ApplyOrderChangeInput,
    ) -> OrderResult<OrderChangeResponse> {
        self.apply_order_change_with_effect(
            tenant_id,
            actor_id,
            change_id,
            idempotency_key,
            input,
            None,
        )
        .await
    }

    pub(crate) async fn apply_order_change_with_effect(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        change_id: Uuid,
        idempotency_key: impl Into<String>,
        input: ApplyOrderChangeInput,
        effect_fingerprint: Option<String>,
    ) -> OrderResult<OrderChangeResponse> {
        if tenant_id.is_nil() || actor_id.is_nil() || change_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id, actor_id, and change_id must be valid non-nil UUIDs".to_string(),
            ));
        }

        input
            .validate()
            .map_err(|error| OrderError::Validation(error.to_string()))?;
        let metadata = normalize_json_object(input.metadata, "metadata")?;
        let key = normalize_idempotency_key(idempotency_key)?;
        let mut receipt_input = serde_json::json!({"change_id": change_id, "metadata": metadata});
        if let Some(fingerprint) = effect_fingerprint {
            if fingerprint.len() != 64 || !fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(OrderError::Validation(
                    "invalid order change effect fingerprint".into(),
                ));
            }
            receipt_input["effect_fingerprint"] = Value::String(fingerprint);
        }
        let hash = command_request_hash("apply_order_change", actor_id, &receipt_input)?;

        match admit_command(
            &self.db,
            tenant_id,
            actor_id,
            key,
            "apply_order_change",
            hash.as_str(),
        )
        .await?
        {
            CommandReceiptAdmission::Replay(receipt) => {
                replay_command(receipt, "apply_order_change", hash.as_str(), "order_change")
            }
            CommandReceiptAdmission::New(receipt) => {
                let result = self
                    .transition_order_change(
                        &receipt.transaction,
                        tenant_id,
                        change_id,
                        ORDER_CHANGE_STATUS_PENDING,
                        ORDER_CHANGE_STATUS_APPLIED,
                        metadata,
                        |active, now| {
                            active.applied_at = Set(Some(now.into()));
                        },
                    )
                    .await;

                match result {
                    Ok(response) => complete_command(receipt, "order_change", &response).await,
                    Err(error) => rollback_command(receipt, error).await,
                }
            }
        }
    }

    pub async fn cancel_order_change(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        change_id: Uuid,
        idempotency_key: impl Into<String>,
        input: CancelOrderChangeInput,
    ) -> OrderResult<OrderChangeResponse> {
        if tenant_id.is_nil() || actor_id.is_nil() || change_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id, actor_id, and change_id must be valid non-nil UUIDs".to_string(),
            ));
        }

        input
            .validate()
            .map_err(|error| OrderError::Validation(error.to_string()))?;
        let reason = trim_optional_text(input.reason);
        let mut metadata = normalize_json_object(input.metadata, "metadata")?;
        if let Some(reason) = reason.clone()
            && let Value::Object(ref mut object) = metadata
        {
            object.insert("cancellation_reason".to_string(), Value::String(reason));
        }
        let key = normalize_idempotency_key(idempotency_key)?;
        let hash = command_request_hash(
            "cancel_order_change",
            actor_id,
            &serde_json::json!({
                "change_id": change_id,
                "reason": reason,
                "metadata": metadata,
            }),
        )?;

        match admit_command(
            &self.db,
            tenant_id,
            actor_id,
            key,
            "cancel_order_change",
            hash.as_str(),
        )
        .await?
        {
            CommandReceiptAdmission::Replay(receipt) => replay_command(
                receipt,
                "cancel_order_change",
                hash.as_str(),
                "order_change",
            ),
            CommandReceiptAdmission::New(receipt) => {
                let result = self
                    .transition_order_change(
                        &receipt.transaction,
                        tenant_id,
                        change_id,
                        ORDER_CHANGE_STATUS_PENDING,
                        ORDER_CHANGE_STATUS_CANCELLED,
                        metadata,
                        |active, now| {
                            active.cancelled_at = Set(Some(now.into()));
                        },
                    )
                    .await;

                match result {
                    Ok(response) => complete_command(receipt, "order_change", &response).await,
                    Err(error) => rollback_command(receipt, error).await,
                }
            }
        }
    }

    async fn load_order_change_model(
        &self,
        tenant_id: Uuid,
        change_id: Uuid,
    ) -> OrderResult<entities::order_change::Model> {
        entities::order_change::Entity::find_by_id(change_id)
            .filter(entities::order_change::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or(OrderError::OrderChangeNotFound(change_id))
    }

    async fn transition_order_change<F>(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        change_id: Uuid,
        expected_from: &str,
        next_status: &str,
        metadata_patch: Value,
        mutate: F,
    ) -> OrderResult<OrderChangeResponse>
    where
        F: FnOnce(&mut entities::order_change::ActiveModel, chrono::DateTime<Utc>),
    {
        let existing = find_order_change_for_update_in_tx(txn, tenant_id, change_id).await?;
        if existing.status != expected_from {
            return Err(OrderError::InvalidTransition {
                from: existing.status,
                to: next_status.to_string(),
            });
        }

        let mut active: entities::order_change::ActiveModel = existing.into();
        let now = Utc::now();
        active.status = Set(next_status.to_string());
        active.metadata = Set(merge_metadata_patch(
            active.metadata.clone().take(),
            metadata_patch,
        ));
        active.updated_at = Set(now.into());
        mutate(&mut active, now);
        let updated = active.update(txn).await?;
        Ok(map_order_change_response(updated))
    }
}

impl OrderService {
    #[instrument(skip(self, input, idempotency_key), fields(tenant_id = %tenant_id, order_id = %order_id, actor_id = %actor_id))]
    pub async fn create_return(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        idempotency_key: impl Into<String>,
        input: CreateOrderReturnInput,
    ) -> OrderResult<OrderReturnResponse> {
        if tenant_id.is_nil() || actor_id.is_nil() || order_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id, actor_id, and order_id must be valid non-nil UUIDs".to_string(),
            ));
        }

        input
            .validate()
            .map_err(|error| OrderError::Validation(error.to_string()))?;

        let key = normalize_idempotency_key(idempotency_key)?;
        let hash = command_request_hash(
            "create_return",
            actor_id,
            &serde_json::json!({"order_id": order_id, "input": input}),
        )?;

        match admit_command(
            &self.db,
            tenant_id,
            actor_id,
            key,
            "create_return",
            hash.as_str(),
        )
        .await?
        {
            CommandReceiptAdmission::Replay(receipt) => {
                replay_command(receipt, "create_return", hash.as_str(), "order_return")
            }
            CommandReceiptAdmission::New(receipt) => {
                let result = self
                    .create_return_in_transaction(&receipt.transaction, tenant_id, order_id, input)
                    .await;
                match result {
                    Ok(response) => complete_command(receipt, "order_return", &response).await,
                    Err(error) => rollback_command(receipt, error).await,
                }
            }
        }
    }

    async fn create_return_in_transaction(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        order_id: Uuid,
        input: CreateOrderReturnInput,
    ) -> OrderResult<OrderReturnResponse> {
        let existing_order = find_order_for_update_in_tx(txn, tenant_id, order_id).await?;
        ensure_order_accepts_post_order_work(&existing_order, "create_return")?;

        let order_items = entities::order_line_item::Entity::find()
            .filter(entities::order_line_item::Column::OrderId.eq(order_id))
            .all(txn)
            .await?;
        let order_items_by_id: HashMap<Uuid, entities::order_line_item::Model> = order_items
            .into_iter()
            .map(|item| (item.id, item))
            .collect();
        let requested_line_item_ids: Vec<Uuid> =
            input.items.iter().map(|item| item.line_item_id).collect();
        let existing_return_quantities = if requested_line_item_ids.is_empty() {
            HashMap::new()
        } else {
            let active_return_ids: Vec<Uuid> = entities::order_return::Entity::find()
                .filter(entities::order_return::Column::TenantId.eq(tenant_id))
                .filter(entities::order_return::Column::OrderId.eq(order_id))
                .filter(entities::order_return::Column::Status.ne(RETURN_STATUS_CANCELLED))
                .all(txn)
                .await?
                .into_iter()
                .map(|row| row.id)
                .collect();
            let mut quantities = HashMap::<Uuid, i32>::new();
            if !active_return_ids.is_empty() {
                for existing_item in entities::order_return_item::Entity::find()
                    .filter(entities::order_return_item::Column::TenantId.eq(tenant_id))
                    .filter(entities::order_return_item::Column::ReturnId.is_in(active_return_ids))
                    .filter(
                        entities::order_return_item::Column::LineItemId
                            .is_in(requested_line_item_ids),
                    )
                    .all(txn)
                    .await?
                {
                    *quantities.entry(existing_item.line_item_id).or_default() +=
                        existing_item.quantity;
                }
            }
            quantities
        };

        let mut seen_line_item_ids = HashSet::new();
        for item in &input.items {
            if item.line_item_id.is_nil() {
                return Err(OrderError::Validation(
                    "return line_item_id cannot be a nil UUID".to_string(),
                ));
            }
            let Some(order_item) = order_items_by_id.get(&item.line_item_id) else {
                return Err(OrderError::Validation(format!(
                    "return line item {} does not belong to order {}",
                    item.line_item_id, order_id
                )));
            };
            if !seen_line_item_ids.insert(item.line_item_id) {
                return Err(OrderError::Validation(format!(
                    "duplicate return line item {}",
                    item.line_item_id
                )));
            }
            let existing_quantity = existing_return_quantities
                .get(&item.line_item_id)
                .copied()
                .unwrap_or_default();
            let requested_total = existing_quantity + item.quantity;
            if requested_total > order_item.quantity {
                return Err(OrderError::Validation(format!(
                    "return quantity {} exceeds remaining ordered quantity {} for line item {}",
                    item.quantity,
                    order_item.quantity - existing_quantity,
                    item.line_item_id
                )));
            }
        }

        let now = Utc::now();
        let return_id = generate_id();
        let created = entities::order_return::ActiveModel {
            id: Set(return_id),
            tenant_id: Set(tenant_id),
            order_id: Set(order_id),
            reason: Set(trim_optional_text(input.reason)),
            note: Set(trim_optional_text(input.note)),
            status: Set(RETURN_STATUS_PENDING.to_string()),
            resolution_type: Set(None),
            refund_id: Set(None),
            order_change_id: Set(None),
            metadata: Set(input.metadata),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
            completed_at: Set(None),
            cancelled_at: Set(None),
        }
        .insert(txn)
        .await?;

        let mut created_items = Vec::with_capacity(input.items.len());
        for item in input.items {
            let created_item = entities::order_return_item::ActiveModel {
                id: Set(generate_id()),
                tenant_id: Set(tenant_id),
                return_id: Set(return_id),
                order_id: Set(order_id),
                line_item_id: Set(item.line_item_id),
                quantity: Set(item.quantity),
                reason: Set(trim_optional_text(item.reason)),
                note: Set(trim_optional_text(item.note)),
                metadata: Set(item.metadata),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }
            .insert(txn)
            .await?;
            created_items.push(created_item);
        }

        Ok(map_order_return_response(created, created_items))
    }

    pub async fn get_return(
        &self,
        tenant_id: Uuid,
        return_id: Uuid,
    ) -> OrderResult<OrderReturnResponse> {
        if tenant_id.is_nil() || return_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id and return_id must be valid non-nil UUIDs".to_string(),
            ));
        }
        let row = self.load_return_model(tenant_id, return_id).await?;
        let items = self.load_return_items(tenant_id, return_id).await?;
        Ok(map_order_return_response(row, items))
    }

    pub async fn complete_return(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        return_id: Uuid,
        idempotency_key: impl Into<String>,
        input: CompleteOrderReturnInput,
    ) -> OrderResult<OrderReturnResponse> {
        if tenant_id.is_nil() || actor_id.is_nil() || return_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id, actor_id, and return_id must be valid non-nil UUIDs".to_string(),
            ));
        }

        input
            .validate()
            .map_err(|error| OrderError::Validation(error.to_string()))?;
        let resolution_type = normalize_return_resolution_type(input.resolution_type)?;
        validate_return_resolution_links(
            resolution_type.as_deref(),
            input.refund_id,
            input.order_change_id,
        )?;
        let metadata = input.metadata.clone();
        let key = normalize_idempotency_key(idempotency_key)?;
        let hash = command_request_hash(
            "complete_return",
            actor_id,
            &serde_json::json!({
                "return_id": return_id,
                "resolution_type": resolution_type,
                "refund_id": input.refund_id,
                "order_change_id": input.order_change_id,
                "metadata": metadata,
            }),
        )?;

        match admit_command(
            &self.db,
            tenant_id,
            actor_id,
            key,
            "complete_return",
            hash.as_str(),
        )
        .await?
        {
            CommandReceiptAdmission::Replay(receipt) => {
                replay_command(receipt, "complete_return", hash.as_str(), "order_return")
            }
            CommandReceiptAdmission::New(receipt) => {
                let result = self
                    .transition_return(
                        &receipt.transaction,
                        tenant_id,
                        return_id,
                        RETURN_STATUS_PENDING,
                        RETURN_STATUS_COMPLETED,
                        metadata,
                        |active, now| {
                            active.completed_at = Set(Some(now.into()));
                            active.resolution_type = Set(resolution_type.clone());
                            active.refund_id = Set(input.refund_id);
                            active.order_change_id = Set(input.order_change_id);
                        },
                    )
                    .await;

                match result {
                    Ok(response) => complete_command(receipt, "order_return", &response).await,
                    Err(error) => rollback_command(receipt, error).await,
                }
            }
        }
    }

    pub async fn cancel_return(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        return_id: Uuid,
        idempotency_key: impl Into<String>,
        input: CancelOrderReturnInput,
    ) -> OrderResult<OrderReturnResponse> {
        if tenant_id.is_nil() || actor_id.is_nil() || return_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id, actor_id, and return_id must be valid non-nil UUIDs".to_string(),
            ));
        }

        input
            .validate()
            .map_err(|error| OrderError::Validation(error.to_string()))?;
        let reason = trim_optional_text(input.reason);
        let metadata = input.metadata.clone();
        let key = normalize_idempotency_key(idempotency_key)?;
        let hash = command_request_hash(
            "cancel_return",
            actor_id,
            &serde_json::json!({
                "return_id": return_id,
                "reason": reason,
                "metadata": metadata,
            }),
        )?;

        match admit_command(
            &self.db,
            tenant_id,
            actor_id,
            key,
            "cancel_return",
            hash.as_str(),
        )
        .await?
        {
            CommandReceiptAdmission::Replay(receipt) => {
                replay_command(receipt, "cancel_return", hash.as_str(), "order_return")
            }
            CommandReceiptAdmission::New(receipt) => {
                let result = self
                    .transition_return(
                        &receipt.transaction,
                        tenant_id,
                        return_id,
                        RETURN_STATUS_PENDING,
                        RETURN_STATUS_CANCELLED,
                        metadata,
                        move |active, now| {
                            active.cancelled_at = Set(Some(now.into()));
                            if reason.is_some() {
                                active.reason = Set(reason.clone());
                            }
                        },
                    )
                    .await;

                match result {
                    Ok(response) => complete_command(receipt, "order_return", &response).await,
                    Err(error) => rollback_command(receipt, error).await,
                }
            }
        }
    }

    pub async fn list_returns(
        &self,
        tenant_id: Uuid,
        input: ListOrderReturnsInput,
    ) -> OrderResult<(Vec<OrderReturnResponse>, u64)> {
        if tenant_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id must be a valid non-nil UUID".to_string(),
            ));
        }
        if matches!(input.order_id, Some(id) if id.is_nil()) {
            return Err(OrderError::Validation(
                "order_id cannot be a nil UUID".to_string(),
            ));
        }

        let page = input.page.max(1);
        let per_page = input.per_page.clamp(1, 100);
        let mut query = entities::order_return::Entity::find()
            .filter(entities::order_return::Column::TenantId.eq(tenant_id))
            .order_by_desc(entities::order_return::Column::CreatedAt);
        if let Some(order_id) = input.order_id {
            query = query.filter(entities::order_return::Column::OrderId.eq(order_id));
        }
        if let Some(status) = input.status {
            let normalized_status = status.trim().to_ascii_lowercase();
            if !normalized_status.is_empty() {
                query = query.filter(entities::order_return::Column::Status.eq(normalized_status));
            }
        }
        let paginator = query.paginate(&self.db, per_page);
        let total = paginator.num_items().await?;
        let rows = paginator.fetch_page(page.saturating_sub(1)).await?;
        let return_ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
        let mut items_by_return_id: HashMap<Uuid, Vec<entities::order_return_item::Model>> =
            HashMap::new();
        if !return_ids.is_empty() {
            for item in entities::order_return_item::Entity::find()
                .filter(entities::order_return_item::Column::TenantId.eq(tenant_id))
                .filter(entities::order_return_item::Column::ReturnId.is_in(return_ids))
                .order_by_asc(entities::order_return_item::Column::CreatedAt)
                .all(&self.db)
                .await?
            {
                items_by_return_id
                    .entry(item.return_id)
                    .or_default()
                    .push(item);
            }
        }
        Ok((
            rows.into_iter()
                .map(|row| {
                    let items = items_by_return_id.remove(&row.id).unwrap_or_default();
                    map_order_return_response(row, items)
                })
                .collect(),
            total,
        ))
    }

    async fn load_return_model(
        &self,
        tenant_id: Uuid,
        return_id: Uuid,
    ) -> OrderResult<entities::order_return::Model> {
        entities::order_return::Entity::find_by_id(return_id)
            .filter(entities::order_return::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or(OrderError::OrderReturnNotFound(return_id))
    }

    async fn load_return_items(
        &self,
        tenant_id: Uuid,
        return_id: Uuid,
    ) -> OrderResult<Vec<entities::order_return_item::Model>> {
        Ok(entities::order_return_item::Entity::find()
            .filter(entities::order_return_item::Column::TenantId.eq(tenant_id))
            .filter(entities::order_return_item::Column::ReturnId.eq(return_id))
            .order_by_asc(entities::order_return_item::Column::CreatedAt)
            .all(&self.db)
            .await?)
    }

    async fn transition_return<F>(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        return_id: Uuid,
        expected_from: &str,
        next_status: &str,
        metadata_patch: Value,
        mutate: F,
    ) -> OrderResult<OrderReturnResponse>
    where
        F: FnOnce(&mut entities::order_return::ActiveModel, chrono::DateTime<Utc>),
    {
        let existing = find_order_return_for_update_in_tx(txn, tenant_id, return_id).await?;
        if existing.status != expected_from {
            return Err(OrderError::InvalidTransition {
                from: existing.status,
                to: next_status.to_string(),
            });
        }

        let mut active: entities::order_return::ActiveModel = existing.into();
        let now = Utc::now();
        active.status = Set(next_status.to_string());
        active.metadata = Set(merge_metadata_patch(
            active.metadata.clone().take(),
            metadata_patch,
        ));
        active.updated_at = Set(now.into());
        mutate(&mut active, now);
        let updated = active.update(txn).await?;
        let items = entities::order_return_item::Entity::find()
            .filter(entities::order_return_item::Column::TenantId.eq(tenant_id))
            .filter(entities::order_return_item::Column::ReturnId.eq(return_id))
            .order_by_asc(entities::order_return_item::Column::CreatedAt)
            .all(txn)
            .await?;
        Ok(map_order_return_response(updated, items))
    }

    /// Returns the subset of `order_ids` owned by `tenant_id` whose current status is `paid`
    /// using an existing database connection.
    pub(crate) async fn filter_paid_order_ids_with_db(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        order_ids: &[Uuid],
    ) -> OrderResult<HashSet<Uuid>> {
        if tenant_id.is_nil() {
            return Err(OrderError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if order_ids.is_empty() {
            return Ok(HashSet::new());
        }
        let rows = entities::order::Entity::find()
            .select_only()
            .column(entities::order::Column::Id)
            .filter(entities::order::Column::TenantId.eq(tenant_id))
            .filter(entities::order::Column::Id.is_in(order_ids.iter().copied()))
            .filter(entities::order::Column::Status.eq(STATUS_PAID))
            .into_tuple::<Uuid>()
            .all(db)
            .await?;
        Ok(rows.into_iter().collect())
    }
}
