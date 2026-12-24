use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_commerce_foundation::error::CommerceResult;
use rustok_outbox_storage::idempotency;
use sea_orm::{DatabaseTransaction, TransactionTrait};
use serde::{Serialize, de::DeserializeOwned};
use std::{future::Future, pin::Pin, time::Duration};
use uuid::Uuid;

use crate::dto::pricing::*;
use crate::ports::diagnostics::{
    log_pricing_port_entry, parse_port_actor_id, parse_port_tenant_id, pricing_error_to_port_error,
    validate_non_nil_uuid,
};

pub use rustok_pricing_ports::PricingWritePort;

const OWNER: &str = "pricing";

fn decode_receipt<T: DeserializeOwned>(value: serde_json::Value) -> Result<T, PortError> {
    serde_json::from_value(value).map_err(|_| {
        PortError::invariant_violation(
            "pricing.receipt_invalid",
            "Pricing command receipt is inconsistent",
        )
    })
}

impl crate::PricingService {
    /// One owner command, one receipt lease, one native write transaction.
    /// A completed receipt is authoritative even if the live Product/Channel
    /// participant has subsequently been deselected.
    async fn execute_receipted_write<T, F>(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        operation: &'static str,
        request: serde_json::Value,
        requires_product: bool,
        execute: F,
    ) -> Result<T, PortError>
    where
        T: Serialize + DeserializeOwned + Send,
        F: for<'a> FnOnce(
                &'a Self,
                &'a DatabaseTransaction,
            )
                -> Pin<Box<dyn Future<Output = CommerceResult<T>> + Send + 'a>>
            + Send,
    {
        let ms = context.deadline_ms.unwrap_or_default();
        if !(1..=30_000).contains(&ms) {
            return Err(PortError::validation(
                "pricing.deadline_invalid",
                "Pricing write deadline must be bounded",
            ));
        }
        let key = context.idempotency_key.as_deref().ok_or_else(|| {
            PortError::validation(
                "pricing.key_required",
                "Pricing command identity is required",
            )
        })?;
        let scope = idempotency::OwnerOperationScope::Tenant(tenant_id);
        let request = serde_json::json!({
            "actor": &context.actor, "locale": &context.locale, "channel": &context.channel,
            "request": request,
        });
        let map_db =
            |error: sea_orm::DbErr| pricing_error_to_port_error(context, operation, error.into());
        tokio::time::timeout(Duration::from_millis(ms), async {
            if requires_product {
                if let Err(capability) = self.require_product_write_capabilities() {
                    // No new lease or local Product lock when authority is absent.
                    // Read only the exact historic receipt if available.
                    return match idempotency::observe_receipt(
                        &self.db, scope, OWNER, key, operation, &request,
                    )
                    .await
                    {
                        Ok(idempotency::ReceiptObservation::Completed(value)) => {
                            decode_receipt(value)
                        }
                        Ok(idempotency::ReceiptObservation::Failed(error)) => Err(error),
                        Err(error) if error.kind == PortErrorKind::Conflict => Err(error),
                        _ => Err(capability),
                    };
                }
            }
            let lease =
                match idempotency::admit(&self.db, scope, OWNER, key, operation, &request).await? {
                    idempotency::Admission::Run(lease) => lease,
                    idempotency::Admission::Replay(value) => return decode_receipt(value),
                    idempotency::Admission::ReplayError(error) => return Err(error),
                };
            let txn = self.db.begin().await.map_err(map_db)?;
            match execute(self, &txn).await {
                Ok(value) => {
                    if let Err(error) = idempotency::complete(&txn, lease, &value).await {
                        txn.rollback().await.map_err(map_db)?;
                        return Err(error);
                    }
                    txn.commit().await.map_err(map_db)?;
                    Ok(value)
                }
                Err(error) => {
                    let public = pricing_error_to_port_error(context, operation, error);
                    // The independent receipt writer cannot race a live rollback.
                    txn.rollback().await.map_err(map_db)?;
                    if public.retryable {
                        idempotency::release_retryable(&self.db, lease, &public).await?;
                    } else {
                        idempotency::fail(&self.db, lease, &public).await?;
                    }
                    Err(public)
                }
            }
        })
        .await
        .map_err(|_| {
            PortError::timeout(
                "pricing.command_timeout",
                "Pricing command outcome is unknown; retry with the same identity",
            )
        })?
    }
}

