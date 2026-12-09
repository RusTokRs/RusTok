use std::{collections::HashSet, sync::Arc};

use rustok_api::{PortActor, PortContext, PortError};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tonic::{Request, Response, Status};
use uuid::Uuid;

use super::proto::storefront_card_price_service_server::{
    StorefrontCardPriceService, StorefrontCardPriceServiceServer,
};
use super::proto::{
    CardPrice, CardPriceItem, ReadStorefrontCardPricesRequest, ReadStorefrontCardPricesResponse,
};
use super::{
    AUTHORIZATION, MAX_MESSAGE_BYTES, MAX_TOKEN_BYTES, authorization, context_budget, non_nil_uuid,
    product_ids, to_status,
};
use crate::{
    STOREFRONT_CARD_PRICE_READ_CLAIM, StorefrontCardPriceReadPort, StorefrontCardPriceRequest,
};

pub struct StorefrontCardPriceGrpcService {
    owner: Arc<dyn StorefrontCardPriceReadPort>,
    credential_digest: [u8; 32],
    tenant_allowlist: HashSet<Uuid>,
}

impl StorefrontCardPriceGrpcService {
    pub fn new(
        owner: Arc<dyn StorefrontCardPriceReadPort>,
        token: &str,
        tenants: impl IntoIterator<Item = Uuid>,
    ) -> Result<Self, PortError> {
        let credential_digest = Sha256::digest(authorization(token)?.as_encoded_bytes()).into();
        let mut tenant_allowlist = HashSet::new();
        let invalid = || {
            PortError::validation(
                "pricing.grpc_tenants_invalid",
                "Pricing requires 1 to 128 distinct non-nil tenants",
            )
        };
        for tenant in tenants {
            if tenant.is_nil() || tenant_allowlist.len() >= 128 || !tenant_allowlist.insert(tenant)
            {
                return Err(invalid());
            }
        }
        if tenant_allowlist.is_empty() {
            return Err(invalid());
        }
        Ok(Self {
            owner,
            credential_digest,
            tenant_allowlist,
        })
    }

    pub fn into_server(self) -> StorefrontCardPriceServiceServer<Self> {
        StorefrontCardPriceServiceServer::new(self)
            .max_decoding_message_size(MAX_MESSAGE_BYTES)
            .max_encoding_message_size(MAX_MESSAGE_BYTES)
    }
}

#[tonic::async_trait]
impl StorefrontCardPriceService for StorefrontCardPriceGrpcService {
    async fn read_storefront_card_prices(
        &self,
        request: Request<ReadStorefrontCardPricesRequest>,
    ) -> Result<Response<ReadStorefrontCardPricesResponse>, Status> {
        let invalid = || Status::unauthenticated("Pricing service authentication failed");
        let mut headers = request.metadata().get_all(AUTHORIZATION).into_iter();
        let auth = headers
            .next()
            .filter(|value| value.as_encoded_bytes().len() <= MAX_TOKEN_BYTES + 7)
            .ok_or_else(invalid)?;
        if headers.next().is_some() {
            return Err(invalid());
        }
        let digest: [u8; 32] = Sha256::digest(auth.as_encoded_bytes()).into();
        if !bool::from(digest.ct_eq(&self.credential_digest)) {
            return Err(invalid());
        }
        let wire = request.into_inner();
        let tenant_id = non_nil_uuid(&wire.tenant_id)
            .ok_or_else(|| Status::invalid_argument("Pricing request requires a tenant UUID"))?;
        if !self.tenant_allowlist.contains(&tenant_id) {
            return Err(Status::permission_denied(
                "Pricing request tenant is not authorized",
            ));
        }
        let timeout = context_budget(&wire).map_err(to_status)?;
        let ids = product_ids(&wire.product_ids).map_err(to_status)?;
        let mut context = PortContext::new(
            tenant_id.to_string(),
            PortActor::service("pricing-storefront-product"),
            wire.locale,
            wire.correlation_id,
        )
        .with_channel(wire.channel)
        .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM)
        .with_deadline(timeout);
        context.traceparent = wire.traceparent;
        let result = self
            .owner
            .read_storefront_card_prices(
                context,
                StorefrontCardPriceRequest {
                    product_ids: ids.clone(),
                    currency_code: wire.currency_code,
                },
            )
            .await
            .map_err(to_status)?;
        if result.len() != ids.len()
            || result
                .iter()
                .zip(ids)
                .any(|(item, id)| item.product_id != id)
        {
            return Err(Status::internal(
                "Pricing returned a mismatched Product page",
            ));
        }
        Ok(Response::new(ReadStorefrontCardPricesResponse {
            items: result
                .into_iter()
                .map(|item| CardPriceItem {
                    product_id: item.product_id.to_string(),
                    price: item.price.map(|price| CardPrice {
                        currency_code: price.currency_code,
                        amount: price.amount.to_string(),
                        compare_at_amount: price.compare_at_amount.map(|amount| amount.to_string()),
                        on_sale: price.on_sale,
                    }),
                })
                .collect(),
        }))
    }
}
