use std::{collections::HashSet, sync::Arc};

use rustok_api::{PortCallPolicy, PortContext, PortError};
use rustok_marketplace_payout_ports::{
    ListMarketplaceSellerPayoutsRequest, MAX_PAYOUTS_PER_PAGE, MarketplacePayoutListResponse,
    MarketplacePayoutReadPort, MarketplacePayoutResponse, ReadMarketplacePayoutRequest,
    validate_payout_response,
};
use uuid::Uuid;

/// Marketplace family consumer over payout-owned read projections.
/// The family root never imports payout entities or database connections.
pub struct MarketplacePayoutDirectoryService {
    payout_reader: Arc<dyn MarketplacePayoutReadPort>,
}

impl MarketplacePayoutDirectoryService {
    pub fn new(payout_reader: Arc<dyn MarketplacePayoutReadPort>) -> Self {
        Self { payout_reader }
    }

    pub async fn read_payout(
        &self,
        context: PortContext,
        payout_id: Uuid,
    ) -> Result<MarketplacePayoutResponse, PortError> {
        if payout_id.is_nil() {
            return Err(PortError::validation(
                "marketplace.payout.payout_id",
                "payout_id must not be nil",
            ));
        }
        let tenant = tenant(&context)?;
        let response = self
            .payout_reader
            .read_payout(context, ReadMarketplacePayoutRequest { payout_id })
            .await?;
        validate_payout_response(tenant, &response)?;
        if response.id != payout_id {
            return Err(invalid_projection());
        }
        Ok(response)
    }

    pub async fn list_seller_payouts(
        &self,
        context: PortContext,
        mut request: ListMarketplaceSellerPayoutsRequest,
    ) -> Result<MarketplacePayoutListResponse, PortError> {
        if request.seller_id.is_nil() {
            return Err(PortError::validation(
                "marketplace.payout.seller_id",
                "seller_id must not be nil",
            ));
        }
        let tenant = tenant(&context)?;
        if let Some(currency) = request.currency_code.as_mut() {
            *currency = currency.trim().to_ascii_uppercase();
            if currency.len() != 3 || !currency.bytes().all(|b| b.is_ascii_uppercase()) {
                return Err(PortError::validation(
                    "marketplace.payout.currency_code",
                    "currency_code must contain exactly three ASCII letters",
                ));
            }
        }
        request.page = request.page.max(1);
        request.per_page = request.per_page.clamp(1, MAX_PAYOUTS_PER_PAGE);
        let response = self
            .payout_reader
            .list_seller_payouts(context, request.clone())
            .await?;
        if response.page != request.page
            || response.per_page != request.per_page
            || response.items.len() as u64 > request.per_page
            || response.items.len() as u64 > response.total
        {
            return Err(invalid_projection());
        }
        let mut payouts = HashSet::new();
        let mut assigned = HashSet::new();
        for row in &response.items {
            validate_payout_response(tenant, row)?;
            if row.seller_id != request.seller_id
                || !payouts.insert(row.id)
                || request
                    .currency_code
                    .as_ref()
                    .is_some_and(|currency| currency != &row.currency_code)
                || request.status.is_some_and(|status| status != row.status)
                || row
                    .items
                    .iter()
                    .any(|item| !assigned.insert(item.ledger_entry_id))
            {
                return Err(invalid_projection());
            }
        }
        Ok(response)
    }
}

fn tenant(context: &PortContext) -> Result<Uuid, PortError> {
    context.require_policy(PortCallPolicy::read())?;
    Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "marketplace.payout.tenant_id",
                "tenant_id must be a non-nil UUID",
            )
        })
}

fn invalid_projection() -> PortError {
    PortError::invariant_violation(
        "marketplace.payout.projection_unverified",
        "Selected payout projection does not match its request",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use chrono::Utc;
    use rustok_api::PortActor;
    use rustok_marketplace_payout_ports::{MarketplacePayoutItemResponse, MarketplacePayoutStatus};

    struct Selected(MarketplacePayoutResponse);
    #[async_trait]
    impl MarketplacePayoutReadPort for Selected {
        async fn read_payout(
            &self,
            _: PortContext,
            _: ReadMarketplacePayoutRequest,
        ) -> Result<MarketplacePayoutResponse, PortError> {
            Ok(self.0.clone())
        }
        async fn list_seller_payouts(
            &self,
            _: PortContext,
            request: ListMarketplaceSellerPayoutsRequest,
        ) -> Result<MarketplacePayoutListResponse, PortError> {
            Ok(MarketplacePayoutListResponse {
                items: vec![self.0.clone()],
                total: 1,
                page: request.page,
                per_page: request.per_page,
            })
        }
    }

    #[tokio::test]
    async fn directory_refuses_substituted_payout_scope_and_items() {
        let tenant = Uuid::new_v4();
        let seller = Uuid::new_v4();
        let id = Uuid::new_v4();
        let now = Utc::now().fixed_offset();
        let row = MarketplacePayoutResponse {
            id,
            tenant_id: tenant,
            seller_id: seller,
            currency_code: "USD".into(),
            total_amount: 1000,
            status: MarketplacePayoutStatus::Scheduled,
            scheduled_for: now,
            destination_reference: None,
            external_reference: None,
            failure_code: None,
            metadata: serde_json::json!({}),
            created_at: now,
            updated_at: now,
            paid_at: None,
            items: vec![MarketplacePayoutItemResponse {
                id: Uuid::new_v4(),
                tenant_id: tenant,
                payout_id: id,
                ledger_entry_id: Uuid::new_v4(),
                amount: 1000,
                created_at: now,
            }],
        };
        let ctx = || {
            PortContext::new(
                tenant.to_string(),
                PortActor::user(Uuid::new_v4().to_string()),
                "en",
                "payout-directory",
            )
            .with_deadline(std::time::Duration::from_secs(2))
        };
        let list = ListMarketplaceSellerPayoutsRequest {
            seller_id: seller,
            currency_code: Some("usd".into()),
            status: Some(MarketplacePayoutStatus::Scheduled),
            page: 1,
            per_page: 20,
        };
        let good = MarketplacePayoutDirectoryService::new(Arc::new(Selected(row.clone())));
        assert_eq!(good.read_payout(ctx(), id).await.unwrap(), row);
        assert_eq!(
            good.list_seller_payouts(ctx(), list.clone())
                .await
                .unwrap()
                .items,
            vec![row.clone()]
        );
        let mut wrong_tenant = row.clone();
        wrong_tenant.tenant_id = Uuid::new_v4();
        let mut wrong_item = row.clone();
        wrong_item.items[0].payout_id = Uuid::new_v4();
        let mut wrong_total = row.clone();
        wrong_total.items[0].amount = 999;
        let mut duplicate = row.clone();
        duplicate.items.push(duplicate.items[0].clone());
        duplicate.total_amount = 2000;
        for bad in [wrong_tenant, wrong_item, wrong_total, duplicate] {
            let service = MarketplacePayoutDirectoryService::new(Arc::new(Selected(bad)));
            assert!(service.read_payout(ctx(), id).await.is_err());
            assert!(
                service
                    .list_seller_payouts(ctx(), list.clone())
                    .await
                    .is_err()
            );
        }
        let mut other = row.clone();
        other.seller_id = Uuid::new_v4();
        assert!(
            MarketplacePayoutDirectoryService::new(Arc::new(Selected(other)))
                .list_seller_payouts(ctx(), list)
                .await
                .is_err()
        );
        assert!(good.read_payout(ctx(), Uuid::new_v4()).await.is_err());
    }
}
