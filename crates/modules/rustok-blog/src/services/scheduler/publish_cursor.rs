//! Durable, rebuildable fairness state for scheduled publication.
//! Neither a cursor nor its CAS token confers permission to publish a post.

use chrono::{DateTime, FixedOffset};
use rustok_api::ModuleWorkError;
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    QueryTrait, Select, Set,
    sea_query::{Expr, ExprTrait, OnConflict},
};
use uuid::Uuid;

use crate::entities::{blog_post, blog_scheduled_publish_cursor as cursor};
use crate::services::{post::ScheduledPublishCursor, status_to_storage};
use crate::state_machine::BlogPostStatus;

const IDLE_PRUNE_BATCH: u64 = 200;

pub(super) fn due_posts(now: DateTime<FixedOffset>) -> Select<blog_post::Entity> {
    blog_post::Entity::find()
        .filter(rustok_api::bound_table::partition_key::<blog_post::Entity>().is_not_null())
        .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Draft)))
        .filter(blog_post::Column::ScheduledAt.is_not_null())
        .filter(blog_post::Column::ScheduledAt.lte(now))
}

#[derive(Clone)]
pub(super) struct PublishCursorStore {
    db: DatabaseConnection,
}

impl PublishCursorStore {
    pub(super) fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub(super) async fn load(&self, scope_id: Uuid) -> Result<cursor::Model, ModuleWorkError> {
        // Initialize before scanning, not after: a stale pass must not insert
        // a new checkpoint after another pass deletes/recreates its row.
        let snapshot = cursor::Entity::find_by_id(scope_id)
            .one(&self.db)
            .await
            .map_err(storage_error)?;
        let snapshot = match snapshot {
            Some(snapshot) => snapshot,
            None => {
                let inserted = cursor::Entity::insert(cursor::ActiveModel {
                    scope_id: Set(scope_id),
                    position_at: Set(None),
                    position_id: Set(None),
                    token: Set(Uuid::new_v4()),
                })
                .on_conflict(
                    OnConflict::column(cursor::Column::ScopeId)
                        .do_nothing()
                        .to_owned(),
                )
                .exec_without_returning(&self.db)
                .await;
                match inserted {
                    Ok(_) | Err(sea_orm::DbErr::RecordNotInserted) => {}
                    Err(error) => return Err(storage_error(error)),
                }
                cursor::Entity::find_by_id(scope_id)
                    .one(&self.db)
                    .await
                    .map_err(storage_error)?
                    .ok_or_else(|| {
                        ModuleWorkError::Source(
                            "Scheduled Blog cursor disappeared during initialization; retry".into(),
                        )
                    })?
            }
        };
        if snapshot.token.is_nil()
            || !valid_position(scope_id, snapshot.position_at, snapshot.position_id)
        {
            return Err(ModuleWorkError::Source(
                "Invalid scheduled Blog cursor state".into(),
            ));
        }
        Ok(snapshot)
    }

    pub(super) async fn advance(
        &self,
        snapshot: &cursor::Model,
        at: Option<DateTime<FixedOffset>>,
        id: Option<Uuid>,
    ) -> Result<bool, ModuleWorkError> {
        if !valid_position(snapshot.scope_id, at, id) {
            return Err(ModuleWorkError::Source(
                "Invalid scheduled Blog cursor position".into(),
            ));
        }
        let result = cursor::Entity::update_many()
            .col_expr(cursor::Column::PositionAt, Expr::value(at))
            .col_expr(cursor::Column::PositionId, Expr::value(id))
            .col_expr(cursor::Column::Token, Expr::value(Uuid::new_v4()))
            .filter(cursor::Column::ScopeId.eq(snapshot.scope_id))
            .filter(cursor::Column::Token.eq(snapshot.token))
            .exec(&self.db)
            .await
            .map_err(storage_error)?;
        Ok(result.rows_affected == 1)
    }

    pub(super) async fn finish(
        &self,
        snapshot: &cursor::Model,
        next: Option<ScheduledPublishCursor>,
    ) -> Result<bool, ModuleWorkError> {
        if snapshot.scope_id.is_nil() {
            return Err(ModuleWorkError::Source(
                "Cannot finish global Blog cursor".into(),
            ));
        }
        match next {
            Some((at, id)) => self.advance(snapshot, Some(at), Some(id)).await,
            None => {
                let result = cursor::Entity::delete_many()
                    .filter(cursor::Column::ScopeId.eq(snapshot.scope_id))
                    .filter(cursor::Column::Token.eq(snapshot.token))
                    .exec(&self.db)
                    .await
                    .map_err(storage_error)?;
                Ok(result.rows_affected == 1)
            }
        }
    }

    /// Reclaim abandoned hints even if other tenants keep the queue busy.
    /// Recheck the due predicate in the delete; never remove global rotation.
    pub(super) async fn prune_idle(
        &self,
        now: DateTime<FixedOffset>,
    ) -> Result<(), ModuleWorkError> {
        let no_due_work = || {
            let due_tenants = due_posts(now)
                .select_only()
                .expr(rustok_api::bound_table::partition_key::<blog_post::Entity>())
                .into_query();
            Expr::col((cursor::Entity, cursor::Column::ScopeId)).not_in_subquery(due_tenants)
        };
        let stale = cursor::Entity::find()
            .filter(cursor::Column::ScopeId.ne(Uuid::nil()))
            .filter(no_due_work())
            .order_by_asc(cursor::Column::ScopeId)
            .limit(IDLE_PRUNE_BATCH)
            .all(&self.db)
            .await
            .map_err(storage_error)?;
        if !stale.is_empty() {
            let mut unchanged = Condition::any();
            for snapshot in stale {
                unchanged = unchanged.add(
                    Condition::all()
                        .add(cursor::Column::ScopeId.eq(snapshot.scope_id))
                        .add(cursor::Column::Token.eq(snapshot.token)),
                );
            }
            cursor::Entity::delete_many()
                .filter(unchanged)
                .filter(cursor::Column::ScopeId.ne(Uuid::nil()))
                .filter(no_due_work())
                .exec(&self.db)
                .await
                .map_err(storage_error)?;
        }
        Ok(())
    }
}

fn valid_position(scope_id: Uuid, at: Option<DateTime<FixedOffset>>, id: Option<Uuid>) -> bool {
    if id.is_some_and(|id| id.is_nil()) {
        return false;
    }
    if scope_id.is_nil() {
        at.is_none()
    } else {
        at.is_some() == id.is_some()
    }
}

fn storage_error(error: sea_orm::DbErr) -> ModuleWorkError {
    ModuleWorkError::Source(error.to_string())
}
