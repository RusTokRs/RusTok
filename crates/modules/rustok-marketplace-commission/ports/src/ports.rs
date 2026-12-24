use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use std::sync::Arc;

use crate::dto::{
    AssessMarketplaceOrderCommissionsInput, AssessMarketplaceOrderCommissionsResponse,
    CreateMarketplaceCommissionRuleVersionInput,
    ListMarketplaceCommissionAssessmentsByOrderRequest,
    ListMarketplaceCommissionAssessmentsBySellerRequest, ListMarketplaceCommissionRulesRequest,
    MarketplaceCommissionAssessmentListResponse, MarketplaceCommissionAssessmentResponse,
    MarketplaceCommissionRuleListResponse, MarketplaceCommissionRuleResponse,
    ReadMarketplaceCommissionAssessmentRequest,
};

#[async_trait]
pub trait MarketplaceCommissionReadPort: Send + Sync {
    async fn read_assessment(
        &self,
        context: PortContext,
        request: ReadMarketplaceCommissionAssessmentRequest,
    ) -> Result<MarketplaceCommissionAssessmentResponse, PortError>;

    async fn list_assessments_by_order(
        &self,
        context: PortContext,
        request: ListMarketplaceCommissionAssessmentsByOrderRequest,
    ) -> Result<Vec<MarketplaceCommissionAssessmentResponse>, PortError>;

    async fn list_assessments_by_seller(
        &self,
        context: PortContext,
        request: ListMarketplaceCommissionAssessmentsBySellerRequest,
    ) -> Result<MarketplaceCommissionAssessmentListResponse, PortError>;

    async fn list_rules(
        &self,
        context: PortContext,
        request: ListMarketplaceCommissionRulesRequest,
    ) -> Result<MarketplaceCommissionRuleListResponse, PortError>;
}

#[async_trait]
pub trait MarketplaceCommissionCommandPort: Send + Sync {
    async fn create_rule_version(
        &self,
        context: PortContext,
        request: CreateMarketplaceCommissionRuleVersionInput,
    ) -> Result<MarketplaceCommissionRuleResponse, PortError>;

    async fn assess_order(
        &self,
        context: PortContext,
        request: AssessMarketplaceOrderCommissionsInput,
    ) -> Result<AssessMarketplaceOrderCommissionsResponse, PortError>;
}

/// Commission read and receipt-bound commands selected together at the composition root.
#[derive(Clone)]
pub struct MarketplaceCommissionRuntime {
    read: Arc<dyn MarketplaceCommissionReadPort>,
    command: Arc<dyn MarketplaceCommissionCommandPort>,
}
impl MarketplaceCommissionRuntime {
    pub fn new(
        read: Arc<dyn MarketplaceCommissionReadPort>,
        command: Arc<dyn MarketplaceCommissionCommandPort>,
    ) -> Self {
        Self { read, command }
    }
    pub fn read_port(&self) -> Arc<dyn MarketplaceCommissionReadPort> {
        self.read.clone()
    }
    pub fn command_port(&self) -> Arc<dyn MarketplaceCommissionCommandPort> {
        self.command.clone()
    }
}
