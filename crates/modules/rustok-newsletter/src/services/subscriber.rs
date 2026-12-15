use crate::model::SubscriberStatus;
use chrono::{Duration, Utc};
use rustok_newsletter_ports::NewsletterApiError;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, Condition, DatabaseConnection, EntityTrait,
    ModelTrait, QueryFilter, QueryOrder, QuerySelect, sea_query::Expr,
};
use sha2::{Digest, Sha256};
use tracing::instrument;
use uuid::Uuid;

use crate::domain::SubscriberLifecycle;
use crate::dto::{
    SubscribeInput, SubscriberListQuery, SubscriberListResponse, SubscriberResponse,
    SubscriberSummary, UpdateSubscriberInput,
};
use crate::entities::subscriber::{self, Entity as Subscriber};
use crate::error::{NewsletterError, NewsletterResult};

/// Application service for newsletter subscriber management.
pub struct SubscriberService {
    db: DatabaseConnection,
}

impl SubscriberService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Subscribe a new email address without exposing its confirmation secret.
    pub async fn subscribe(
        &self,
        tenant_id: Uuid,
        input: SubscribeInput,
    ) -> NewsletterResult<SubscriberResponse> {
        let (subscriber, _) = self.start_subscription(tenant_id, input).await?;
        Ok(subscriber)
    }

    /// Create a pending subscription and return its one-time token for a
    /// trusted delivery adapter. Never return or log the token on a public
    /// response. Only its digest is stored.
    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, subscriber_id))]
    pub async fn start_subscription(
        &self,
        tenant_id: Uuid,
        input: SubscribeInput,
    ) -> NewsletterResult<(SubscriberResponse, String)> {
        if tenant_id.is_nil() {
            return Err(NewsletterError::validation("Tenant ID must not be nil"));
        }
        let email = input.email.trim().to_lowercase();
        if email.is_empty() || !email.contains('@') || email.len() > 255 {
            return Err(NewsletterError::validation("Invalid email address"));
        }
        if input
            .name
            .as_ref()
            .is_some_and(|name| name.trim().len() > 255)
        {
            return Err(NewsletterError::validation("Name exceeds 255 characters"));
        }
        if input
            .locale
            .as_ref()
            .is_some_and(|locale| locale.trim().len() > 35)
        {
            return Err(NewsletterError::validation("Locale exceeds 35 characters"));
        }

        // Check for existing subscriber
        let existing = Subscriber::find()
            .filter(subscriber::Column::TenantId.eq(tenant_id))
            .filter(subscriber::Column::Email.eq(&email))
            .one(&self.db)
            .await?;

        if existing.is_some() {
            return Err(NewsletterError::DuplicateSubscriber(email));
        }

        let now = Utc::now();
        let confirm_token = Uuid::new_v4().to_string();

        let model = subscriber::ActiveModel {
            id: Set(Uuid::now_v7()),
            tenant_id: Set(tenant_id),
            email: Set(email.clone()),
            name: Set(input.name),
            status: Set("pending".to_string()),
            locale: Set(input.locale),
            confirm_token: Set(Some(confirmation_digest(&confirm_token))),
            subscribed_at: Set(now.into()),
            confirmed_at: Set(None),
            unsubscribed_at: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        };

        let result = model.insert(&self.db).await?;
        tracing::Span::current().record("subscriber_id", tracing::field::display(result.id));

        Ok((
            SubscriberResponse {
                id: result.id,
                email: result.email,
                name: result.name,
                status: SubscriberStatus::Pending,
                locale: result.locale,
                subscribed_at: result.subscribed_at.into(),
                confirmed_at: None,
                unsubscribed_at: None,
            },
            confirm_token,
        ))
    }

    /// Confirm only a pending subscription in the resolved tenant. The token,
    /// deadline and state are checked in the same write that consumes it.
    #[instrument(skip(self, token), fields(tenant_id = %tenant_id, subscriber_id = %subscriber_id))]
    pub async fn confirm(
        &self,
        tenant_id: Uuid,
        subscriber_id: Uuid,
        token: &str,
    ) -> NewsletterResult<()> {
        if tenant_id.is_nil() {
            return Err(NewsletterError::validation("Tenant ID must not be nil"));
        }
        if subscriber_id.is_nil() || token.len() != 36 {
            return Err(NewsletterError::InvalidConfirmation);
        }
        let token = Uuid::parse_str(token)
            .ok()
            .filter(|value| value.get_version() == Some(uuid::Version::Random))
            .ok_or(NewsletterError::InvalidConfirmation)?;
        let now = Utc::now();
        let result = Subscriber::update_many()
            .col_expr(
                subscriber::Column::Status,
                Expr::value(status_to_string(SubscriberStatus::Active)),
            )
            .col_expr(
                subscriber::Column::ConfirmedAt,
                Expr::value(now.fixed_offset()),
            )
            .col_expr(
                subscriber::Column::UpdatedAt,
                Expr::value(now.fixed_offset()),
            )
            .col_expr(
                subscriber::Column::ConfirmToken,
                Expr::value(Option::<String>::None),
            )
            .filter(subscriber::Column::TenantId.eq(tenant_id))
            .filter(subscriber::Column::Id.eq(subscriber_id))
            .filter(subscriber::Column::Status.eq(status_to_string(SubscriberStatus::Pending)))
            .filter(subscriber::Column::ConfirmToken.eq(confirmation_digest(&token.to_string())))
            .filter(subscriber::Column::SubscribedAt.gt((now - Duration::hours(24)).fixed_offset()))
            .exec(&self.db)
            .await?;
        if result.rows_affected != 1 {
            return Err(NewsletterError::InvalidConfirmation);
        }
        Ok(())
    }

    /// Unsubscribe an active or pending subscriber.
    #[instrument(skip(self), fields(tenant_id = %tenant_id, subscriber_id = %subscriber_id))]
    pub async fn unsubscribe(&self, tenant_id: Uuid, subscriber_id: Uuid) -> NewsletterResult<()> {
        if tenant_id.is_nil() {
            return Err(NewsletterError::validation("Tenant ID must not be nil"));
        }
        if subscriber_id.is_nil() {
            return Err(NewsletterError::validation("Subscriber ID must not be nil"));
        }
        let subscriber = self.find_subscriber(tenant_id, subscriber_id).await?;
        let current = parse_status(&subscriber.status)?;

        if !SubscriberLifecycle::can_transition(current, SubscriberStatus::Unsubscribed) {
            return Err(NewsletterError::validation(format!(
                "Cannot unsubscribe subscriber in {:?} status",
                current
            )));
        }

        let now = Utc::now();
        let mut active_model: subscriber::ActiveModel = subscriber.into();
        active_model.status = Set("unsubscribed".to_string());
        active_model.unsubscribed_at = Set(Some(now.into()));
        active_model.updated_at = Set(now.into());
        active_model.update(&self.db).await?;

        Ok(())
    }

    /// Update subscriber metadata (name, locale).
    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, subscriber_id = %subscriber_id))]
    pub async fn update(
        &self,
        tenant_id: Uuid,
        subscriber_id: Uuid,
        input: UpdateSubscriberInput,
    ) -> NewsletterResult<SubscriberResponse> {
        if tenant_id.is_nil() {
            return Err(NewsletterError::validation("Tenant ID must not be nil"));
        }
        if subscriber_id.is_nil() {
            return Err(NewsletterError::validation("Subscriber ID must not be nil"));
        }
        if input
            .name
            .as_ref()
            .is_some_and(|name| name.trim().len() > 255)
        {
            return Err(NewsletterError::validation("Name exceeds 255 characters"));
        }
        if input
            .locale
            .as_ref()
            .is_some_and(|locale| locale.trim().len() > 35)
        {
            return Err(NewsletterError::validation("Locale exceeds 35 characters"));
        }
        let subscriber = self.find_subscriber(tenant_id, subscriber_id).await?;
        let now = Utc::now();

        let mut active_model: subscriber::ActiveModel = subscriber.clone().into();
        if let Some(name) = input.name {
            active_model.name = Set(Some(name));
        }
        if let Some(locale) = input.locale {
            active_model.locale = Set(Some(locale));
        }
        active_model.updated_at = Set(now.into());
        let result = active_model.update(&self.db).await?;

        self.to_response(result)
    }

    /// List subscribers with pagination and filtering.
    pub async fn list(
        &self,
        tenant_id: Uuid,
        query: SubscriberListQuery,
    ) -> NewsletterResult<SubscriberListResponse> {
        use sea_orm::PaginatorTrait;

        if tenant_id.is_nil() {
            return Err(NewsletterError::validation("Tenant ID must not be nil"));
        }

        let page = query.page.unwrap_or(1).max(1);
        let per_page = query.per_page.unwrap_or(25).clamp(1, 100);

        let mut find = Subscriber::find().filter(subscriber::Column::TenantId.eq(tenant_id));

        if let Some(status) = query.status {
            find = find.filter(subscriber::Column::Status.eq(status_to_string(status)));
        }

        if let Some(search) = &query.search {
            let search = search.trim();
            if !search.is_empty() {
                let search_clipped = &search[..search.len().min(255)];
                let search_pattern = format!("%{}%", search_clipped);
                find = find.filter(
                    Condition::any()
                        .add(subscriber::Column::Email.like(&search_pattern))
                        .add(subscriber::Column::Name.like(&search_pattern)),
                );
            }
        }

        let total = find.clone().count(&self.db).await?;

        let items: Vec<SubscriberSummary> = find
            .order_by_desc(subscriber::Column::SubscribedAt)
            .offset(Some((page - 1) * per_page))
            .limit(Some(per_page))
            .all(&self.db)
            .await?
            .into_iter()
            .map(|s| SubscriberSummary {
                id: s.id,
                email: s.email,
                name: s.name,
                status: parse_status(&s.status).unwrap_or(SubscriberStatus::Pending),
                subscribed_at: s.subscribed_at.into(),
            })
            .collect();

        Ok(SubscriberListResponse {
            items,
            total,
            page,
            per_page,
        })
    }

    /// Get a single subscriber by ID.
    pub async fn get(
        &self,
        tenant_id: Uuid,
        subscriber_id: Uuid,
    ) -> NewsletterResult<SubscriberResponse> {
        if tenant_id.is_nil() {
            return Err(NewsletterError::validation("Tenant ID must not be nil"));
        }
        if subscriber_id.is_nil() {
            return Err(NewsletterError::validation("Subscriber ID must not be nil"));
        }
        let subscriber = self.find_subscriber(tenant_id, subscriber_id).await?;
        self.to_response(subscriber)
    }

    /// Find a subscriber by email within a tenant.
    pub async fn find_by_email(
        &self,
        tenant_id: Uuid,
        email: &str,
    ) -> NewsletterResult<Option<SubscriberResponse>> {
        if tenant_id.is_nil() {
            return Err(NewsletterError::validation("Tenant ID must not be nil"));
        }
        let email = email.trim().to_lowercase();
        let subscriber = Subscriber::find()
            .filter(subscriber::Column::TenantId.eq(tenant_id))
            .filter(subscriber::Column::Email.eq(&email))
            .one(&self.db)
            .await?;
        subscriber.map(|s| self.to_response(s)).transpose()
    }

    /// Delete a subscriber permanently.
    #[instrument(skip(self), fields(tenant_id = %tenant_id, subscriber_id = %subscriber_id))]
    pub async fn delete(&self, tenant_id: Uuid, subscriber_id: Uuid) -> NewsletterResult<()> {
        if tenant_id.is_nil() {
            return Err(NewsletterError::validation("Tenant ID must not be nil"));
        }
        if subscriber_id.is_nil() {
            return Err(NewsletterError::validation("Subscriber ID must not be nil"));
        }
        let subscriber = self.find_subscriber(tenant_id, subscriber_id).await?;
        subscriber.delete(&self.db).await?;
        Ok(())
    }

    // --- private helpers ---

    async fn find_subscriber(
        &self,
        tenant_id: Uuid,
        subscriber_id: Uuid,
    ) -> NewsletterResult<subscriber::Model> {
        if tenant_id.is_nil() || subscriber_id.is_nil() {
            return Err(NewsletterError::validation(
                "Tenant ID and Subscriber ID must not be nil",
            ));
        }
        Subscriber::find_by_id(subscriber_id)
            .filter(subscriber::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or_else(|| NewsletterError::not_found(format!("subscriber {subscriber_id}")))
    }

    fn to_response(&self, model: subscriber::Model) -> NewsletterResult<SubscriberResponse> {
        Ok(SubscriberResponse {
            id: model.id,
            email: model.email,
            name: model.name,
            status: parse_status(&model.status)?,
            locale: model.locale,
            subscribed_at: model.subscribed_at.into(),
            confirmed_at: model.confirmed_at.map(Into::into),
            unsubscribed_at: model.unsubscribed_at.map(Into::into),
        })
    }
}

fn parse_status(value: &str) -> NewsletterResult<SubscriberStatus> {
    value
        .parse()
        .map_err(|e: NewsletterApiError| NewsletterError::validation(e.to_string()))
}

fn status_to_string(status: SubscriberStatus) -> String {
    status.as_str().to_string()
}

fn confirmation_digest(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}
