use crate::model::CampaignStatus;
use chrono::Utc;
use rustok_api::{StorageScope, bound_table::begin_storage_write};
use rustok_newsletter_ports::{ContentSourceSlug, NewsletterApiError};
use sea_orm::{
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect, TransactionTrait,
    sea_query::{Expr, Func},
};
use std::collections::HashSet;
use tracing::instrument;
use uuid::Uuid;

use crate::domain::CampaignLifecycle;
use crate::dto::{
    CampaignListQuery, CampaignListResponse, CampaignResponse, CampaignSummary,
    CreateCampaignInput, ScheduleCampaignInput, UpdateCampaignInput,
};
use crate::entities::campaign::{self, Entity as Campaign};
use crate::error::{NewsletterError, NewsletterResult};

/// Application service for newsletter campaign lifecycle management.
pub struct CampaignService {
    db: DatabaseConnection,
}

impl CampaignService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Create a new draft campaign.
    #[instrument(skip(self, input), fields(storage = ?storage, campaign_id))]
    pub async fn create(
        &self,
        storage: StorageScope,
        input: CreateCampaignInput,
    ) -> NewsletterResult<CampaignResponse> {
        let draft = Self::prepare_draft(input)?;
        let id = draft.id;
        let tx = self.db.begin().await?;
        storage.insert_on::<Campaign>(&tx, [draft]).await?;
        let response = self.to_response(Self::find_campaign_on(&tx, storage, id).await?)?;
        tx.commit().await?;
        tracing::Span::current().record("campaign_id", tracing::field::display(id));
        Ok(response)
    }

    pub(crate) fn prepare_draft(input: CreateCampaignInput) -> NewsletterResult<campaign::Model> {
        validate_campaign_input(&input.title, &input.subject)?;
        Self::parse_content_sources(&input.content_sources)?;
        validate_preheader(input.preheader.as_deref())?;
        if input
            .segment_id
            .is_some_and(|segment_id| segment_id.is_nil())
        {
            return Err(NewsletterError::validation("Segment ID must not be nil"));
        }

        let now = Utc::now();
        let content_sources: Vec<String> = input.content_sources;

        Ok(campaign::Model {
            id: Uuid::now_v7(),
            title: input.title,
            subject: input.subject,
            preheader: input.preheader,
            status: "draft".to_string(),
            content_sources: serde_json::to_value(&content_sources).map_err(|e| {
                NewsletterError::validation(format!("failed to serialize content sources: {e}"))
            })?,
            segment_id: input.segment_id,
            scheduled_at: None,
            sent_at: None,
            created_by: None,
            created_at: now.into(),
            updated_at: now.into(),
        })
    }

    /// Update a draft campaign.
    #[instrument(skip(self, input), fields(storage = ?storage, campaign_id = %campaign_id))]
    pub async fn update(
        &self,
        storage: StorageScope,
        campaign_id: Uuid,
        input: UpdateCampaignInput,
    ) -> NewsletterResult<CampaignResponse> {
        if campaign_id.is_nil() {
            return Err(NewsletterError::validation("Campaign ID must not be nil"));
        }
        let campaign = self.find_campaign(storage, campaign_id).await?;
        let status = parse_status(&campaign.status)?;

        if !CampaignLifecycle::is_editable(status) {
            return Err(NewsletterError::invalid_campaign_status(
                format!("{:?}", status),
                "Draft",
            ));
        }

        let now = Utc::now();
        let expected_status = campaign.status.clone();
        let mut active_model: campaign::ActiveModel = campaign.into();

        if let Some(title) = input.title {
            if title.trim().is_empty() {
                return Err(NewsletterError::validation("Title cannot be empty"));
            }
            if title.len() > 512 {
                return Err(NewsletterError::validation("Title exceeds 512 characters"));
            }
            active_model.title = Set(title);
        }
        if let Some(subject) = input.subject {
            if subject.trim().is_empty() {
                return Err(NewsletterError::validation("Subject cannot be empty"));
            }
            if subject.len() > 512 {
                return Err(NewsletterError::validation(
                    "Subject exceeds 512 characters",
                ));
            }
            active_model.subject = Set(subject);
        }
        if let Some(preheader) = input.preheader {
            validate_preheader(Some(&preheader))?;
            active_model.preheader = Set(Some(preheader));
        }
        if let Some(sources) = input.content_sources {
            Self::parse_content_sources(&sources)?;
            active_model.content_sources = Set(serde_json::to_value(&sources).map_err(|e| {
                NewsletterError::validation(format!("failed to serialize content sources: {e}"))
            })?);
        }
        if let Some(segment_id) = input.segment_id {
            if segment_id.is_nil() {
                return Err(NewsletterError::validation("Segment ID must not be nil"));
            }
            active_model.segment_id = Set(Some(segment_id));
        }

        active_model.updated_at = Set(now.into());
        self.save_in_status(storage, expected_status, active_model)
            .await
    }

    /// One source-list rule for campaign writes and execution, in input order.
    /// Availability is checked separately when the host executes a preview.
    pub(crate) fn parse_content_sources(
        sources: &[String],
    ) -> NewsletterResult<Vec<ContentSourceSlug>> {
        if sources.len() > 50 {
            return Err(NewsletterError::validation(
                "Cannot have more than 50 content sources",
            ));
        }
        let mut seen = HashSet::with_capacity(sources.len());
        sources
            .iter()
            .enumerate()
            .map(|(index, raw)| {
                let slug = ContentSourceSlug::new(raw).map_err(|_| {
                    NewsletterError::validation(format!(
                        "Invalid content source slug at position {}",
                        index + 1,
                    ))
                })?;
                if !seen.insert(raw.as_str()) {
                    return Err(NewsletterError::validation(format!(
                        "Content source `{slug}` is listed more than once",
                    )));
                }
                Ok(slug)
            })
            .collect()
    }

    /// Schedule a draft campaign for delivery.
    #[instrument(skip(self, input), fields(storage = ?storage, campaign_id = %campaign_id))]
    pub async fn schedule(
        &self,
        storage: StorageScope,
        campaign_id: Uuid,
        input: ScheduleCampaignInput,
    ) -> NewsletterResult<CampaignResponse> {
        let tx = begin_storage_write(&self.db).await?;
        let response = self.schedule_in(&tx, storage, campaign_id, input).await?;
        tx.commit().await?;
        Ok(response)
    }

    pub(crate) async fn schedule_in(
        &self,
        tx: &DatabaseTransaction,
        storage: StorageScope,
        campaign_id: Uuid,
        input: ScheduleCampaignInput,
    ) -> NewsletterResult<CampaignResponse> {
        if campaign_id.is_nil() {
            return Err(NewsletterError::validation("Campaign ID must not be nil"));
        }
        let campaign = Self::find_campaign_on(tx, storage, campaign_id).await?;
        let status = parse_status(&campaign.status)?;

        if !CampaignLifecycle::can_transition(status, CampaignStatus::Scheduled) {
            return Err(NewsletterError::invalid_campaign_status(
                format!("{:?}", status),
                "Draft (for scheduling)",
            ));
        }

        if input.scheduled_at <= Utc::now() {
            return Err(NewsletterError::validation(
                "scheduled_at must be in the future",
            ));
        }

        // Check persisted inputs before changing lifecycle state. Older drafts
        // can predate the source-list rules enforced on current edits.
        Self::parse_content_sources(&stored_content_sources(&campaign)?)?;

        let now = Utc::now();
        let expected_status = campaign.status.clone();
        let expected_sources = campaign.content_sources.clone();
        let mut active_model: campaign::ActiveModel = campaign.into();
        active_model.status = Set("scheduled".to_string());
        active_model.scheduled_at = Set(Some(input.scheduled_at.into()));
        active_model.updated_at = Set(now.into());
        self.save_in_status_on(
            tx,
            storage,
            expected_status,
            active_model,
            Some(&expected_sources),
        )
        .await
    }

    /// Cancel a draft or scheduled campaign.
    #[instrument(skip(self), fields(storage = ?storage, campaign_id = %campaign_id))]
    pub async fn cancel(
        &self,
        storage: StorageScope,
        campaign_id: Uuid,
    ) -> NewsletterResult<CampaignResponse> {
        let tx = begin_storage_write(&self.db).await?;
        let response = self.cancel_in(&tx, storage, campaign_id).await?;
        tx.commit().await?;
        Ok(response)
    }

    pub(crate) async fn cancel_in(
        &self,
        tx: &DatabaseTransaction,
        storage: StorageScope,
        campaign_id: Uuid,
    ) -> NewsletterResult<CampaignResponse> {
        if campaign_id.is_nil() {
            return Err(NewsletterError::validation("Campaign ID must not be nil"));
        }
        let campaign = Self::find_campaign_on(tx, storage, campaign_id).await?;
        let status = parse_status(&campaign.status)?;

        if !CampaignLifecycle::can_transition(status, CampaignStatus::Cancelled) {
            return Err(NewsletterError::invalid_campaign_status(
                format!("{:?}", status),
                "Draft or Scheduled (for cancellation)",
            ));
        }

        let now = Utc::now();
        let expected_status = campaign.status.clone();
        let mut active_model: campaign::ActiveModel = campaign.into();
        active_model.status = Set("cancelled".to_string());
        active_model.updated_at = Set(now.into());
        self.save_in_status_on(tx, storage, expected_status, active_model, None)
            .await
    }

    /// List campaigns with pagination and filtering.
    pub async fn list(
        &self,
        storage: StorageScope,
        query: CampaignListQuery,
    ) -> NewsletterResult<CampaignListResponse> {
        use sea_orm::PaginatorTrait;

        let page = query.page.unwrap_or(1).max(1);
        let per_page = query.per_page.unwrap_or(25).clamp(1, 100);

        let offset = super::page_offset(page, per_page)?;
        let mut find = storage.rows::<Campaign>();

        if let Some(status) = query.status {
            find = find.filter(campaign::Column::Status.eq(status_to_string(status)));
        }

        let total = find.clone().count(&self.db).await?;

        let items: Vec<CampaignSummary> = find
            .order_by_desc(campaign::Column::CreatedAt)
            .order_by_desc(campaign::Column::Id)
            .offset(Some(offset))
            .limit(Some(per_page))
            .all(&self.db)
            .await?
            .into_iter()
            .map(|c| {
                Ok(CampaignSummary {
                    id: c.id,
                    title: c.title,
                    status: parse_status(&c.status)?,
                    scheduled_at: c.scheduled_at.map(Into::into),
                    sent_at: c.sent_at.map(Into::into),
                    created_at: c.created_at.into(),
                })
            })
            .collect::<NewsletterResult<_>>()?;

        Ok(CampaignListResponse {
            items,
            total,
            page,
            per_page,
        })
    }

    /// Get a single campaign by ID.
    pub async fn get(
        &self,
        storage: StorageScope,
        campaign_id: Uuid,
    ) -> NewsletterResult<CampaignResponse> {
        if campaign_id.is_nil() {
            return Err(NewsletterError::validation("Campaign ID must not be nil"));
        }
        let campaign = self.find_campaign(storage, campaign_id).await?;
        self.to_response(campaign)
    }

    /// Delete a draft or cancelled campaign.
    #[instrument(skip(self), fields(storage = ?storage, campaign_id = %campaign_id))]
    pub async fn delete(&self, storage: StorageScope, campaign_id: Uuid) -> NewsletterResult<()> {
        if campaign_id.is_nil() {
            return Err(NewsletterError::validation("Campaign ID must not be nil"));
        }
        let campaign = self.find_campaign(storage, campaign_id).await?;
        let status = parse_status(&campaign.status)?;

        if !matches!(status, CampaignStatus::Draft | CampaignStatus::Cancelled) {
            return Err(NewsletterError::validation(
                "Only draft or cancelled campaigns can be deleted",
            ));
        }

        self.delete_in_status(storage, campaign_id, campaign.status)
            .await
    }

    // --- private helpers ---

    // Keep status admission in the write predicate. PostgreSQL returns the
    // updated row directly; the transaction also protects SQLite's readback.
    async fn save_in_status(
        &self,
        storage: StorageScope,
        expected_status: String,
        active_model: campaign::ActiveModel,
    ) -> NewsletterResult<CampaignResponse> {
        let transaction = self.db.begin().await?;
        let response = self
            .save_in_status_on(&transaction, storage, expected_status, active_model, None)
            .await?;
        transaction.commit().await?;
        Ok(response)
    }

    async fn save_in_status_on(
        &self,
        transaction: &DatabaseTransaction,
        storage: StorageScope,
        expected_status: String,
        active_model: campaign::ActiveModel,
        expected_sources: Option<&serde_json::Value>,
    ) -> NewsletterResult<CampaignResponse> {
        let id = match active_model.id {
            sea_orm::ActiveValue::Set(id) | sea_orm::ActiveValue::Unchanged(id) => id,
            sea_orm::ActiveValue::NotSet => {
                return Err(NewsletterError::validation(
                    "Campaign update requires an ID",
                ));
            }
        };
        let mut update = Campaign::update(active_model)
            .validate()?
            .filter(storage.predicate::<Campaign>())
            .filter(campaign::Column::Status.eq(expected_status));
        if let Some(sources) = expected_sources {
            update = update.filter(source_snapshot_matches(
                transaction.get_database_backend(),
                sources,
            )?);
        }
        let write_error = |error| match error {
            DbErr::RecordNotUpdated => campaign_state_changed(),
            other => NewsletterError::from(other),
        };
        let updated = if transaction.support_returning() {
            update.exec(transaction).await.map_err(write_error)?
        } else {
            update
                .exec_without_returning(transaction)
                .await
                .map_err(write_error)?;
            Self::find_campaign_on(transaction, storage, id).await?
        };
        self.to_response(updated)
    }

    async fn delete_in_status(
        &self,
        storage: StorageScope,
        campaign_id: Uuid,
        expected_status: String,
    ) -> NewsletterResult<()> {
        let result = Campaign::delete_by_id(campaign_id)
            .filter(storage.predicate::<Campaign>())
            .filter(campaign::Column::Status.eq(expected_status))
            .exec(&self.db)
            .await?;
        if result.rows_affected != 1 {
            return Err(campaign_state_changed());
        }
        Ok(())
    }

    async fn find_campaign(
        &self,
        storage: StorageScope,
        campaign_id: Uuid,
    ) -> NewsletterResult<campaign::Model> {
        Self::find_campaign_on(&self.db, storage, campaign_id).await
    }

    async fn find_campaign_on(
        db: &impl ConnectionTrait,
        storage: StorageScope,
        campaign_id: Uuid,
    ) -> NewsletterResult<campaign::Model> {
        if campaign_id.is_nil() {
            return Err(NewsletterError::validation("Campaign ID must not be nil"));
        }
        Campaign::find_by_id(campaign_id)
            .filter(storage.predicate::<Campaign>())
            .one(db)
            .await?
            .ok_or_else(|| NewsletterError::not_found(format!("campaign {campaign_id}")))
    }

    fn to_response(&self, model: campaign::Model) -> NewsletterResult<CampaignResponse> {
        let content_sources = stored_content_sources(&model)?;

        Ok(CampaignResponse {
            id: model.id,
            title: model.title,
            subject: model.subject,
            preheader: model.preheader,
            status: parse_status(&model.status)?,
            content_sources,
            segment_id: model.segment_id,
            scheduled_at: model.scheduled_at.map(Into::into),
            sent_at: model.sent_at.map(Into::into),
            created_at: model.created_at.into(),
            updated_at: model.updated_at.into(),
        })
    }
}

