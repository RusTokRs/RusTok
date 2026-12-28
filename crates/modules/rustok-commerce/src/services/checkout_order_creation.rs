use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, PortError};
use rustok_core::events::TransactionalEventBus;
use rustok_inventory_ports::InventoryReservationIdentityPort;
use rustok_order_ports::{
    CheckoutOrderIdentityPort, CheckoutOrderIdentitySnapshot, CheckoutOrderLifecycleBinding,
    CheckoutOrderLifecyclePort, CheckoutOrderProjectionReadPort, CreateOrderInput,
    CreatePendingCheckoutOrderRequest, OrderResponse, OrderStatusKind,
    ReadCheckoutOrderIdentityByOperationRequest, ReadCheckoutOrderProjectionRequest,
    checkout_order_request_hash, validate_checkout_order_creation_response,
    validate_checkout_order_economics_response, validate_checkout_order_projection_response,
};
use serde_json::Value;
use std::{collections::HashSet, sync::Arc, time::Duration};
use thiserror::Error;
use uuid::Uuid;

use super::checkout_order_owner_failure::CheckoutOrderBoundaryFailure;
use super::{
    CheckoutInventoryOrderAdoptionError, CheckoutInventoryOrderAdoptionService,
    CheckoutOperationError, CheckoutOperationJournal, CheckoutOperationStage,
    CheckoutOperationStatus,
};

const ORDER_IDENTITY_PORT_DEADLINE_SECONDS: u64 = 3;

#[derive(Debug, Error)]
pub enum CheckoutOrderCreationError {
    /// Bounded projection of an Order owner failure. The owner code and
    /// retryability are preserved; the owner message never crosses the boundary.
    #[error(
        "checkout order creation owner boundary failed with `{code}` (retryable={retryable}): {message}"
    )]
    OrderBoundary {
        code: String,
        message: String,
        retryable: bool,
    },
    #[error(transparent)]
    Operation(#[from] CheckoutOperationError),
    #[error(transparent)]
    Adoption(#[from] CheckoutInventoryOrderAdoptionError),
    #[error(
        "checkout order identity boundary failed with `{code}` (retryable={retryable}): {message}"
    )]
    IdentityBoundary {
        code: String,
        message: String,
        retryable: bool,
    },
    #[error("checkout channel admission failed with `{code}` (retryable={retryable})")]
    ChannelBoundary { code: String, retryable: bool },
    #[error("checkout order creation conflict: {0}")]
    Conflict(String),
}

pub type CheckoutOrderCreationResult<T> = Result<T, CheckoutOrderCreationError>;

impl CheckoutOrderCreationError {
    /// The bounded code and retryability carried by a sanitized owner failure.
    pub fn bounded_failure(&self) -> Option<(&str, bool)> {
        match self {
            Self::OrderBoundary {
                code, retryable, ..
            }
            | Self::ChannelBoundary { code, retryable } => Some((code.as_str(), *retryable)),
            Self::Adoption(error) => error.bounded_failure(),
            _ => None,
        }
    }

    fn owner_failure(
        owner_operation: &'static str,
        context: &PortContext,
        error: PortError,
    ) -> Self {
        let failure = CheckoutOrderBoundaryFailure::from_port_error(error);
        failure.observe_port_error(context, owner_operation, "create_pending_order");
        Self::OrderBoundary {
            code: failure.code,
            message: failure.message.to_string(),
            retryable: failure.retryable,
        }
    }
}

pub struct CheckoutOrderCreationExecutor {
    stored_channel_admission: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    order_commands: Arc<dyn CheckoutOrderLifecyclePort>,
    order_projection: Arc<dyn CheckoutOrderProjectionReadPort>,
    order_identity_port: Arc<dyn CheckoutOrderIdentityPort>,
    operation_journal: CheckoutOperationJournal,
    adoption_service: CheckoutInventoryOrderAdoptionService,
    port_deadline: Duration,
}

impl CheckoutOrderCreationExecutor {
    pub fn new(
        db: sea_orm::DatabaseConnection,
        event_bus: TransactionalEventBus,
        inventory_port: Arc<dyn InventoryReservationIdentityPort>,
        lifecycle: CheckoutOrderLifecycleBinding,
        order_projection: Arc<dyn CheckoutOrderProjectionReadPort>,
    ) -> Self {
        Self {
            stored_channel_admission: None,
            order_commands: lifecycle.commands(),
            order_projection,
            order_identity_port: lifecycle.identity(),
            operation_journal: CheckoutOperationJournal::new(db.clone(), event_bus.clone()),
            adoption_service: CheckoutInventoryOrderAdoptionService::new(
                db,
                event_bus,
                inventory_port,
            )
            .with_order_identity_read_port(lifecycle.identity()),
            port_deadline: Duration::from_secs(ORDER_IDENTITY_PORT_DEADLINE_SECONDS),
        }
    }

