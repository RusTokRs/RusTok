use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

use crate::dto::{
    CreateMarketplaceListingInput, ListMarketplaceListingEventsRequest,
    ListMarketplaceListingsInput, MarketplaceListingEligibilityProjection,
    MarketplaceListingEligibilityRequest, MarketplaceListingEventResponse,
    MarketplaceListingListResponse, MarketplaceListingResponse, ReadMarketplaceListingRequest,
    ReviewMarketplaceListingInput, SuspendMarketplaceListingInput,
    UpdateMarketplaceListingTermsInput,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketplaceListingIdRequest {
    pub listing_id: Uuid,
}

#[async_trait]
pub trait MarketplaceListingReadPort: Send + Sync {
    async fn read_listing(
        &self,
        context: PortContext,
        request: ReadMarketplaceListingRequest,
    ) -> Result<MarketplaceListingResponse, PortError>;

    async fn list_listings(
        &self,
        context: PortContext,
        request: ListMarketplaceListingsInput,
    ) -> Result<MarketplaceListingListResponse, PortError>;

    async fn list_eligibility(
        &self,
        context: PortContext,
        request: MarketplaceListingEligibilityRequest,
    ) -> Result<Vec<MarketplaceListingEligibilityProjection>, PortError>;

    async fn list_listing_events(
        &self,
        context: PortContext,
        request: ListMarketplaceListingEventsRequest,
    ) -> Result<Vec<MarketplaceListingEventResponse>, PortError>;
}

#[async_trait]
pub trait MarketplaceListingCommandPort: Send + Sync {
    async fn create_listing(
        &self,
        context: PortContext,
        request: CreateMarketplaceListingInput,
    ) -> Result<MarketplaceListingResponse, PortError>;

    async fn update_listing_terms(
        &self,
        context: PortContext,
        request: UpdateMarketplaceListingTermsInput,
    ) -> Result<MarketplaceListingResponse, PortError>;

    async fn submit_listing_for_review(
        &self,
        context: PortContext,
        request: MarketplaceListingIdRequest,
    ) -> Result<MarketplaceListingResponse, PortError>;

    async fn review_listing(
        &self,
        context: PortContext,
        request: ReviewMarketplaceListingInput,
    ) -> Result<MarketplaceListingResponse, PortError>;

    async fn publish_listing(
        &self,
        context: PortContext,
        request: MarketplaceListingIdRequest,
    ) -> Result<MarketplaceListingResponse, PortError>;

    async fn suspend_listing(
        &self,
        context: PortContext,
        request: SuspendMarketplaceListingInput,
    ) -> Result<MarketplaceListingResponse, PortError>;

    async fn reactivate_listing(
        &self,
        context: PortContext,
        request: MarketplaceListingIdRequest,
    ) -> Result<MarketplaceListingResponse, PortError>;

    async fn archive_listing(
        &self,
        context: PortContext,
        request: MarketplaceListingIdRequest,
    ) -> Result<MarketplaceListingResponse, PortError>;
}

/// Combined owner boundary transferred by the host to native and GraphQL
/// transports. The handle contains no host, database, or product-specific
/// infrastructure and can therefore wrap either embedded or remote adapters.
pub trait MarketplaceListingPorts:
    MarketplaceListingReadPort + MarketplaceListingCommandPort
{
}

impl<T> MarketplaceListingPorts for T where
    T: MarketplaceListingReadPort + MarketplaceListingCommandPort
{
}

#[derive(Clone)]
pub struct MarketplaceListingRuntime {
    ports: Arc<dyn MarketplaceListingPorts>,
}

impl MarketplaceListingRuntime {
    pub fn new(ports: Arc<dyn MarketplaceListingPorts>) -> Self {
        Self { ports }
    }

    pub fn ports(&self) -> &dyn MarketplaceListingPorts {
        self.ports.as_ref()
    }
}