fn stored_content_sources(model: &campaign::Model) -> NewsletterResult<Vec<String>> {
    if model.content_sources.is_null() {
        return Ok(Vec::new());
    }
    serde_json::from_value(model.content_sources.clone()).map_err(|err| {
        NewsletterError::validation(format!(
            "invalid content_sources JSON for campaign {}: {err}",
            model.id,
        ))
    })
}

/// Compare the checked JSON snapshot in the same write that changes status.
/// PostgreSQL's JSON column needs a JSONB comparison; SQLite's JSON function
/// removes insignificant whitespace before comparing the persisted arrays.
fn source_snapshot_matches(
    backend: DbBackend,
    sources: &serde_json::Value,
) -> NewsletterResult<Expr> {
    use sea_orm::sea_query::ExprTrait;

    let stored = Expr::col(campaign::Column::ContentSources);
    let expected = Expr::value(sources.to_string());
    match backend {
        DbBackend::Postgres => Ok(stored
            .cast_as("jsonb")
            .eq(expected.cast_as("text").cast_as("jsonb"))),
        DbBackend::Sqlite => Ok(Func::cust("json")
            .arg(stored)
            .eq(Func::cust("json").arg(expected))),
        _ => Err(NewsletterError::validation(
            "Unsupported database for campaign scheduling",
        )),
    }
}