    pub fn with_stored_channel_admission(
        mut self,
        owner: Option<Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>>,
    ) -> Self {
        self.stored_channel_admission = owner;
        self
    }

    /// Creates one pending order for a durable checkout operation, binds it to
    /// typed order-owner checkout identity, adopts already reserved inventory
    /// rows into its order lines, and checkpoints `order_created`.
    ///
    /// Order identity is an owner-defined typed relation. Commerce never queries Order tables;
    /// it consumes operational Cart-line provenance from the frozen input and owner response.
    /// These persisted lineage labels are not a separate business model or disposable history.
    #[allow(clippy::too_many_arguments)]
    #[tracing::instrument(
        skip(self, lease_owner, input),
        fields(
            tenant_id = %tenant_id,
            actor_id = %actor_id,
            operation_id = %operation_id,
            customer_id = ?input.customer_id,
        ),
        err
    )]
    pub async fn create_pending_and_adopt(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        lease_owner: impl Into<String>,
        mut input: CreateOrderInput,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> CheckoutOrderCreationResult<OrderResponse> {
        let lease_owner = lease_owner.into();
        let operation = self
            .operation_journal
            .renew_lease(
                tenant_id,
                operation_id,
                lease_owner.as_str(),
                super::DEFAULT_CHECKOUT_LEASE_SECONDS,
            )
            .await?;
        if operation.status != CheckoutOperationStatus::Executing.as_str() {
            return Err(CheckoutOrderCreationError::Conflict(format!(
                "checkout operation {} must be executing, not `{}`",
                operation.id, operation.status
            )));
        }
        if !matches!(
            operation.stage.as_str(),
            stage if stage == CheckoutOperationStage::InventoryReserved.as_str()
                || stage == CheckoutOperationStage::OrderCreated.as_str()
        ) {
            return Err(CheckoutOrderCreationError::Conflict(format!(
                "checkout operation {} cannot create an order from stage `{}`",
                operation.id, operation.stage
            )));
        }
        let snapshot_hash = operation.snapshot_hash.as_deref().ok_or_else(|| {
            CheckoutOrderCreationError::Conflict(format!(
                "checkout operation {} has no immutable cart snapshot hash",
                operation.id
            ))
        })?;

        let saved_inventory_channel = channel_slug.clone();
        attach_checkout_identity(&mut input.metadata, operation_id, snapshot_hash)?;
        validate_line_item_provenance(&input)?;
        let request_hash = checkout_order_request_hash(&input, channel_id, channel_slug.as_deref())
            .map_err(|_| {
                CheckoutOrderCreationError::Conflict(
                    "checkout order creation request could not be encoded".into(),
                )
            })?;
        attach_order_request_hash(&mut input.metadata, request_hash.as_str())?;

        let request = CreatePendingCheckoutOrderRequest {
            checkout_operation_id: operation_id,
            cart_id: operation.cart_id,
            snapshot_hash: snapshot_hash.to_string(),
            request_hash: request_hash.clone(),
            channel_id,
            channel_slug: channel_slug.clone(),
            input,
        };

        let identity = self
            .order_identity_port
            .read_by_operation(
                identity_context(
                    tenant_id,
                    actor_id,
                    operation_id,
                    self.port_deadline,
                    "read",
                    false,
                ),
                ReadCheckoutOrderIdentityByOperationRequest {
                    checkout_operation_id: operation_id,
                },
            )
            .await
            .map_err(identity_boundary_error)?;

        let (order, identity) = match identity {
            Some(identity) => {
                validate_identity(
                    &identity,
                    tenant_id,
                    operation_id,
                    operation.cart_id,
                    None,
                    snapshot_hash,
                    request_hash.as_str(),
                )?;
                let order = self
                    .read_bound_order(
                        tenant_id,
                        actor_id,
                        operation_id,
                        operation.cart_id,
                        identity.order_id,
                        locale,
                        fallback_locale,
                    )
                    .await?;
                (order, identity)
            }
            None => {
                let operation = self
                    .operation_journal
                    .renew_lease(
                        tenant_id,
                        operation_id,
                        lease_owner.as_str(),
                        super::DEFAULT_CHECKOUT_LEASE_SECONDS,
                    )
                    .await?;
                // Only admission of a new order depends on current Channel state.
                // Recovery of an already committed order above must remain possible
                // after a Channel is disabled or deleted.
                let channel_context = identity_context(
                    tenant_id,
                    actor_id,
                    operation_id,
                    self.port_deadline,
                    "channel-admission",
                    false,
                );
                crate::storefront_channel::resolve_saved_checkout_channel_with_port(
                    self.stored_channel_admission.as_deref(),
                    &channel_context,
                    channel_id,
                    channel_slug.as_deref(),
                )
                .await
                .map_err(|error| CheckoutOrderCreationError::ChannelBoundary {
                    code: error.code,
                    retryable: error.retryable,
                })?;
                let mut create_context = identity_context(
                    tenant_id,
                    actor_id,
                    operation_id,
                    self.port_deadline,
                    "create",
                    true,
                );
                create_context.channel = channel_slug.clone();
                let create_result = self
                    .order_commands
                    .create_pending_checkout_order(create_context.clone(), request.clone())
                    .await;
                match create_result {
                    Ok(created) => {
                        validate_checkout_order_creation_response(tenant_id, &request, &created)
                            .map_err(|error| {
                                CheckoutOrderCreationError::owner_failure(
                                    "validate_create_checkout_order",
                                    &create_context,
                                    error,
                                )
                            })?;
                        (created.order, created.identity)
                    }
                    Err(create_error) => {
                        let Some(identity) = self
                            .order_identity_port
                            .read_by_operation(
                                identity_context(
                                    tenant_id,
                                    actor_id,
                                    operation_id,
                                    self.port_deadline,
                                    "read-after-create-conflict",
                                    false,
                                ),
                                ReadCheckoutOrderIdentityByOperationRequest {
                                    checkout_operation_id: operation_id,
                                },
                            )
                            .await
                            .map_err(identity_boundary_error)?
                        else {
                            return Err(CheckoutOrderCreationError::owner_failure(
                                "create_checkout_order",
                                &create_context,
                                create_error,
                            ));
                        };
                        validate_identity(
                            &identity,
                            tenant_id,
                            operation_id,
                            operation.cart_id,
                            None,
                            snapshot_hash,
                            request_hash.as_str(),
                        )?;
                        let order = self
                            .read_bound_order(
                                tenant_id,
                                actor_id,
                                operation_id,
                                operation.cart_id,
                                identity.order_id,
                                locale,
                                fallback_locale,
                            )
                            .await?;
                        (order, identity)
                    }
                }
            }
        };

        validate_identity(
            &identity,
            tenant_id,
            operation_id,
            operation.cart_id,
            Some(order.id),
            snapshot_hash,
            request_hash.as_str(),
        )?;
        // INVARIANT: cross-module order contract validation ensures foreign order response matches checkout tenant.
        if order.tenant_id != tenant_id
            || order.channel_id != request.channel_id
            || order.channel_slug.as_deref() != request.channel_slug.as_deref()
            || order.customer_id != request.input.customer_id
            || !order
                .currency_code
                .eq_ignore_ascii_case(request.input.currency_code.trim())
        {
            return Err(CheckoutOrderCreationError::Conflict(
                "checkout Order projection does not match the original order scope".into(),
            ));
        }
        validate_checkout_order_economics_response(&request.input, &order).map_err(|error| {
            CheckoutOrderCreationError::owner_failure(
                "validate_checkout_order_economics",
                &identity_context(
                    tenant_id,
                    actor_id,
                    operation_id,
                    self.port_deadline,
                    "validate-economics",
                    false,
                ),
                error,
            )
        })?;
        if operation.stage == CheckoutOperationStage::InventoryReserved.as_str()
            && order.status_kind() != OrderStatusKind::Pending
        {
            return Err(CheckoutOrderCreationError::Conflict(
                "checkout Order advanced before inventory adoption was checkpointed".into(),
            ));
        }

        let mut inventory_context = PortContext::new(
            tenant_id.to_string(),
            if actor_id.is_nil() {
                PortActor::system()
            } else {
                PortActor::user(actor_id.to_string())
            },
            locale,
            format!("checkout:{operation_id}:inventory-adopt"),
        )
        .with_causation_id(operation_id.to_string())
        .with_deadline(self.port_deadline)
        .with_idempotency_key(format!("checkout:{operation_id}:inventory-adopt"));
        inventory_context.channel = saved_inventory_channel;
        self.adoption_service
            .adopt_and_checkpoint(inventory_context, operation_id, lease_owner, &order)
            .await?;
        Ok(order)
    }
    async fn read_bound_order(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        cart_id: Uuid,
        order_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> CheckoutOrderCreationResult<OrderResponse> {
        let context = identity_context(
            tenant_id,
            actor_id,
            operation_id,
            self.port_deadline,
            "read-projection",
            false,
        );
        let request = ReadCheckoutOrderProjectionRequest {
            checkout_operation_id: operation_id,
            expected_order_id: order_id,
            expected_cart_id: cart_id,
            locale: Some(locale.into()),
            fallback_locale: fallback_locale.map(str::to_owned),
        };
        let order = self
            .order_projection
            .read_checkout_order(context.clone(), request.clone())
            .await
            .map_err(|error| {
                CheckoutOrderCreationError::owner_failure("read_checkout_order", &context, error)
            })?;
        validate_checkout_order_projection_response(tenant_id, &request, &order).map_err(
            |error| {
                CheckoutOrderCreationError::owner_failure(
                    "validate_checkout_order",
                    &context,
                    error,
                )
            },
        )?;
        Ok(order)
    }
}

fn attach_checkout_identity(
    metadata: &mut Value,
    operation_id: Uuid,
    snapshot_hash: &str,
) -> CheckoutOrderCreationResult<()> {
    let root = metadata.as_object_mut().ok_or_else(|| {
        CheckoutOrderCreationError::Conflict("order metadata must be a JSON object".to_string())
    })?;
    let checkout = root
        .entry("checkout".to_string())
        .or_insert_with(|| Value::Object(Default::default()))
        .as_object_mut()
        .ok_or_else(|| {
            CheckoutOrderCreationError::Conflict(
                "order metadata.checkout must be a JSON object".to_string(),
            )
        })?;
    checkout.insert(
        "operation_id".to_string(),
        Value::String(operation_id.to_string()),
    );
    checkout.insert(
        "snapshot_hash".to_string(),
        Value::String(snapshot_hash.to_string()),
    );
    Ok(())
}

fn attach_order_request_hash(
    metadata: &mut Value,
    request_hash: &str,
) -> CheckoutOrderCreationResult<()> {
    let checkout = metadata
        .get_mut("checkout")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            CheckoutOrderCreationError::Conflict(
                "order metadata.checkout must be a JSON object".to_string(),
            )
        })?;
    checkout.insert(
        "order_request_hash".to_string(),
        Value::String(request_hash.to_string()),
    );
    Ok(())
}

