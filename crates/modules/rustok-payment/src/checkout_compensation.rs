use async_trait::async_trait;
use rust_decimal::Decimal;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::dto::CancelPaymentInput;
use crate::providers::{
    MANUAL_PAYMENT_PROVIDER_ID, PaymentProviderOperationRequest, PaymentProviderOperationResult,
    PaymentProviderRegistry,
};
use crate::{
    BeginProviderOperation, PROVIDER_OPERATION_COMMITTED, PROVIDER_OPERATION_ERROR,
    PROVIDER_OPERATION_EXECUTING, PROVIDER_OPERATION_PENDING,
    PROVIDER_OPERATION_RECONCILIATION_REQUIRED, PROVIDER_OPERATION_SUCCEEDED, PaymentError,
    PaymentProviderOperationJournal, PaymentService,
};
use crate::{
    PaymentCollectionResponse, PaymentCollectionStatusKind, PaymentCollectionStatusSnapshot,
};

use crate::services::checkout_operation_id_from_metadata;
use crate::services::payment::{
    CheckoutCollectionLookup, merge_collection_metadata, validate_payment_metadata,
};

const PAYMENT_OWNER: &str = "rustok_payment";
const COMPENSATE_CHECKOUT_PAYMENT_OPERATION: &str = "compensate_checkout_payment";
const PAYMENT_COMPENSATION_BOUNDARY: &str = "checkout_payment_compensation_port";

struct CheckoutPaymentCompensationOwnerContextFacts {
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

#[derive(Clone, Copy, Debug)]
struct CheckoutPaymentCompensationPaymentErrorFacts {
    error_variant: &'static str,
    text_field_count: usize,
    text_total_length: usize,
    uuid_field_count: usize,
    uuid_non_nil_count: usize,
    opaque_payload_present: bool,
}

#[derive(Clone, Copy, Debug)]
enum CheckoutPaymentCompensationOwnerFailureKind {
    ProviderRequestEncoding,
    ProviderResultEncoding,
    ProviderResultDecoding,
}

impl CheckoutPaymentCompensationOwnerFailureKind {
    fn label(self) -> &'static str {
        match self {
            Self::ProviderRequestEncoding => "provider_request_encoding",
            Self::ProviderResultEncoding => "provider_result_encoding",
            Self::ProviderResultDecoding => "provider_result_decoding",
        }
    }
}

#[async_trait]
pub trait CheckoutPaymentCompensationPort: Send + Sync {
    async fn compensate_checkout_payment(
        &self,
        context: PortContext,
        request: CheckoutPaymentCompensationRequest,
    ) -> Result<Option<PaymentCollectionStatusSnapshot>, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckoutPaymentCompensationRequest {
    pub checkout_operation_id: Uuid,
    /// The checkout cart, which scopes the lookup below when the journal has not
    /// recorded the collection binding yet.
    pub cart_id: Uuid,
    pub collection_id: Option<Uuid>,
    pub reason: Option<String>,
    pub metadata: Value,
}

pub struct InProcessCheckoutPaymentCompensationPort {
    payment_service: PaymentService,
    operation_journal: PaymentProviderOperationJournal,
    provider_registry: PaymentProviderRegistry,
}

impl InProcessCheckoutPaymentCompensationPort {
    pub fn new(db: DatabaseConnection) -> Self {
        Self::with_provider_registry(db, PaymentProviderRegistry::with_manual_provider())
    }

    pub fn with_provider_registry(
        db: DatabaseConnection,
        provider_registry: PaymentProviderRegistry,
    ) -> Self {
        Self {
            payment_service: PaymentService::new(db.clone()),
            // Cancellation claims are unwinding effects and never consult the
            // checkout admission; the missing reader is deliberate and fails
            // closed for any other effect kind.
            operation_journal: PaymentProviderOperationJournal::new(db),
            provider_registry,
        }
    }

    async fn reject_unsafe_provider_operations(
        &self,
        context: &PortContext,
        owner_operation: &'static str,
        tenant_id: Uuid,
        collection_id: Uuid,
    ) -> Result<(), PortError> {
        let operations = self
            .operation_journal
            .list_by_collection(tenant_id, collection_id)
            .await
            .map_err(|error| payment_error_to_port_error(context, owner_operation, error))?;
        for operation in operations {
            let unsafe_status = match operation.operation.as_str() {
                "cancel" => matches!(
                    operation.status.as_str(),
                    PROVIDER_OPERATION_EXECUTING | PROVIDER_OPERATION_RECONCILIATION_REQUIRED
                ),
                _ => matches!(
                    operation.status.as_str(),
                    PROVIDER_OPERATION_EXECUTING
                        | PROVIDER_OPERATION_SUCCEEDED
                        | PROVIDER_OPERATION_RECONCILIATION_REQUIRED
                ),
            };
            if unsafe_status {
                return Err(manual_reconciliation(
                    context,
                    owner_operation,
                    "payment provider operation has an unresolved external outcome",
                ));
            }
        }
        Ok(())
    }

