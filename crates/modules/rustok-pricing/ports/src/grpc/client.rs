use std::time::Duration;

use async_trait::async_trait;
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError};
use tonic::{
    Request,
    metadata::{Ascii, MetadataValue},
    transport::{Certificate, Channel, ClientTlsConfig, Endpoint},
};
use url::{Host, Url};

use super::proto::{
    ReadStorefrontCardPricesRequest,
    storefront_card_price_service_client::StorefrontCardPriceServiceClient,
};
use super::{
    AUTHORIZATION, MAX_MESSAGE_BYTES, authorization, context_budget, from_status, non_nil_uuid,
    product_ids,
};
use crate::{
    StorefrontCardPrice, StorefrontCardPriceItem, StorefrontCardPriceReadPort,
    StorefrontCardPriceRequest,
};

#[derive(Clone)]
pub struct GrpcStorefrontCardPriceProvider {
    client: StorefrontCardPriceServiceClient<Channel>,
    authorization: MetadataValue<Ascii>,
}

impl GrpcStorefrontCardPriceProvider {
    pub fn new(
        endpoint: &str,
        token: &str,
        allow_insecure_loopback: bool,
        ca_pem: Option<&[u8]>,
    ) -> Result<Self, PortError> {
        let invalid =
            || PortError::validation("pricing.grpc_endpoint_invalid", "invalid Pricing endpoint");
        let url = Url::parse(endpoint).map_err(|_| invalid())?;
        if url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
        {
            return Err(invalid());
        }
        let local = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        let endpoint = Endpoint::from_shared(url.to_string())
            .map_err(|_| invalid())?
            .connect_timeout(Duration::from_secs(5));
        let endpoint = match url.scheme() {
            "https" => {
                let mut tls = ClientTlsConfig::new().with_webpki_roots();
                if let Some(ca) = ca_pem {
                    tls = tls.ca_certificate(Certificate::from_pem(ca));
                }
                endpoint.tls_config(tls).map_err(|_| invalid())?
            }
            "http" if allow_insecure_loopback && local && ca_pem.is_none() => endpoint,
            _ => return Err(invalid()),
        };
        let authorization = authorization(token)?;
        Ok(Self {
            client: StorefrontCardPriceServiceClient::new(endpoint.connect_lazy())
                .max_decoding_message_size(MAX_MESSAGE_BYTES)
                .max_encoding_message_size(MAX_MESSAGE_BYTES),
            authorization,
        })
    }
}

#[async_trait]
impl StorefrontCardPriceReadPort for GrpcStorefrontCardPriceProvider {
    async fn read_storefront_card_prices(
        &self,
        context: PortContext,
        request: StorefrontCardPriceRequest,
    ) -> Result<Vec<StorefrontCardPriceItem>, PortError> {
        let wire = ReadStorefrontCardPricesRequest {
            tenant_id: context.tenant_id,
            channel: context.channel.unwrap_or_default(),
            locale: context.locale,
            correlation_id: context.correlation_id,
            traceparent: context.traceparent,
            deadline_ms: context.deadline_ms.unwrap_or_default(),
            product_ids: request
                .product_ids
                .iter()
                .map(ToString::to_string)
                .collect(),
            currency_code: request.currency_code.clone(),
        };
        let timeout = context_budget(&wire)?;
        product_ids(&wire.product_ids)?;
        let mut rpc = Request::new(wire);
        rpc.metadata_mut()
            .insert(AUTHORIZATION, self.authorization.clone());
        rpc.set_timeout(timeout);
        let mut client = self.client.clone();
        let response = client
            .read_storefront_card_prices(rpc)
            .await
            .map_err(from_status)?
            .into_inner();
        let invalid = || {
            PortError::invariant_violation(
                "pricing.grpc_card_price_response_invalid",
                "Pricing returned an inconsistent card price page",
            )
        };
        if response.items.len() != request.product_ids.len() {
            return Err(invalid());
        }
        response
            .items
            .into_iter()
            .zip(request.product_ids)
            .map(|(item, id)| {
                if non_nil_uuid(&item.product_id) != Some(id) {
                    return Err(invalid());
                }
                let price = item
                    .price
                    .map(|p| {
                        let amount = Decimal::from_str_exact(&p.amount).map_err(|_| invalid())?;
                        let compare_at_amount = p
                            .compare_at_amount
                            .as_deref()
                            .map(Decimal::from_str_exact)
                            .transpose()
                            .map_err(|_| invalid())?;
                        if p.currency_code.len() != 3
                            || !p.currency_code.bytes().all(|b| b.is_ascii_uppercase())
                            || request.currency_code.as_deref().is_some_and(|code| {
                                !p.currency_code.eq_ignore_ascii_case(code.trim())
                            })
                            || amount < Decimal::ZERO
                            || compare_at_amount.is_some_and(|value| value < Decimal::ZERO)
                            || compare_at_amount.is_some_and(|value| value > amount) != p.on_sale
                        {
                            return Err(invalid());
                        }
                        Ok(StorefrontCardPrice {
                            currency_code: p.currency_code,
                            amount,
                            compare_at_amount,
                            on_sale: p.on_sale,
                        })
                    })
                    .transpose()?;
                Ok(StorefrontCardPriceItem {
                    product_id: id,
                    price,
                })
            })
            .collect()
    }
}
