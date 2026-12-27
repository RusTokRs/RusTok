use rustok_api::StorageScope;
use sea_orm::entity::prelude::*;
use sea_orm::{DatabaseTransaction, QueryFilter, QueryOrder, QuerySelect};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::status::StoredCommentStatus;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "comments")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub thread_id: Uuid,
    pub author_id: Uuid,
    pub parent_comment_id: Option<Uuid>,
    pub status: StoredCommentStatus,
    pub position: i64,
    /// Monotonic Comments-owned mutation revision, independent of event identity.
    pub revision: i64,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
    pub deleted_at: Option<DateTimeWithTimeZone>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::comment_thread::Entity",
        from = "Column::ThreadId",
        to = "super::comment_thread::Column::Id",
        on_update = "Cascade",
        on_delete = "Cascade"
    )]
    Thread,
    #[sea_orm(has_many = "super::comment_body::Entity")]
    Bodies,
}

impl Related<super::comment_thread::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Thread.def()
    }
}

impl Related<super::comment_body::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Bodies.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

/// Allocate once while the caller holds the thread writer lock. Deleted
/// comments keep their allocated positions and still contribute to the maximum.
pub(crate) async fn next_position_on_locked_thread(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    thread_id: Uuid,
) -> Result<i64, crate::CommentsError> {
    let highest = storage
        .rows::<Entity>()
        .filter(Column::ThreadId.eq(thread_id))
        .select_only()
        .column(Column::Position)
        .order_by_desc(Column::Position)
        .into_tuple::<i64>()
        .one(txn)
        .await?;
    highest.unwrap_or(0).checked_add(1).ok_or_else(|| {
        crate::CommentsError::Validation(format!(
            "Comment position is exhausted for thread {thread_id}"
        ))
    })
}