    async fn commit_completed_cancel_if_needed(
        &self,
        context: &PortContext,
        owner_operation: &'static str,
        tenant_id: Uuid,
        collection_id: Uuid,
    ) -> Result<(), PortError> {
        let operations = self
            .operation_journal
            .list_by_collection(tenant_id, collection_id)
            .await
            .map_err(|error| payment_error_to_port_error(context, owner_operation, error))?;
        for operation in operations {
            if operation.operation == "cancel" && operation.status == PROVIDER_OPERATION_SUCCEEDED {
                self.operation_journal
                    .mark_committed(tenant_id, operation.id)
                    .await
                    .map_err(|error| {
                        log_checkout_payment_compensation_payment_error(
                            context,
                            owner_operation,
                            "commit_recovered_cancel_checkpoint",
                            "payment.checkout_compensation_commit_checkpoint_failed",
                            "payment compensation could not commit recovered cancel operation",
                            Some(operation.id),
                            &error,
                        );
                        manual_reconciliation(
                            context,
                            owner_operation,
                            "payment provider cancellation succeeded but its local checkpoint is incomplete",
                        )
                    })?;
            }
        }
        Ok(())
    }

    async fn execute_provider_cancel(
        &self,
        context: &PortContext,
        owner_operation: &'static str,
        tenant_id: Uuid,
        collection: &PaymentCollectionResponse,
        reason: Option<&str>,
        metadata: Value,
    ) -> Result<ProviderCancelOutcome, PortError> {
        let provider_id = collection
            .provider_id
            .clone()
            .unwrap_or_else(|| MANUAL_PAYMENT_PROVIDER_ID.to_string());
        // This key is intentionally identical to the pre-port
        // PaymentOrchestrationService key. Upgraded retries must adopt the
        // existing provider journal row instead of executing a second cancel.
        let idempotency_key = format!("payment_collection:{}:cancel", collection.id);
        // This request metadata is intentionally identical to the legacy
        // journaled cancel payload for the same reason.
        let mut provider_metadata = merge_metadata(
            metadata,
            serde_json::json!({
                "commerce_orchestration": {
                    "operation": "cancel_payment_collection",
                    "reason": reason,
                }
            }),
        );
        self.attach_provider_payment_id(
            context,
            owner_operation,
            tenant_id,
            collection.id,
            provider_id.as_str(),
            &mut provider_metadata,
        )
        .await?;

        let provider_request = PaymentProviderOperationRequest {
            tenant_id,
            collection_id: collection.id,
            amount: executable_payment_amount(collection),
            currency_code: collection.currency_code.clone(),
            idempotency_key: Some(idempotency_key.clone()),
            metadata: provider_metadata,
        };
        let request_payload = serde_json::to_value(&provider_request).map_err(|_| {
            log_checkout_payment_compensation_static_error(
                context,
                owner_operation,
                "encode_provider_cancel_request",
                "payment.checkout_compensation_encoding_failed",
                "payment compensation request encoding failed",
                None,
                CheckoutPaymentCompensationOwnerFailureKind::ProviderRequestEncoding,
            );
            PortError::invariant_violation(
                "payment.checkout_compensation_encoding_failed",
                "payment compensation request could not be encoded",
            )
        })?;
        let operation = self
            .operation_journal
            .begin(BeginProviderOperation {
                tenant_id,
                payment_collection_id: collection.id,
                refund_id: None,
                operation: "cancel".to_string(),
                provider_id: provider_id.clone(),
                idempotency_key,
                request_payload,
            })
            .await
            .map_err(|error| payment_error_to_port_error(context, owner_operation, error))?;

        if let Some(result) = persisted_cancel_result(context, owner_operation, &operation)? {
            return Ok(ProviderCancelOutcome {
                operation_id: operation.id,
                metadata: result.metadata,
            });
        }
        if matches!(
            operation.status.as_str(),
            PROVIDER_OPERATION_EXECUTING | PROVIDER_OPERATION_RECONCILIATION_REQUIRED
        ) {
            return Err(manual_reconciliation(
                context,
                owner_operation,
                "payment provider cancellation has an unresolved external outcome",
            ));
        }

        let claimed = self
            .operation_journal
            .claim_execution(tenant_id, operation.id)
            .await
            .map_err(|error| payment_error_to_port_error(context, owner_operation, error))?;
        if claimed.is_none() {
            let current = self
                .operation_journal
                .get(tenant_id, operation.id)
                .await
                .map_err(|error| payment_error_to_port_error(context, owner_operation, error))?;
            if let Some(result) = persisted_cancel_result(context, owner_operation, &current)? {
                return Ok(ProviderCancelOutcome {
                    operation_id: current.id,
                    metadata: result.metadata,
                });
            }
            if let Some(refusal) = crate::execution_admission_refusal_error(&current) {
                return Err(refusal);
            }
            return Err(manual_reconciliation(
                context,
                owner_operation,
                "payment provider cancellation is already executing or requires reconciliation",
            ));
        }

        let provider_result = match self
            .provider_registry
            .execute_cancel(provider_id.as_str(), provider_request)
            .await
        {
            Ok(result) => result,
            Err(error) => {
                let code = stable_payment_error_code(&error);
                let checkpoint = if error.requires_provider_reconciliation() {
                    self.operation_journal
                        .mark_reconciliation_required(tenant_id, operation.id, code)
                        .await
                } else {
                    self.operation_journal
                        .mark_provider_error(tenant_id, operation.id, code)
                        .await
                };
                if let Err(checkpoint_error) = checkpoint {
                    log_checkout_payment_compensation_payment_error(
                        context,
                        owner_operation,
                        "checkpoint_provider_cancel_failure",
                        "payment.checkout_compensation_provider_failure_checkpoint_failed",
                        "payment compensation provider failure checkpoint failed",
                        Some(operation.id),
                        &checkpoint_error,
                    );
                    return Err(manual_reconciliation(
                        context,
                        owner_operation,
                        "payment provider cancellation failed without a durable outcome checkpoint",
                    ));
                }
                return Err(payment_error_to_port_error(context, owner_operation, error));
            }
        };
        let result_payload = serde_json::to_value(&provider_result).map_err(|_| {
            log_checkout_payment_compensation_static_error(
                context,
                owner_operation,
                "encode_provider_cancel_result",
                "payment.checkout_compensation_provider_result_encoding_failed",
                "payment compensation provider result encoding failed",
                Some(operation.id),
                CheckoutPaymentCompensationOwnerFailureKind::ProviderResultEncoding,
            );
            manual_reconciliation(
                context,
                owner_operation,
                "payment provider cancellation succeeded but its result could not be persisted",
            )
        })?;
        self.operation_journal
            .mark_provider_succeeded(
                tenant_id,
                operation.id,
                provider_result.external_reference.clone(),
                result_payload,
            )
            .await
            .map_err(|error| {
                log_checkout_payment_compensation_payment_error(
                    context,
                    owner_operation,
                    "checkpoint_provider_cancel_success",
                    "payment.checkout_compensation_provider_checkpoint_failed",
                    "payment compensation provider success checkpoint failed",
                    Some(operation.id),
                    &error,
                );
                manual_reconciliation(
                    context,
                    owner_operation,
                    "payment provider cancellation succeeded but its durable checkpoint failed",
                )
            })?;
        Ok(ProviderCancelOutcome {
            operation_id: operation.id,
            metadata: provider_result.metadata,
        })
    }

