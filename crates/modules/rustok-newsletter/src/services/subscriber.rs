use crate::model::SubscriberStatus;
use chrono::{Duration, Utc};
use rustok_api::StorageScope;
use rustok_newsletter_ports::NewsletterApiError;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, DbErr,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect, SqlErr, TransactionTrait, sea_query::Expr,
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
        storage: StorageScope,
        input: SubscribeInput,
    ) -> NewsletterResult<SubscriberResponse> {
        let (subscriber, _) = self.start_subscription(storage, input).await?;
        Ok(subscriber)
    }

    /// Create a pending subscription and return its one-time token for a
    /// trusted delivery adapter. Never return or log the token on a public
    /// response. Only its digest is stored.
    #[instrument(skip(self, input), fields(storage = ?storage, subscriber_id))]
    pub async fn start_subscription(
        &self,
        storage: StorageScope,
        input: SubscribeInput,
    ) -> NewsletterResult<(SubscriberResponse, String)> {
        let email = input.email.trim().to_lowercase();
        if email.is_empty() || !email.contains('@') || email.len() > 255 {
            return Err(NewsletterError::validation("Invalid email address"));
        }
        validate_metadata(input.name.as_deref(), input.locale.as_deref())?;

        let now = Utc::now();
        let confirm_token = Uuid::new_v4().to_string();
        let row = subscriber::Model {
            id: Uuid::now_v7(),
            email: email.clone(),
            name: input.name,
            status: status_to_string(SubscriberStatus::Pending),
            locale: input.locale,
            confirm_token: Some(confirmation_digest(&confirm_token)),
            subscribed_at: now.into(),
            confirmed_at: None,
            unsubscribed_at: None,
            created_at: now.into(),
            updated_at: now.into(),
        };

        let id = row.id;
        let tx = self.db.begin().await?;
        if let Err(error) = storage.insert_on::<Subscriber>(&tx, [row]).await {
            tx.rollback().await?;
            if matches!(error.sql_err(), Some(SqlErr::UniqueConstraintViolation(_)))
                && storage
                    .rows::<Subscriber>()
                    .filter(subscriber::Column::Email.eq(&email))
                    .one(&self.db)
                    .await?
                    .is_some()
            {
                return Err(NewsletterError::DuplicateSubscriber(email));
            }
            return Err(error.into());
        }
        let saved = Self::find_subscriber_on(&tx, storage, id).await?;
        let response = self.to_response(saved)?;
        tx.commit().await?;
        tracing::Span::current().record("subscriber_id", tracing::field::display(id));
        Ok((response, confirm_token))
    }

    /// Confirm only a pending subscription in the bound storage. The token,
    /// deadline and state are checked in the same write that consumes it.
    #[instrument(skip(self, token), fields(storage = ?storage, subscriber_id = %subscriber_id))]
    pub async fn confirm(
        &self,
        storage: StorageScope,
        subscriber_id: Uuid,
        token: &str,
    ) -> NewsletterResult<()> {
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
            .filter(storage.predicate::<Subscriber>())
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
    #[instrument(skip(self), fields(storage = ?storage, subscriber_id = %subscriber_id))]
    pub async fn unsubscribe(
        &self,
        storage: StorageScope,
        subscriber_id: Uuid,
    ) -> NewsletterResult<()> {
        if subscriber_id.is_nil() {
            return Err(NewsletterError::validation("Subscriber ID must not be nil"));
        }
        let subscriber = Self::find_subscriber_on(&self.db, storage, subscriber_id).await?;
        let current = parse_status(&subscriber.status)?;

        if !SubscriberLifecycle::can_transition(current, SubscriberStatus::Unsubscribed) {
            return Err(NewsletterError::validation(format!(
                "Cannot unsubscribe subscriber in {:?} status",
                current
            )));
        }

        let expected_status = subscriber.status.clone();
        let now = Utc::now();
        let mut active_model: subscriber::ActiveModel = subscriber.into();
        active_model.status = Set("unsubscribed".to_string());
        active_model.unsubscribed_at = Set(Some(now.into()));
        active_model.updated_at = Set(now.into());
        Subscriber::update(active_model)
            .validate()?
            .filter(storage.predicate::<Subscriber>())
            .filter(subscriber::Column::Status.eq(expected_status))
            .exec_without_returning(&self.db)
            .await
            .map_err(|error| match error {
                DbErr::RecordNotUpdated => NewsletterError::conflict("Subscriber status changed"),
                other => other.into(),
            })?;

        Ok(())
    }

    /// Update subscriber metadata (name, locale).
    #[instrument(skip(self, input), fields(storage = ?storage, subscriber_id = %subscriber_id))]
    pub async fn update(
        &self,
        storage: StorageScope,
        subscriber_id: Uuid,
        input: UpdateSubscriberInput,
    ) -> NewsletterResult<SubscriberResponse> {
        if subscriber_id.is_nil() {
            return Err(NewsletterError::validation("Subscriber ID must not be nil"));
        }
        validate_metadata(input.name.as_deref(), input.locale.as_deref())?;
        let mut active_model = subscriber::ActiveModel {
            id: Set(subscriber_id),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        };
        if let Some(name) = input.name {
            active_model.name = Set(Some(name));
        }
        if let Some(locale) = input.locale {
            active_model.locale = Set(Some(locale));
        }
        let update = Subscriber::update(active_model)
            .validate()?
            .filter(storage.predicate::<Subscriber>());
        let write_error = |error| match error {
            DbErr::RecordNotUpdated => {
                NewsletterError::not_found(format!("subscriber {subscriber_id}"))
            }
            other => NewsletterError::from(other),
        };
        if self.db.support_returning() {
            return self.to_response(update.exec(&self.db).await.map_err(write_error)?);
        }
        let tx = self.db.begin().await?;
        update
            .exec_without_returning(&tx)
            .await
            .map_err(write_error)?;
        let updated = Self::find_subscriber_on(&tx, storage, subscriber_id).await?;
        let response = self.to_response(updated)?;
        tx.commit().await?;
        Ok(response)
    }

    /// List subscribers with pagination and filtering.
    pub async fn list(
        &self,
        storage: StorageScope,
        query: SubscriberListQuery,
    ) -> NewsletterResult<SubscriberListResponse> {
        use sea_orm::PaginatorTrait;

        let page = query.page.unwrap_or(1).max(1);
        let per_page = query.per_page.unwrap_or(25).clamp(1, 100);

        let offset = super::page_offset(page, per_page)?;
        let mut find = storage.rows::<Subscriber>();

        if let Some(status) = query.status {
            find = find.filter(subscriber::Column::Status.eq(status_to_string(status)));
        }

        if let Some(search) = &query.search {
            let search = search.trim();
            if !search.is_empty() {
                let search_clipped = &search[..search.floor_char_boundary(255)];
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
            .order_by_desc(subscriber::Column::Id)
            .offset(Some(offset))
            .limit(Some(per_page))
            .all(&self.db)
            .await?
            .into_iter()
            .map(|s| {
                Ok(SubscriberSummary {
                    id: s.id,
                    email: s.email,
                    name: s.name,
                    status: parse_status(&s.status)?,
                    subscribed_at: s.subscribed_at.into(),
                })
            })
            .collect::<NewsletterResult<_>>()?;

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
        storage: StorageScope,
        subscriber_id: Uuid,
    ) -> NewsletterResult<SubscriberResponse> {
        if subscriber_id.is_nil() {
            return Err(NewsletterError::validation("Subscriber ID must not be nil"));
        }
        let subscriber = Self::find_subscriber_on(&self.db, storage, subscriber_id).await?;
        self.to_response(subscriber)
    }

    /// Find a subscriber by email within the bound storage.
    pub async fn find_by_email(
        &self,
        storage: StorageScope,
        email: &str,
    ) -> NewsletterResult<Option<SubscriberResponse>> {
        let email = email.trim().to_lowercase();
        let subscriber = storage
            .rows::<Subscriber>()
            .filter(subscriber::Column::Email.eq(&email))
            .one(&self.db)
            .await?;
        subscriber.map(|s| self.to_response(s)).transpose()
    }

    /// Delete a subscriber permanently.
    #[instrument(skip(self), fields(storage = ?storage, subscriber_id = %subscriber_id))]
    pub async fn delete(&self, storage: StorageScope, subscriber_id: Uuid) -> NewsletterResult<()> {
        if subscriber_id.is_nil() {
            return Err(NewsletterError::validation("Subscriber ID must not be nil"));
        }
        use crate::entities::subscription;

        let tx = self.db.begin().await?;
        let deleted = Subscriber::delete_by_id(subscriber_id)
            .filter(storage.predicate::<Subscriber>())
            .exec(&tx)
            .await?;
        if deleted.rows_affected == 0 {
            tx.rollback().await?;
            return Err(NewsletterError::not_found(format!(
                "subscriber {subscriber_id}"
            )));
        }
        storage
            .delete_links_on::<subscription::Entity>(
                &tx,
                subscription::Column::SubscriberId,
                subscriber_id,
            )
            .await?;
        tx.commit().await?;
        Ok(())
    }

    // --- private helpers ---

    async fn find_subscriber_on(
        db: &impl ConnectionTrait,
        storage: StorageScope,
        subscriber_id: Uuid,
    ) -> NewsletterResult<subscriber::Model> {
        if subscriber_id.is_nil() {
            return Err(NewsletterError::validation("Subscriber ID must not be nil"));
        }
        Subscriber::find_by_id(subscriber_id)
            .filter(storage.predicate::<Subscriber>())
            .one(db)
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

fn validate_metadata(name: Option<&str>, locale: Option<&str>) -> NewsletterResult<()> {
    // Use the stored values and PostgreSQL column limits on both backends.
    if name.is_some_and(|name| name.chars().nth(255).is_some()) {
        return Err(NewsletterError::validation("Name exceeds 255 characters"));
    }
    if locale.is_some_and(|locale| locale.chars().nth(16).is_some()) {
        return Err(NewsletterError::validation("Locale exceeds 16 characters"));
    }
    Ok(())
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
