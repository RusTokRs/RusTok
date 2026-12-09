#![cfg(all(feature = "grpc-client", feature = "grpc-server"))]

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rust_decimal::Decimal;
use rustok_api::{PortActor, PortActorKind, PortContext, PortError, PortErrorKind};
use rustok_pricing_ports::{
    STOREFRONT_CARD_PRICE_READ_CLAIM, StorefrontCardPrice, StorefrontCardPriceItem,
    StorefrontCardPriceReadPort, StorefrontCardPriceRequest,
    grpc::{GrpcStorefrontCardPriceProvider, StorefrontCardPriceGrpcService},
};
use tonic::transport::Server;
use uuid::Uuid;

struct Owner {
    reply: Reply,
}

enum Reply {
    Exact,
    Reordered,
    PermanentlyUnavailable,
}

#[async_trait]
impl StorefrontCardPriceReadPort for Owner {
    async fn read_storefront_card_prices(
        &self,
        context: PortContext,
        request: StorefrontCardPriceRequest,
    ) -> Result<Vec<StorefrontCardPriceItem>, PortError> {
        assert_eq!(context.channel.as_deref(), Some("web"));
        assert_eq!(context.actor.kind, PortActorKind::Service);
        assert!(
            context
                .claims
                .contains(&STOREFRONT_CARD_PRICE_READ_CLAIM.to_owned())
        );
        assert_eq!(context.traceparent.as_deref(), Some(TRACEPARENT));
        assert_eq!(request.currency_code.as_deref(), Some("USD"));
        if matches!(self.reply, Reply::PermanentlyUnavailable) {
            return Err(PortError::new(
                PortErrorKind::Unavailable,
                "private-owner-error",
                "private error text",
                false,
            ));
        }
        let mut result = request
            .product_ids
            .into_iter()
            .enumerate()
            .map(|(index, product_id)| StorefrontCardPriceItem {
                product_id,
                price: (index == 0).then(|| StorefrontCardPrice {
                    currency_code: "USD".to_owned(),
                    amount: Decimal::new(987_654_321_012, 2),
                    compare_at_amount: Some(Decimal::new(987_654_321_099, 2)),
                    on_sale: true,
                }),
            })
            .collect::<Vec<_>>();
        if matches!(self.reply, Reply::Reordered) {
            result.reverse();
        }
        Ok(result)
    }
}

const TOKEN: &str = "pricing-test-token";
const TRACEPARENT: &str = "00-00000000000000000000000000000001-0000000000000002-01";

fn context(tenant: Uuid) -> PortContext {
    PortContext::new(
        tenant.to_string(),
        PortActor::user("no-client-authority"),
        "en",
        "storefront-pricing-test",
    )
    .with_channel("web")
    .with_claim("no-client-claims")
    .with_traceparent(TRACEPARENT)
    .with_deadline(Duration::from_secs(2))
}

fn request() -> StorefrontCardPriceRequest {
    StorefrontCardPriceRequest {
        product_ids: vec![Uuid::from_u128(9), Uuid::from_u128(3)],
        currency_code: Some("USD".to_owned()),
    }
}

async fn start(
    reply: Reply,
) -> (
    String,
    Uuid,
    tokio::task::JoinHandle<Result<(), tonic::transport::Error>>,
) {
    let tenant = Uuid::from_u128(7);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let grpc = StorefrontCardPriceGrpcService::new(Arc::new(Owner { reply }), TOKEN, [tenant])
        .unwrap()
        .into_server();
    let task = tokio::spawn(
        Server::builder()
            .add_service(grpc)
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener)),
    );
    (endpoint, tenant, task)
}

#[tokio::test]
async fn authenticated_batch_round_trips_exact_money_and_missing_prices() {
    let (endpoint, tenant, task) = start(Reply::Exact).await;
    let provider = GrpcStorefrontCardPriceProvider::new(&endpoint, TOKEN, true, None).unwrap();
    let input = request();
    let cards = provider
        .read_storefront_card_prices(context(tenant), input.clone())
        .await
        .unwrap();
    assert_eq!(
        cards.iter().map(|card| card.product_id).collect::<Vec<_>>(),
        input.product_ids
    );
    assert_eq!(
        cards[0].price.as_ref().unwrap().amount,
        Decimal::new(987_654_321_012, 2)
    );
    assert_eq!(
        cards[0].price.as_ref().unwrap().compare_at_amount,
        Some(Decimal::new(987_654_321_099, 2))
    );
    assert!(cards[1].price.is_none());
    let bad = GrpcStorefrontCardPriceProvider::new(&endpoint, "incorrect", true, None).unwrap();
    assert_eq!(
        bad.read_storefront_card_prices(context(tenant), input.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    assert_eq!(
        provider
            .read_storefront_card_prices(context(Uuid::from_u128(12)), input)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    task.abort();
}

#[tokio::test]
async fn rejects_reordered_items_and_preserves_permanent_unavailability() {
    for (reply, kind) in [
        (Reply::Reordered, PortErrorKind::InvariantViolation),
        (Reply::PermanentlyUnavailable, PortErrorKind::Unavailable),
    ] {
        let (endpoint, tenant, task) = start(reply).await;
        let provider = GrpcStorefrontCardPriceProvider::new(&endpoint, TOKEN, true, None).unwrap();
        let error = provider
            .read_storefront_card_prices(context(tenant), request())
            .await
            .unwrap_err();
        assert_eq!(error.kind, kind);
        assert!(!error.retryable);
        assert!(!error.message.contains("private"));
        task.abort();
    }
}
