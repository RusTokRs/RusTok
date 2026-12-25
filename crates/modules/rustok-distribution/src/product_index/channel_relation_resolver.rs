use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortActor, PortContext};
use rustok_channel_ports::{
    CHANNEL_INDEX_IDENTITY_READ_CLAIM, ChannelIndexIdentityTransactionReadPort,
    MAX_CHANNEL_INDEX_READ_DEADLINE,
};
use rustok_product::ProductSalesChannelIndexRelationObservation;
use rustok_product::services::{
    ProductSalesChannelObservationSource, ProductSalesChannelRelationResolver,
    ProductSalesChannelRelationResolverError, bind_channel_observation, channel_identity_selector,
    load_product_visibility,
};
use sea_orm::{AccessMode, DatabaseConnection, IsolationLevel, TransactionTrait};
use uuid::Uuid;

pub(super) fn embedded_relation_resolver(
    db: DatabaseConnection,
) -> ProductSalesChannelRelationResolver {
    ProductSalesChannelRelationResolver::new(
        db.clone(),
        Arc::new(EmbeddedProductChannelObservation {
            db,
            channel: rustok_channel::in_process_index_identity_transaction_read_port(),
        }),
    )
}

struct EmbeddedProductChannelObservation {
    db: DatabaseConnection,
    channel: Arc<dyn ChannelIndexIdentityTransactionReadPort<sea_orm::DatabaseTransaction>>,
}

#[async_trait]
impl ProductSalesChannelObservationSource for EmbeddedProductChannelObservation {
    async fn observe(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
    ) -> Result<ProductSalesChannelIndexRelationObservation, ProductSalesChannelRelationResolverError>
    {
        let transaction = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
            .map_err(|_| ProductSalesChannelRelationResolverError::Unavailable)?;

        let result = async {
            let (visibility, product_source_version) =
                load_product_visibility(&transaction, tenant_id, product_id).await?;
            let context = PortContext::new(
                tenant_id.to_string(),
                PortActor::service("product.index-channel-convergence"),
                "und",
                product_id.to_string(),
            )
            .with_claim(CHANNEL_INDEX_IDENTITY_READ_CLAIM)
            .with_deadline(MAX_CHANNEL_INDEX_READ_DEADLINE);
            let snapshot = self
                .channel
                .read_index_identity_in(
                    &transaction,
                    context,
                    channel_identity_selector(&visibility),
                )
                .await;
            bind_channel_observation(tenant_id, product_source_version, visibility, snapshot)
        }
        .await;

        match result {
            Ok(observation) => {
                transaction
                    .commit()
                    .await
                    .map_err(|_| ProductSalesChannelRelationResolverError::Unavailable)?;
                Ok(observation)
            }
            Err(error) => {
                if let Err(rb_err) = transaction.rollback().await {
                    tracing::warn!(%rb_err, "failed to rollback transaction during channel relation resolution");
                }
                Err(error)
            }
        }
    }
}
