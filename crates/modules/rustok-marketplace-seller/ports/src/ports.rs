use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

use crate::dto::{
    AddMarketplaceSellerMemberInput, CreateMarketplaceSellerInput,
    ListMarketplaceSellerEventsRequest, ListMarketplaceSellerMembersRequest,
    ListMarketplaceSellersInput, MarketplaceSellerEventResponse, MarketplaceSellerMemberResponse,
    MarketplaceSellerResponse, ReadMarketplaceSellerMembershipRequest,
    ReadMarketplaceSellerRequest, ReviewMarketplaceSellerOnboardingInput,
    SubmitMarketplaceSellerOnboardingInput, SuspendMarketplaceSellerInput,
    UpdateMarketplaceSellerMemberInput, UpdateMarketplaceSellerProfileInput,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketplaceSellerListResponse {
    pub items: Vec<MarketplaceSellerResponse>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateMarketplaceSellerProfileRequest {
    pub seller_id: Uuid,
    pub input: UpdateMarketplaceSellerProfileInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitMarketplaceSellerOnboardingRequest {
    pub seller_id: Uuid,
    pub input: SubmitMarketplaceSellerOnboardingInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewMarketplaceSellerOnboardingRequest {
    pub seller_id: Uuid,
    pub input: ReviewMarketplaceSellerOnboardingInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuspendMarketplaceSellerRequest {
    pub seller_id: Uuid,
    pub input: SuspendMarketplaceSellerInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReactivateMarketplaceSellerRequest {
    pub seller_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddMarketplaceSellerMemberRequest {
    pub seller_id: Uuid,
    pub input: AddMarketplaceSellerMemberInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateMarketplaceSellerMemberRequest {
    pub seller_id: Uuid,
    pub member_id: Uuid,
    pub input: UpdateMarketplaceSellerMemberInput,
}

#[async_trait]
pub trait MarketplaceSellerReadPort: Send + Sync {
    async fn read_seller(
        &self,
        context: PortContext,
        request: ReadMarketplaceSellerRequest,
    ) -> Result<MarketplaceSellerResponse, PortError>;

    async fn list_sellers(
        &self,
        context: PortContext,
        request: ListMarketplaceSellersInput,
    ) -> Result<MarketplaceSellerListResponse, PortError>;

    async fn read_membership(
        &self,
        context: PortContext,
        request: ReadMarketplaceSellerMembershipRequest,
    ) -> Result<MarketplaceSellerMemberResponse, PortError>;

    async fn list_members(
        &self,
        context: PortContext,
        request: ListMarketplaceSellerMembersRequest,
    ) -> Result<Vec<MarketplaceSellerMemberResponse>, PortError>;

    async fn list_seller_events(
        &self,
        context: PortContext,
        request: ListMarketplaceSellerEventsRequest,
    ) -> Result<Vec<MarketplaceSellerEventResponse>, PortError>;
}

#[async_trait]
pub trait MarketplaceSellerCommandPort: Send + Sync {
    async fn create_seller(
        &self,
        context: PortContext,
        request: CreateMarketplaceSellerInput,
    ) -> Result<MarketplaceSellerResponse, PortError>;

    async fn update_seller_profile(
        &self,
        context: PortContext,
        request: UpdateMarketplaceSellerProfileRequest,
    ) -> Result<MarketplaceSellerResponse, PortError>;

    async fn submit_seller_onboarding(
        &self,
        context: PortContext,
        request: SubmitMarketplaceSellerOnboardingRequest,
    ) -> Result<MarketplaceSellerResponse, PortError>;

    async fn review_seller_onboarding(
        &self,
        context: PortContext,
        request: ReviewMarketplaceSellerOnboardingRequest,
    ) -> Result<MarketplaceSellerResponse, PortError>;

    async fn suspend_seller(
        &self,
        context: PortContext,
        request: SuspendMarketplaceSellerRequest,
    ) -> Result<MarketplaceSellerResponse, PortError>;

    async fn reactivate_seller(
        &self,
        context: PortContext,
        request: ReactivateMarketplaceSellerRequest,
    ) -> Result<MarketplaceSellerResponse, PortError>;

    async fn add_seller_member(
        &self,
        context: PortContext,
        request: AddMarketplaceSellerMemberRequest,
    ) -> Result<MarketplaceSellerMemberResponse, PortError>;

    async fn update_seller_member(
        &self,
        context: PortContext,
        request: UpdateMarketplaceSellerMemberRequest,
    ) -> Result<MarketplaceSellerMemberResponse, PortError>;
}

/// Host-composed owner ports used by every marketplace seller transport.
///
/// Read and command adapters are kept independently replaceable so a
/// deployment can select in-process or remote owner implementations without
/// changing GraphQL, native UI, or downstream marketplace capabilities.
#[derive(Clone)]
pub struct MarketplaceSellerRuntime {
    read_port: Arc<dyn MarketplaceSellerReadPort>,
    command_port: Arc<dyn MarketplaceSellerCommandPort>,
    operational_read_port: Option<Arc<dyn crate::MarketplaceSellerOperationalReadPort>>,
}

impl MarketplaceSellerRuntime {
    pub fn new(
        read_port: Arc<dyn MarketplaceSellerReadPort>,
        command_port: Arc<dyn MarketplaceSellerCommandPort>,
    ) -> Self {
        Self {
            read_port,
            command_port,
            operational_read_port: None,
        }
    }

    pub fn with_operational_read_port(
        mut self,
        port: Arc<dyn crate::MarketplaceSellerOperationalReadPort>,
    ) -> Self {
        self.operational_read_port = Some(port);
        self
    }

    pub fn operational_read_port(
        &self,
    ) -> Option<Arc<dyn crate::MarketplaceSellerOperationalReadPort>> {
        self.operational_read_port.clone()
    }

    pub fn read_port(&self) -> &dyn MarketplaceSellerReadPort {
        self.read_port.as_ref()
    }

    pub fn command_port(&self) -> &dyn MarketplaceSellerCommandPort {
        self.command_port.as_ref()
    }

    pub fn shared_read_port(&self) -> Arc<dyn MarketplaceSellerReadPort> {
        self.read_port.clone()
    }
}
