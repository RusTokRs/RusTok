use async_graphql::*;
use uuid::Uuid;

use crate::NewsletterGraphqlRuntimeData;
use crate::dto::{CampaignListQuery, SubscriberListQuery};
use crate::graphql::types::*;
use crate::services::{CampaignService, SubscriberService};

/// Newsletter GraphQL queries.
#[derive(Default)]
pub struct NewsletterQuery;

#[Object]
impl NewsletterQuery {
    /// Get a subscriber by ID.
    async fn newsletter_subscriber(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        #[graphql(name = "tenantId")] binding_hint: Option<Uuid>,
    ) -> Result<GqlSubscriber> {
        let runtime = ctx.data::<std::sync::Arc<NewsletterGraphqlRuntimeData>>()?;
        let storage = super::require_newsletter_admin(
            ctx,
            binding_hint,
            &[rustok_api::Permission::NEWSLETTER_READ],
        )
        .await?;
        if id.is_nil() {
            return Err(Error::new("id must not be nil"));
        }

        let service = SubscriberService::new(runtime.db.clone());
        let response = service
            .get(storage, id)
            .await
            .map_err(super::public_error)?;

        Ok(response.into())
    }

    /// List subscribers with pagination.
    async fn newsletter_subscribers(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "tenantId")] binding_hint: Option<Uuid>,
        page: Option<i64>,
        per_page: Option<i64>,
        status: Option<GqlSubscriberStatus>,
        search: Option<String>,
    ) -> Result<GqlSubscriberList> {
        let runtime = ctx.data::<std::sync::Arc<NewsletterGraphqlRuntimeData>>()?;
        let storage = super::require_newsletter_admin(
            ctx,
            binding_hint,
            &[rustok_api::Permission::NEWSLETTER_LIST],
        )
        .await?;

        let query = SubscriberListQuery {
            page: page.filter(|&p| p > 0).map(|p| p as u64),
            per_page: per_page.filter(|&p| p > 0).map(|p| p as u64),
            status: status.map(Into::into),
            search,
        };

        let service = SubscriberService::new(runtime.db.clone());
        let response = service
            .list(storage, query)
            .await
            .map_err(super::public_error)?;

        Ok(GqlSubscriberList {
            items: response.items.into_iter().map(Into::into).collect(),
            total: response.total as i64,
            page: response.page as i64,
            per_page: response.per_page as i64,
        })
    }

    /// Get a campaign by ID.
    async fn newsletter_campaign(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        #[graphql(name = "tenantId")] binding_hint: Option<Uuid>,
    ) -> Result<GqlCampaign> {
        let runtime = ctx.data::<std::sync::Arc<NewsletterGraphqlRuntimeData>>()?;
        let storage = super::require_newsletter_admin(
            ctx,
            binding_hint,
            &[rustok_api::Permission::NEWSLETTER_READ],
        )
        .await?;
        if id.is_nil() {
            return Err(Error::new("id must not be nil"));
        }

        let service = CampaignService::new(runtime.db.clone());
        let response = service
            .get(storage, id)
            .await
            .map_err(super::public_error)?;

        Ok(response.into())
    }

    /// List campaigns with pagination.
    async fn newsletter_campaigns(
        &self,
        ctx: &Context<'_>,
        #[graphql(name = "tenantId")] binding_hint: Option<Uuid>,
        page: Option<i64>,
        per_page: Option<i64>,
        status: Option<GqlCampaignStatus>,
    ) -> Result<GqlCampaignList> {
        let runtime = ctx.data::<std::sync::Arc<NewsletterGraphqlRuntimeData>>()?;
        let storage = super::require_newsletter_admin(
            ctx,
            binding_hint,
            &[rustok_api::Permission::NEWSLETTER_LIST],
        )
        .await?;

        let query = CampaignListQuery {
            page: page.filter(|&p| p > 0).map(|p| p as u64),
            per_page: per_page.filter(|&p| p > 0).map(|p| p as u64),
            status: status.map(Into::into),
        };

        let service = CampaignService::new(runtime.db.clone());
        let response = service
            .list(storage, query)
            .await
            .map_err(super::public_error)?;

        Ok(GqlCampaignList {
            items: response.items.into_iter().map(Into::into).collect(),
            total: response.total as i64,
            page: response.page as i64,
            per_page: response.per_page as i64,
        })
    }
}