fn campaign_state_changed() -> NewsletterError {
    NewsletterError::conflict("Campaign changed before the operation could be applied; reload it")
}

fn parse_status(value: &str) -> NewsletterResult<CampaignStatus> {
    value
        .parse()
        .map_err(|e: NewsletterApiError| NewsletterError::validation(e.to_string()))
}

fn status_to_string(status: CampaignStatus) -> String {
    status.as_str().to_string()
}

fn validate_campaign_input(title: &str, subject: &str) -> NewsletterResult<()> {
    if title.trim().is_empty() {
        return Err(NewsletterError::validation("Title cannot be empty"));
    }
    if title.len() > 512 {
        return Err(NewsletterError::validation("Title exceeds 512 characters"));
    }
    if subject.trim().is_empty() {
        return Err(NewsletterError::validation("Subject cannot be empty"));
    }
    if subject.len() > 512 {
        return Err(NewsletterError::validation(
            "Subject exceeds 512 characters",
        ));
    }
    Ok(())
}

fn validate_preheader(preheader: Option<&str>) -> NewsletterResult<()> {
    // PostgreSQL stores the preheader in VARCHAR(255).
    if preheader.is_some_and(|value| value.chars().nth(255).is_some()) {
        return Err(NewsletterError::validation(
            "Preheader exceeds 255 characters",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{ActiveModelTrait, Database, DatabaseConnection};
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    async fn campaign_lifecycle_fixture(db: DatabaseConnection) {
        crate::migrations::CreateNewsletterTables
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let service = CampaignService::new(db.clone());
        let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
        let draft = service
            .create(
                storage,
                CreateCampaignInput {
                    title: "Original".into(),
                    subject: "Subject".into(),
                    preheader: None,
                    content_sources: vec![],
                    segment_id: None,
                },
            )
            .await
            .unwrap();

        // On PostgreSQL keep the scheduling transaction open across the other
        // transaction's edit. SQLite cannot commit that write behind an open
        // reader in this fixture; exercise the same stale write predicate there.
        let scheduling_tx = if db.get_database_backend() == DbBackend::Postgres {
            Some(db.begin().await.unwrap())
        } else {
            None
        };
        let stale_draft = match &scheduling_tx {
            Some(tx) => CampaignService::find_campaign_on(tx, storage, draft.id)
                .await
                .unwrap(),
            None => service.find_campaign(storage, draft.id).await.unwrap(),
        };
        let scheduled_at = Utc::now() + chrono::Duration::hours(1);
        service
            .update(
                storage,
                draft.id,
                UpdateCampaignInput {
                    title: None,
                    subject: None,
                    preheader: None,
                    content_sources: Some(vec!["blog".into()]),
                    segment_id: None,
                },
            )
            .await
            .unwrap();

        // The draft is still a draft, but another editor changed its sources
        // after the scheduling command observed them.
        let expected_sources = stale_draft.content_sources.clone();
        let mut stale_schedule: campaign::ActiveModel = stale_draft.clone().into();
        stale_schedule.status = Set("scheduled".into());
        stale_schedule.scheduled_at = Set(Some(scheduled_at.into()));
        let tx = match scheduling_tx {
            Some(tx) => tx,
            None => db.begin().await.unwrap(),
        };
        let stale = service
            .save_in_status_on(
                &tx,
                storage,
                stale_draft.status.clone(),
                stale_schedule,
                Some(&expected_sources),
            )
            .await;
        assert!(
            matches!(stale, Err(NewsletterError::Conflict(_))),
            "{stale:?}"
        );
        tx.rollback().await.unwrap();
        let draft_after_race = service.get(storage, draft.id).await.unwrap();
        assert_eq!(draft_after_race.status, CampaignStatus::Draft);
        assert_eq!(draft_after_race.scheduled_at, None);
        assert_eq!(draft_after_race.content_sources, ["blog"]);

        let scheduled = service
            .schedule(storage, draft.id, ScheduleCampaignInput { scheduled_at })
            .await
            .unwrap();
        assert_eq!(scheduled.status, CampaignStatus::Scheduled);

        let mut stale_edit: campaign::ActiveModel = stale_draft.clone().into();
        stale_edit.title = Set("Stale edit".into());
        assert!(matches!(
            service
                .save_in_status(storage, stale_draft.status.clone(), stale_edit)
                .await,
            Err(NewsletterError::Conflict(_))
        ));
        assert!(matches!(
            service
                .delete_in_status(storage, draft.id, stale_draft.status.clone())
                .await,
            Err(NewsletterError::Conflict(_))
        ));

        let current = service.find_campaign(storage, draft.id).await.unwrap();
        let mut wrong_tenant: campaign::ActiveModel = current.clone().into();
        wrong_tenant.title = Set("Foreign write".into());
        assert!(matches!(
            service
                .save_in_status(
                    StorageScope::try_from(Uuid::new_v4()).unwrap(),
                    current.status.clone(),
                    wrong_tenant
                )
                .await,
            Err(NewsletterError::Conflict(_))
        ));
        assert!(matches!(
            service
                .delete_in_status(
                    StorageScope::try_from(Uuid::new_v4()).unwrap(),
                    draft.id,
                    current.status
                )
                .await,
            Err(NewsletterError::Conflict(_))
        ));
        assert_eq!(
            service.get(storage, draft.id).await.unwrap().title,
            "Original"
        );

        service.cancel(storage, draft.id).await.unwrap();
        let mut stale_schedule: campaign::ActiveModel = stale_draft.clone().into();
        stale_schedule.status = Set("scheduled".into());
        assert!(matches!(
            service
                .save_in_status(storage, stale_draft.status, stale_schedule)
                .await,
            Err(NewsletterError::Conflict(_))
        ));
        assert_eq!(
            service.get(storage, draft.id).await.unwrap().status,
            CampaignStatus::Cancelled
        );
        service.delete(storage, draft.id).await.unwrap();
        assert!(matches!(
            service.get(storage, draft.id).await,
            Err(NewsletterError::NotFound(_))
        ));

        let sent = service
            .create(
                storage,
                CreateCampaignInput {
                    title: "Sent history".into(),
                    subject: "Subject".into(),
                    preheader: None,
                    content_sources: vec![],
                    segment_id: None,
                },
            )
            .await
            .unwrap();
        let row = service.find_campaign(storage, sent.id).await.unwrap();
        let mut model: campaign::ActiveModel = row.into();
        model.status = Set("sent".into());
        model.update(&db).await.unwrap();
        assert!(matches!(
            service.delete(storage, sent.id).await,
            Err(NewsletterError::Validation(_))
        ));
        assert_eq!(
            service.get(storage, sent.id).await.unwrap().status,
            CampaignStatus::Sent
        );
    }

    #[tokio::test]
    async fn stale_campaign_writes_are_rejected_on_sqlite() {
        campaign_lifecycle_fixture(Database::connect("sqlite::memory:").await.unwrap()).await;
    }

    #[tokio::test]
    #[ignore = "requires a fresh disposable PostgreSQL database"]
    async fn stale_campaign_writes_are_rejected_on_postgres() {
        let url = std::env::var("NEWSLETTER_TEST_DATABASE_URL")
            .expect("set NEWSLETTER_TEST_DATABASE_URL to a fresh disposable database");
        campaign_lifecycle_fixture(Database::connect(url).await.unwrap()).await;
    }
}
