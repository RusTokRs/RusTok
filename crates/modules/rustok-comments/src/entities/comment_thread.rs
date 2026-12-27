use chrono::Utc;
use rustok_api::StorageScope;
use sea_orm::entity::prelude::*;
use sea_orm::sea_query::{Expr, Func};
use sea_orm::{DatabaseTransaction, DbBackend, QueryFilter, QuerySelect, Set};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::status::StoredCommentThreadStatus;
use super::{comment, comment_thread_identity_lock as identity_lock};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "comment_threads")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub target_type: String,
    pub target_id: Uuid,
    pub status: StoredCommentThreadStatus,
    pub status_revision: i64,
    pub comment_count: i32,
    pub last_commented_at: Option<DateTimeWithTimeZone>,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_many = "super::comment::Entity")]
    Comments,
}

impl Related<super::comment::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Comments.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

/// Return the bound thread with its writer lock held, including a newly
/// inserted thread. The caller can allocate a position in this transaction.
pub(crate) async fn find_or_create_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    target_type: &str,
    target_id: Uuid,
) -> Result<Model, DbErr> {
    if txn.get_database_backend() == DbBackend::Sqlite {
        // Take SQLite's writer slot before the first read. SELECT FOR UPDATE
        // is a no-op on SQLite, and an old read snapshot cannot be upgraded
        // when a concurrent writer commits.
        Entity::update_many()
            .col_expr(Column::UpdatedAt, Expr::col(Column::UpdatedAt))
            .filter(storage.predicate::<Entity>())
            .filter(Column::TargetType.eq(target_type))
            .filter(Column::TargetId.eq(target_id))
            .exec(txn)
            .await?;
    }

    let lookup = storage
        .rows::<Entity>()
        .filter(Column::TargetType.eq(target_type))
        .filter(Column::TargetId.eq(target_id))
        .lock_exclusive();
    if let Some(thread) = lookup.clone().one(txn).await? {
        return Ok(thread);
    }

    let now = Utc::now().fixed_offset();
    storage
        .upsert_on::<identity_lock::Entity>(
            txn,
            identity_lock::Model {
                target_type: target_type.to_owned(),
                target_id,
                created_at: now,
            },
            &[],
        )
        .await?;

    // Existing identity rows must still serialize first-thread creators.
    // Re-read the scoped target after the lock, without catching SQL errors.
    let locked = identity_lock::Entity::update_many()
        .col_expr(
            identity_lock::Column::CreatedAt,
            Expr::col(identity_lock::Column::CreatedAt),
        )
        .filter(storage.predicate::<identity_lock::Entity>())
        .filter(identity_lock::Column::TargetType.eq(target_type))
        .filter(identity_lock::Column::TargetId.eq(target_id))
        .exec(txn)
        .await?;
    if locked.rows_affected != 1 {
        return Err(DbErr::Custom(
            "Comment thread identity lock is missing".into(),
        ));
    }
    if let Some(thread) = lookup.one(txn).await? {
        return Ok(thread);
    }

    let thread = Model {
        id: Uuid::new_v4(),
        target_type: target_type.to_owned(),
        target_id,
        status: StoredCommentThreadStatus::Open,
        status_revision: 1,
        comment_count: 0,
        last_commented_at: None,
        created_at: now,
        updated_at: now,
    };
    storage.insert_on::<Entity>(txn, [thread.clone()]).await?;
    Ok(thread)
}

/// Recompute the stored count and latest timestamp from live rows under the
/// same writer lock held by comment creation or deletion.
pub(crate) async fn refresh_counters_on_locked_thread(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    thread_id: Uuid,
) -> Result<(), DbErr> {
    let (count, latest) = storage
        .rows::<comment::Entity>()
        .filter(comment::Column::ThreadId.eq(thread_id))
        .filter(comment::Column::DeletedAt.is_null())
        .select_only()
        .expr(Func::count(Expr::col(comment::Column::Id)))
        .expr(Func::max(Expr::col(comment::Column::CreatedAt)))
        .into_tuple::<(i64, Option<DateTimeWithTimeZone>)>()
        .one(txn)
        .await?
        .ok_or_else(|| DbErr::Custom("Missing aggregate row for comment counters".into()))?;
    let count = i32::try_from(count).map_err(|_| {
        DbErr::Custom(format!(
            "Comment count exceeds i32 capacity for thread {thread_id}"
        ))
    })?;

    let updated = Entity::update_many()
        .set(ActiveModel {
            comment_count: Set(count),
            last_commented_at: Set(latest),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        })
        .filter(storage.predicate::<Entity>())
        .filter(Column::Id.eq(thread_id))
        .exec(txn)
        .await?;
    if updated.rows_affected != 1 {
        return Err(DbErr::Custom(
            "Comment counter write lost its locked thread".into(),
        ));
    }
    Ok(())
}