    async fn attach_provider_payment_id(
        &self,
        context: &PortContext,
        owner_operation: &'static str,
        tenant_id: Uuid,
        collection_id: Uuid,
        provider_id: &str,
        metadata: &mut Value,
    ) -> Result<(), PortError> {
        if provider_id == MANUAL_PAYMENT_PROVIDER_ID {
            if let Some(object) = metadata.as_object_mut() {
                object.remove("provider_payment_id");
            }
            return Ok(());
        }
        // Always resolve the provider target from the exact collection's committed
        // authorization; request metadata may confirm, but may not select it.
        let authorize_key = format!("payment_collection:{collection_id}:authorize");
        let authorize = self
            .operation_journal
            .find_by_key(tenant_id, provider_id, authorize_key.as_str())
            .await
            .map_err(|error| payment_error_to_port_error(context, owner_operation, error))?
            .ok_or_else(|| {
                manual_reconciliation(
                    context,
                    owner_operation,
                    "payment provider cancellation has no durable authorize identity",
                )
            })?;
        if authorize.payment_collection_id != collection_id
            || authorize.operation != "authorize"
            || authorize.status != PROVIDER_OPERATION_COMMITTED
        {
            return Err(manual_reconciliation(
                context,
                owner_operation,
                "payment authorization is not durably committed",
            ));
        }
        let provider_payment_id = authorize
            .provider_reference
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(|| {
                authorize
                    .provider_result
                    .as_ref()
                    .and_then(|value| value.get("external_reference"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
            })
            .ok_or_else(|| {
                manual_reconciliation(
                    context,
                    owner_operation,
                    "payment authorization has no durable provider payment identity",
                )
            })?;
        insert_metadata_string(metadata, "provider_payment_id", provider_payment_id)
    }

    async fn cancel_local_collection(
        &self,
        context: &PortContext,
        owner_operation: &'static str,
        tenant_id: Uuid,
        collection: PaymentCollectionResponse,
        reason: Option<String>,
        metadata: Value,
    ) -> Result<PaymentCollectionResponse, PortError> {
        match self
            .payment_service
            .cancel_collection(
                tenant_id,
                collection.id,
                CancelPaymentInput { reason, metadata },
            )
            .await
        {
            Ok(cancelled) => Ok(cancelled),
            Err(PaymentError::InvalidTransition { .. }) => {
                let current = self
                    .payment_service
                    .get_collection(tenant_id, collection.id)
                    .await
                    .map_err(|error| {
                        payment_error_to_port_error(context, owner_operation, error)
                    })?;
                if current.status_kind() == PaymentCollectionStatusKind::Cancelled {
                    Ok(current)
                } else {
                    Err(PortError::conflict(
                        "payment.checkout_compensation_state_conflict",
                        "payment collection changed while compensation was being applied",
                    ))
                }
            }
            Err(error) => Err(payment_error_to_port_error(context, owner_operation, error)),
        }
    }
}

#[async_trait]
impl CheckoutPaymentCompensationPort for InProcessCheckoutPaymentCompensationPort {
    async fn compensate_checkout_payment(
        &self,
        context: PortContext,
        request: CheckoutPaymentCompensationRequest,
    ) -> Result<Option<PaymentCollectionStatusSnapshot>, PortError> {
        let owner_operation = COMPENSATE_CHECKOUT_PAYMENT_OPERATION;
        context.require_policy(PortCallPolicy::write())?;
        context.require_write_semantics()?;
        let tenant_id = parse_tenant_id(&context, owner_operation)?;
        require_operation_context(&context, owner_operation, request.checkout_operation_id)?;

        tracing::debug!(
            boundary = PAYMENT_COMPENSATION_BOUNDARY,
            operation = owner_operation,
            correlation_id = %context.correlation_id,
            checkout_operation_id = %request.checkout_operation_id,
            cart_id = %request.cart_id,
            collection_id = ?request.collection_id,
            "payment compensate_checkout_payment entered"
        );

        if request.checkout_operation_id.is_nil() {
            return Err(PortError::validation(
                "payment.checkout_operation_id_nil",
                "checkout_operation_id must not be a nil UUID",
            ));
        }
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "payment.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        if matches!(request.collection_id, Some(id) if id.is_nil()) {
            return Err(PortError::validation(
                "payment.collection_id_nil",
                "collection_id must not be a nil UUID",
            ));
        }
        // A park can land between the collection being created and `checkpoint`
        // writing the binding into the checkout journal, and then the request
        // carries no collection id while the collection is already open. The
        // collection's metadata carries the checkout link from the moment the
        // payment stage created it, so resolve it here and take the ordinary
        // compensation path instead of reporting "nothing recorded" and leaving a
        // pending collection behind. The lookup is tenant- and cart-scoped and
        // accepts every status, because a collection this checkout already
        // cancelled is exactly one of the states the path below has to confirm.
        let collection_id = match request.collection_id {
            Some(collection_id) => collection_id,
            None => {
                let resolved = self
                    .payment_service
                    .find_collection_by_cart_checkout_operation(
                        tenant_id,
                        request.cart_id,
                        request.checkout_operation_id,
                    )
                    .await
                    .map_err(|error| {
                        payment_error_to_port_error(&context, owner_operation, error)
                    })?;
                match resolved {
                    CheckoutCollectionLookup::Missing => return Ok(None),
                    CheckoutCollectionLookup::Unique(id) => id,
                    CheckoutCollectionLookup::Ambiguous => {
                        return Err(manual_reconciliation(
                            &context,
                            owner_operation,
                            "multiple payment collections match this checkout and cart",
                        ));
                    }
                }
            }
        };
        if request.checkout_operation_id.is_nil()
            || request.cart_id.is_nil()
            || collection_id.is_nil()
        {
            return Err(PortError::validation(
                "payment.checkout_compensation_identity_invalid",
                "checkout operation, checkout cart and collection identity must be non-nil UUIDs",
            ));
        }

        let collection = self
            .payment_service
            .get_collection(tenant_id, collection_id)
            .await
            .map_err(|error| payment_error_to_port_error(&context, owner_operation, error))?;
        // A journaled collection ID is only a pointer. Both the direct and recovered
        // paths must establish the same ownership before inspecting or changing a
        // provider operation (including replay of an already-cancelled collection).
        if collection.tenant_id != tenant_id
            || collection.cart_id != Some(request.cart_id)
            || checkout_operation_id_from_metadata(&collection.metadata)
                != Some(request.checkout_operation_id)
        {
            return Err(manual_reconciliation(
                &context,
                owner_operation,
                "payment collection could not be verified for this checkout and cart",
            ));
        }
        self.reject_unsafe_provider_operations(&context, owner_operation, tenant_id, collection_id)
            .await?;
        match collection.status_kind() {
            PaymentCollectionStatusKind::Cancelled => {
                self.commit_completed_cancel_if_needed(
                    &context,
                    owner_operation,
                    tenant_id,
                    collection_id,
                )
                .await?;
                return Ok(Some(PaymentCollectionStatusSnapshot::from_response(
                    &collection,
                )));
            }
            PaymentCollectionStatusKind::Captured => {
                return Err(manual_reconciliation(
                    &context,
                    owner_operation,
                    "captured payment collection must be reconciled through refund policy",
                ));
            }
            PaymentCollectionStatusKind::Pending | PaymentCollectionStatusKind::Authorized => {}
            PaymentCollectionStatusKind::Unknown => {
                return Err(manual_reconciliation(
                    &context,
                    owner_operation,
                    "payment collection lifecycle is unknown and requires manual reconciliation",
                ));
            }
        }

        // Reject an identity-changing local metadata patch before starting any provider
        // cancellation that could succeed externally but fail to commit locally.
        let merged =
            merge_collection_metadata(collection.metadata.clone(), request.metadata.clone())
                .map_err(|error| payment_error_to_port_error(&context, owner_operation, error))?;
        validate_payment_metadata(&merged, "checkout compensation")
            .map_err(|error| payment_error_to_port_error(&context, owner_operation, error))?;

        let reason = request
            .reason
            .filter(|value| !value.trim().is_empty())
            .or_else(|| Some("checkout_compensation".to_string()));
        let provider_cancel = if should_cancel_provider(&collection) {
            Some(
                self.execute_provider_cancel(
                    &context,
                    owner_operation,
                    tenant_id,
                    &collection,
                    reason.as_deref(),
                    request.metadata.clone(),
                )
                .await?,
            )
        } else {
            None
        };
        let local_metadata = provider_cancel
            .as_ref()
            .map(|outcome| merge_metadata(request.metadata.clone(), outcome.metadata.clone()))
            .unwrap_or(request.metadata);
        let cancelled = self
            .cancel_local_collection(
                &context,
                owner_operation,
                tenant_id,
                collection,
                reason,
                local_metadata,
            )
            .await?;
        if let Some(outcome) = provider_cancel {
            self.operation_journal
                .mark_committed(tenant_id, outcome.operation_id)
                .await
                .map_err(|error| {
                    log_checkout_payment_compensation_payment_error(
                        &context,
                        owner_operation,
                        "commit_provider_cancel_checkpoint",
                        "payment.checkout_compensation_commit_checkpoint_failed",
                        "payment compensation local commit checkpoint failed",
                        Some(outcome.operation_id),
                        &error,
                    );
                    manual_reconciliation(
                        &context,
                        owner_operation,
                        "payment collection was cancelled but its provider operation checkpoint is incomplete",
                    )
                })?;
        }
        Ok(Some(PaymentCollectionStatusSnapshot::from_response(
            &cancelled,
        )))
    }
}

struct ProviderCancelOutcome {
    operation_id: Uuid,
    metadata: Value,
}

fn persisted_cancel_result(
    context: &PortContext,
    owner_operation: &'static str,
    operation: &crate::entities::provider_operation::Model,
) -> Result<Option<PaymentProviderOperationResult>, PortError> {
    match operation.status.as_str() {
        PROVIDER_OPERATION_COMMITTED | PROVIDER_OPERATION_SUCCEEDED => {
            let value = operation.provider_result.clone().ok_or_else(|| {
                manual_reconciliation(
                    context,
                    owner_operation,
                    "payment provider cancellation checkpoint has no normalized result",
                )
            })?;
            serde_json::from_value(value).map(Some).map_err(|_| {
                log_checkout_payment_compensation_static_error(
                    context,
                    owner_operation,
                    "decode_provider_cancel_checkpoint",
                    "payment.provider_invalid_response",
                    "payment compensation provider checkpoint is malformed",
                    Some(operation.id),
                    CheckoutPaymentCompensationOwnerFailureKind::ProviderResultDecoding,
                );
                manual_reconciliation(
                    context,
                    owner_operation,
                    "payment provider cancellation checkpoint is malformed",
                )
            })
        }
        PROVIDER_OPERATION_RECONCILIATION_REQUIRED | PROVIDER_OPERATION_EXECUTING => {
            Err(manual_reconciliation(
                context,
                owner_operation,
                "payment provider cancellation has an unresolved external outcome",
            ))
        }
        PROVIDER_OPERATION_PENDING | PROVIDER_OPERATION_ERROR => Ok(None),
        _ => Err(PortError::conflict(
            "payment.checkout_compensation_provider_state_conflict",
            "payment provider cancellation is in an unsupported state",
        )),
    }
}

fn should_cancel_provider(collection: &PaymentCollectionResponse) -> bool {
    collection.status_kind() == PaymentCollectionStatusKind::Authorized
        || collection.authorized_amount > Decimal::ZERO
        || collection.provider_id.is_some()
}

fn executable_payment_amount(collection: &PaymentCollectionResponse) -> Decimal {
    if collection.captured_amount > Decimal::ZERO {
        collection.captured_amount
    } else if collection.authorized_amount > Decimal::ZERO {
        collection.authorized_amount
    } else {
        collection.amount
    }
}

fn merge_metadata(current: Value, patch: Value) -> Value {
    match (current, patch) {
        (Value::Object(mut current), Value::Object(patch)) => {
            for (key, value) in patch {
                current.insert(key, value);
            }
            Value::Object(current)
        }
        (_, patch) => patch,
    }
}

fn insert_metadata_string(metadata: &mut Value, key: &str, value: String) -> Result<(), PortError> {
    if metadata.is_null() {
        *metadata = serde_json::json!({});
    }
    let object = metadata.as_object_mut().ok_or_else(|| {
        PortError::validation(
            "payment.checkout_compensation_metadata_invalid",
            "payment compensation metadata must be a JSON object",
        )
    })?;
    if let Some(existing) = object.get(key) {
        if existing.as_str() != Some(value.as_str()) {
            return Err(PortError::conflict(
                "payment.checkout_compensation_provider_identity_conflict",
                "payment provider identity conflicts with the durable authorization",
            ));
        }
        return Ok(());
    }
    object.insert(key.to_string(), Value::String(value));
    Ok(())
}

fn checkout_payment_compensation_owner_context_facts(
    context: &PortContext,
) -> CheckoutPaymentCompensationOwnerContextFacts {
    let actor_kind = match &context.actor.kind {
        rustok_api::PortActorKind::User => "user",
        rustok_api::PortActorKind::Service => "service",
        rustok_api::PortActorKind::System => "system",
    };
    CheckoutPaymentCompensationOwnerContextFacts {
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

fn checkout_payment_compensation_payment_error_facts(
    error: &PaymentError,
) -> CheckoutPaymentCompensationPaymentErrorFacts {
    let (
        error_variant,
        text_field_count,
        text_total_length,
        uuid_field_count,
        uuid_non_nil_count,
        opaque_payload_present,
    ) = match error {
        PaymentError::Validation(value) => ("validation", 1, value.chars().count(), 0, 0, false),
        PaymentError::PaymentCollectionNotFound(id) => (
            "payment_collection_not_found",
            0,
            0,
            1,
            if id.is_nil() { 0 } else { 1 },
            false,
        ),
        PaymentError::PaymentNotFound(id) => (
            "payment_not_found",
            0,
            0,
            1,
            if id.is_nil() { 0 } else { 1 },
            false,
        ),
        PaymentError::RefundNotFound(id) => (
            "refund_not_found",
            0,
            0,
            1,
            if id.is_nil() { 0 } else { 1 },
            false,
        ),
        PaymentError::InvalidTransition { from, to } => (
            "invalid_transition",
            2,
            from.chars().count() + to.chars().count(),
            0,
            0,
            false,
        ),
        PaymentError::ProviderUnavailable {
            provider_id,
            operation,
        } => (
            "provider_unavailable",
            2,
            provider_id.chars().count() + operation.chars().count(),
            0,
            0,
            false,
        ),
        PaymentError::ProviderRejected {
            provider_id,
            operation,
        } => (
            "provider_rejected",
            2,
            provider_id.chars().count() + operation.chars().count(),
            0,
            0,
            false,
        ),
        PaymentError::ProviderInvalidResponse {
            provider_id,
            operation,
        } => (
            "provider_invalid_response",
            2,
            provider_id.chars().count() + operation.chars().count(),
            0,
            0,
            false,
        ),
        PaymentError::ProviderOutcomeUnknown {
            provider_id,
            operation,
        } => (
            "provider_outcome_unknown",
            2,
            provider_id.chars().count() + operation.chars().count(),
            0,
            0,
            false,
        ),
        PaymentError::ProviderConfiguration { provider_id } => (
            "provider_configuration",
            1,
            provider_id.chars().count(),
            0,
            0,
            false,
        ),
        PaymentError::Database(_) => ("database", 0, 0, 0, 0, true),
    };
    CheckoutPaymentCompensationPaymentErrorFacts {
        error_variant,
        text_field_count,
        text_total_length,
        uuid_field_count,
        uuid_non_nil_count,
        opaque_payload_present,
    }
}

fn log_checkout_payment_compensation_owner_failure(
    context: &PortContext,
    owner_operation: &'static str,
    local_operation: &'static str,
    code: &'static str,
    event: &'static str,
    operation_id: Option<Uuid>,
    failure_kind: &'static str,
    payment_error_facts: Option<CheckoutPaymentCompensationPaymentErrorFacts>,
) {
    let context_facts = checkout_payment_compensation_owner_context_facts(context);
    let operation_id_present = operation_id.is_some();
    let operation_id_non_nil = operation_id.map(|value| !value.is_nil());
    let payment_error_variant = payment_error_facts.map(|facts| facts.error_variant);
    let payment_error_text_field_count = payment_error_facts.map(|facts| facts.text_field_count);
    let payment_error_text_total_length = payment_error_facts.map(|facts| facts.text_total_length);
    let payment_error_uuid_field_count = payment_error_facts.map(|facts| facts.uuid_field_count);
    let payment_error_uuid_non_nil_count =
        payment_error_facts.map(|facts| facts.uuid_non_nil_count);
    let payment_error_opaque_payload_present =
        payment_error_facts.map(|facts| facts.opaque_payload_present);
    tracing::error!(
        failure_kind,
        payment_error_variant = ?payment_error_variant,
        payment_error_text_field_count = ?payment_error_text_field_count,
        payment_error_text_total_length = ?payment_error_text_total_length,
        payment_error_uuid_field_count = ?payment_error_uuid_field_count,
        payment_error_uuid_non_nil_count = ?payment_error_uuid_non_nil_count,
        payment_error_opaque_payload_present = ?payment_error_opaque_payload_present,
        owner = PAYMENT_OWNER,
        operation = owner_operation,
        local_operation,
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
        operation_id_present,
        operation_id_non_nil = ?operation_id_non_nil,
        code,
        event,
        boundary = PAYMENT_COMPENSATION_BOUNDARY,
        "payment checkout compensation owner technical outcome retained bounded diagnostics"
    );
}

fn log_checkout_payment_compensation_payment_error(
    context: &PortContext,
    owner_operation: &'static str,
    local_operation: &'static str,
    code: &'static str,
    event: &'static str,
    operation_id: Option<Uuid>,
    error: &PaymentError,
) {
    log_checkout_payment_compensation_owner_failure(
        context,
        owner_operation,
        local_operation,
        code,
        event,
        operation_id,
        "payment_error",
        Some(checkout_payment_compensation_payment_error_facts(error)),
    );
}

fn log_checkout_payment_compensation_static_error(
    context: &PortContext,
    owner_operation: &'static str,
    local_operation: &'static str,
    code: &'static str,
    event: &'static str,
    operation_id: Option<Uuid>,
    failure_kind: CheckoutPaymentCompensationOwnerFailureKind,
) {
    log_checkout_payment_compensation_owner_failure(
        context,
        owner_operation,
        local_operation,
        code,
        event,
        operation_id,
        failure_kind.label(),
        None,
    );
}

fn log_checkout_payment_compensation_owner_warning(
    context: &PortContext,
    owner_operation: &'static str,
    local_operation: &'static str,
    code: &'static str,
    event: &'static str,
) {
    let context_facts = checkout_payment_compensation_owner_context_facts(context);
    tracing::warn!(
        tenant_id_parse_failed = true,
        owner = PAYMENT_OWNER,
        operation = owner_operation,
        local_operation,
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
        code,
        event,
        boundary = PAYMENT_COMPENSATION_BOUNDARY,
        "payment checkout compensation owner rejection retained bounded diagnostics"
    );
}

fn log_checkout_payment_compensation_context_warning(
    context: &PortContext,
    owner_operation: &'static str,
    local_operation: &'static str,
    code: &'static str,
    checkout_operation_id_non_nil: Option<bool>,
    causation_matches: Option<bool>,
) {
    let context_facts = checkout_payment_compensation_owner_context_facts(context);
    tracing::warn!(
        owner = PAYMENT_OWNER,
        operation = owner_operation,
        local_operation,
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
        checkout_operation_id_non_nil = ?checkout_operation_id_non_nil,
        causation_matches = ?causation_matches,
        code,
        boundary = PAYMENT_COMPENSATION_BOUNDARY,
        "payment checkout compensation owner context was rejected safely"
    );
}

fn require_operation_context(
    context: &PortContext,
    owner_operation: &'static str,
    checkout_operation_id: Uuid,
) -> Result<(), PortError> {
    if checkout_operation_id.is_nil() {
        return Err(PortError::validation(
            "payment.checkout_operation_id_nil",
            "checkout_operation_id must not be a nil UUID",
        ));
    }
    let context_operation = context
        .causation_id
        .as_deref()
        .and_then(|value| Uuid::parse_str(value).ok());
    if context_operation != Some(checkout_operation_id) {
        log_checkout_payment_compensation_context_warning(
            context,
            owner_operation,
            "validate_causation_context",
            "payment.checkout_compensation_causation_invalid",
            Some(!checkout_operation_id.is_nil()),
            Some(false),
        );
        return Err(PortError::validation(
            "payment.checkout_compensation_causation_invalid",
            "payment request context is invalid",
        ));
    }
    Ok(())
}

fn parse_tenant_id(
    context: &PortContext,
    owner_operation: &'static str,
) -> Result<Uuid, PortError> {
    let tenant_id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
        log_checkout_payment_compensation_owner_warning(
            context,
            owner_operation,
            "parse_tenant_context",
            "payment.tenant_id_invalid",
            "payment checkout compensation tenant context is invalid",
        );
        PortError::validation(
            "payment.tenant_id_invalid",
            "payment request context is invalid",
        )
    })?;
    if tenant_id.is_nil() {
        log_checkout_payment_compensation_owner_warning(
            context,
            owner_operation,
            "parse_tenant_context",
            "payment.tenant_id_nil",
            "payment checkout compensation tenant context must not be a nil UUID",
        );
        return Err(PortError::validation(
            "payment.tenant_id_nil",
            "PortContext.tenant_id must not be a nil UUID",
        ));
    }
    Ok(tenant_id)
}

fn manual_reconciliation(
    context: &PortContext,
    owner_operation: &'static str,
    internal_message: &'static str,
) -> PortError {
    let context_facts = checkout_payment_compensation_owner_context_facts(context);
    let reconciliation_reason_present = !internal_message.trim().is_empty();
    let reconciliation_reason_length = internal_message.chars().count();
    tracing::error!(
        reconciliation_reason_present,
        reconciliation_reason_length,
        owner = PAYMENT_OWNER,
        operation = owner_operation,
        local_operation = "require_manual_reconciliation",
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
        code = "payment.checkout_compensation_manual_reconciliation",
        boundary = PAYMENT_COMPENSATION_BOUNDARY,
        "payment checkout compensation requires manual reconciliation"
    );
    PortError::new(
        PortErrorKind::Conflict,
        "payment.checkout_compensation_manual_reconciliation",
        "payment checkout compensation requires manual reconciliation",
        false,
    )
}

fn stable_payment_error_code(error: &PaymentError) -> &'static str {
    match error {
        PaymentError::Database(_) => "payment.database_unavailable",
        PaymentError::Validation(_) => "payment.validation",
        PaymentError::PaymentCollectionNotFound(_) => "payment.collection_not_found",
        PaymentError::PaymentNotFound(_) => "payment.payment_not_found",
        PaymentError::RefundNotFound(_) => "payment.refund_not_found",
        PaymentError::InvalidTransition { .. } => "payment.invalid_transition",
        PaymentError::ProviderUnavailable { .. } => "payment.provider_unavailable",
        PaymentError::ProviderRejected { .. } => "payment.provider_rejected",
        PaymentError::ProviderInvalidResponse { .. } => "payment.provider_invalid_response",
        PaymentError::ProviderOutcomeUnknown { .. } => "payment.provider_outcome_unknown",
        PaymentError::ProviderConfiguration { .. } => "payment.provider_not_configured",
    }
}

fn payment_error_to_port_error(
    context: &PortContext,
    owner_operation: &'static str,
    error: PaymentError,
) -> PortError {
    let code = stable_payment_error_code(&error);
    log_checkout_payment_compensation_payment_error(
        context,
        owner_operation,
        "map_payment_owner_error",
        code,
        "payment checkout compensation owner operation failed",
        None,
        &error,
    );
    match error {
        PaymentError::Database(_) => PortError::unavailable(
            "payment.database_unavailable",
            "payment storage is temporarily unavailable",
        ),
        PaymentError::Validation(_) => PortError::validation(
            "payment.checkout_compensation_validation",
            "payment compensation request is invalid",
        ),
        PaymentError::PaymentCollectionNotFound(_) => PortError::not_found(
            "payment.collection_not_found",
            "payment collection was not found",
        ),
        PaymentError::PaymentNotFound(_) => {
            PortError::not_found("payment.payment_not_found", "payment was not found")
        }
        PaymentError::RefundNotFound(_) => {
            PortError::not_found("payment.refund_not_found", "refund was not found")
        }
        PaymentError::InvalidTransition { .. } => PortError::conflict(
            "payment.checkout_compensation_state_conflict",
            "payment lifecycle conflicts with checkout compensation",
        ),
        PaymentError::ProviderUnavailable { .. } => PortError::unavailable(
            "payment.provider_unavailable",
            "payment provider is temporarily unavailable",
        ),
        PaymentError::ProviderRejected { .. } => PortError::conflict(
            "payment.provider_rejected",
            "payment provider rejected the requested operation",
        ),
        PaymentError::ProviderInvalidResponse { .. } => PortError::invariant_violation(
            "payment.provider_invalid_response",
            "payment provider response could not be applied safely",
        ),
        PaymentError::ProviderOutcomeUnknown { .. } => manual_reconciliation(
            context,
            owner_operation,
            "payment provider cancellation outcome is unknown",
        ),
        PaymentError::ProviderConfiguration { .. } => PortError::invariant_violation(
            "payment.provider_not_configured",
            "payment provider is not configured",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortActor, PortContext};

    #[test]
    fn parse_tenant_id_accepts_valid_and_rejects_nil_or_invalid() {
        let valid_tenant = Uuid::new_v4();
        let ctx = PortContext::new(
            valid_tenant.to_string(),
            PortActor::system(),
            "en-US",
            Uuid::new_v4(),
        );
        assert_eq!(parse_tenant_id(&ctx, "test_op").unwrap(), valid_tenant);

        let nil_ctx = PortContext::new(
            Uuid::nil().to_string(),
            PortActor::system(),
            "en-US",
            Uuid::new_v4(),
        );
        let err = parse_tenant_id(&nil_ctx, "test_op").unwrap_err();
        assert_eq!(err.code, "payment.tenant_id_nil");
        assert_eq!(err.kind, PortErrorKind::Validation);

        let invalid_ctx =
            PortContext::new("not-a-uuid", PortActor::system(), "en-US", Uuid::new_v4());
        let err = parse_tenant_id(&invalid_ctx, "test_op").unwrap_err();
        assert_eq!(err.code, "payment.tenant_id_invalid");
        assert_eq!(err.kind, PortErrorKind::Validation);
    }

    #[test]
    fn require_operation_context_rejects_nil_checkout_operation_id() {
        let ctx = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::system(),
            "en-US",
            Uuid::new_v4(),
        );
        let err = require_operation_context(&ctx, "test_op", Uuid::nil()).unwrap_err();
        assert_eq!(err.code, "payment.checkout_operation_id_nil");
        assert_eq!(err.kind, PortErrorKind::Validation);
    }
}