#[async_trait]
impl PricingWritePort for crate::PricingService {
    async fn upsert_variant_price(
        &self,
        context: PortContext,
        request: UpsertVariantPriceRequest,
    ) -> Result<crate::AdminPricingPrice, PortError> {
        let owner_operation = "upsert_variant_price";
        context.require_write_semantics()?;
        context.require_policy(PortCallPolicy::write())?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let actor_id = parse_port_actor_id(&context, owner_operation)?;
        validate_non_nil_uuid(request.variant_id, "variant_id")?;
        if let Some(price_list_id) = request.price_list_id {
            validate_non_nil_uuid(price_list_id, "price_list_id")?;
        }
        if let Some(channel_id) = request.channel_id {
            validate_non_nil_uuid(channel_id, "channel_id")?;
        }
        log_pricing_port_entry(&context, owner_operation);
        let fingerprint = serde_json::json!(&request);
        self.execute_receipted_write(
            &context,
            tenant_id,
            owner_operation,
            fingerprint,
            true,
            |service, txn| {
                Box::pin(async move {
                    service
                        .upsert_receipted_price_in_tx(txn, tenant_id, actor_id, request)
                        .await
                })
            },
        )
        .await
    }

    async fn set_price_list_scope(
        &self,
        context: PortContext,
        request: SetPriceListScopeRequest,
    ) -> Result<crate::ActivePriceListOption, PortError> {
        let owner_operation = "set_price_list_scope";
        context.require_write_semantics()?;
        context.require_policy(PortCallPolicy::write())?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let actor_id = parse_port_actor_id(&context, owner_operation)?;
        validate_non_nil_uuid(request.price_list_id, "price_list_id")?;
        if let Some(channel_id) = request.channel_id {
            validate_non_nil_uuid(channel_id, "channel_id")?;
        }
        log_pricing_port_entry(&context, owner_operation);
        let fingerprint = serde_json::json!(&request);
        self.execute_receipted_write(
            &context,
            tenant_id,
            owner_operation,
            fingerprint,
            false,
            |service, txn| {
                Box::pin(async move {
                    service
                        .set_price_list_scope_in_tx(
                            txn,
                            tenant_id,
                            actor_id,
                            request.price_list_id,
                            request.channel_id,
                            request.channel_slug,
                            request.expected_list.as_ref(),
                        )
                        .await
                })
            },
        )
        .await
    }

    async fn apply_variant_discount(
        &self,
        context: PortContext,
        request: ApplyVariantDiscountRequest,
    ) -> Result<crate::PriceAdjustmentPreview, PortError> {
        let owner_operation = "apply_variant_discount";
        context.require_write_semantics()?;
        context.require_policy(PortCallPolicy::write())?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let actor_id = parse_port_actor_id(&context, owner_operation)?;
        validate_non_nil_uuid(request.variant_id, "variant_id")?;
        if let Some(price_list_id) = request.price_list_id {
            validate_non_nil_uuid(price_list_id, "price_list_id")?;
        }
        if let Some(channel_id) = request.channel_id {
            validate_non_nil_uuid(channel_id, "channel_id")?;
        }
        log_pricing_port_entry(&context, owner_operation);
        let fingerprint = serde_json::json!(&request);
        self.execute_receipted_write(
            &context,
            tenant_id,
            owner_operation,
            fingerprint,
            true,
            |service, txn| {
                Box::pin(async move {
                    service
                        .apply_receipted_discount_in_tx(txn, tenant_id, actor_id, request)
                        .await
                })
            },
        )
        .await
    }

    async fn set_price_list_percentage_rule(
        &self,
        context: PortContext,
        request: SetPriceListPercentageRuleRequest,
    ) -> Result<crate::ActivePriceListOption, PortError> {
        let owner_operation = "set_price_list_percentage_rule";
        context.require_write_semantics()?;
        context.require_policy(PortCallPolicy::write())?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let actor_id = parse_port_actor_id(&context, owner_operation)?;
        validate_non_nil_uuid(request.price_list_id, "price_list_id")?;
        log_pricing_port_entry(&context, owner_operation);
        let fingerprint = serde_json::json!(&request);
        let locale = context.locale.clone();
        self.execute_receipted_write(
            &context,
            tenant_id,
            owner_operation,
            fingerprint,
            false,
            |service, txn| {
                Box::pin(async move {
                    service
                        .set_price_list_percentage_rule_projection_in_tx(
                            txn,
                            tenant_id,
                            actor_id,
                            request.price_list_id,
                            request.adjustment_percent,
                            &locale,
                            request.fallback_locale.as_deref(),
                            request.expected_list.as_ref(),
                        )
                        .await
                })
            },
        )
        .await
    }
}