fn validate_line_item_provenance(input: &CreateOrderInput) -> CheckoutOrderCreationResult<()> {
    let mut seen = HashSet::new();
    for (index, line) in input.line_items.iter().enumerate() {
        if line.variant_id.is_none() {
            continue;
        }
        let cart_line_item_id = line
            .metadata
            .get("checkout")
            .and_then(|checkout| checkout.get("cart_line_item_id"))
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| {
                CheckoutOrderCreationError::Conflict(format!(
                    "variant-backed order line input {index} has no valid cart-line provenance"
                ))
            })?;
        if !seen.insert(cart_line_item_id) {
            return Err(CheckoutOrderCreationError::Conflict(format!(
                "multiple order line inputs reference cart line {cart_line_item_id}"
            )));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_identity(
    identity: &CheckoutOrderIdentitySnapshot,
    tenant_id: Uuid,
    operation_id: Uuid,
    cart_id: Uuid,
    order_id: Option<Uuid>,
    snapshot_hash: &str,
    request_hash: &str,
) -> CheckoutOrderCreationResult<()> {
    // INVARIANT: database query filtered by tenant_id precedes in-memory order identity validation.
    if identity.tenant_id != tenant_id
        || identity.checkout_operation_id != operation_id
        || identity.source_cart_id != Some(cart_id)
        || identity.order_id.is_nil()
        || order_id.is_some() && Some(identity.order_id) != order_id
        || identity.snapshot_hash.as_deref() != Some(snapshot_hash)
        || identity.request_hash.as_deref() != Some(request_hash)
    {
        return Err(CheckoutOrderCreationError::Conflict(format!(
            "checkout operation {operation_id} is bound to different typed order identity evidence"
        )));
    }
    Ok(())
}

fn identity_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    operation_id: Uuid,
    deadline: Duration,
    action: &str,
    write: bool,
) -> PortContext {
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        PLATFORM_FALLBACK_LOCALE,
        format!("checkout:{operation_id}:order-identity:{action}"),
    )
    .with_causation_id(operation_id.to_string())
    .with_deadline(deadline);
    if write {
        context.with_idempotency_key(format!("checkout:{operation_id}:order-identity:{action}"))
    } else {
        context
    }
}

fn identity_boundary_error(error: PortError) -> CheckoutOrderCreationError {
    let failure = CheckoutOrderBoundaryFailure::from_port_error(error);
    CheckoutOrderCreationError::IdentityBoundary {
        code: failure.code,
        message: failure.message.into(),
        retryable: failure.retryable,
    }
}
