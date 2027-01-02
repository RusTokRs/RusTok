use rustok_events_embedded::{
    ContractConsumer, ContractDecodeFailure, ContractDelivery, open_admitted_contract_consumer,
};
use rustok_iggy::IggyTransport;
use rustok_social_graph::index_consumer::{
    SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, SOCIAL_GRAPH_INDEX_TOPIC, SocialGraphIndexConsumer,
};
use sea_orm::DatabaseConnection;
use std::{error::Error, sync::Arc};

pub struct FixtureConsumer {
    owner: SocialGraphIndexConsumer,
    cursor: ContractConsumer,
}

impl std::ops::Deref for FixtureConsumer {
    type Target = SocialGraphIndexConsumer;
    fn deref(&self) -> &Self::Target {
        &self.owner
    }
}

pub async fn open_standalone_consumer(
    transport: &Arc<IggyTransport>,
    db: DatabaseConnection,
) -> Result<FixtureConsumer, Box<dyn Error + Send + Sync>> {
    let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let owner = SocialGraphIndexConsumer::prepare_standalone(
        db,
        rustok_index_ports::IndexMutationProjectionFactory(
            rustok_index::in_process_index_mutation_projection,
        ),
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    )
    .await?
    .into_consumer();
    // This fixture deliberately exercises the explicit legacy broker cursor;
    // journal admission/rebind is covered by the separate journal fixture.
    let cursor = open_admitted_contract_consumer(
        transport,
        None,
        SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
        SOCIAL_GRAPH_INDEX_TOPIC,
        &stop_rx,
    )
    .await
    .map_err(|error| error.to_string())?
    .ok_or("expected open Social Graph cursor")?;
    Ok(FixtureConsumer { owner, cursor })
}

impl FixtureConsumer {
    pub async fn receive_delivery(&self) -> rustok_core::Result<Option<ContractDelivery>> {
        self.cursor().receive_delivery().await
    }
    // Tests intentionally own the durable neutral claim/mark sequence because
    // they assert every intermediate state and the send/mark ambiguity window.
    pub async fn publish_decode_failure_to_dlq(
        &self,
        failure: &ContractDecodeFailure,
    ) -> rustok_core::Result<()> {
        self.cursor().publish_poison(&failure.poison()).await
    }
    pub async fn acknowledge_decode_failure(
        &self,
        failure: &ContractDecodeFailure,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.owner()
            .prepare_decode_failure_acknowledgement(failure)
            .await?;
        self.cursor().acknowledge_decode_failure(failure).await?;
        Ok(())
    }
    pub fn owner(&self) -> &SocialGraphIndexConsumer {
        &self.owner
    }
    pub fn cursor(&self) -> &ContractConsumer {
        &self.cursor
    }
}
