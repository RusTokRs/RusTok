use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "forum_quote_content_snapshots")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub snapshot_id: i64,
    pub tenant_id: Uuid,
    pub target_kind: String,
    pub target_id: Uuid,
    pub locale: String,
    pub title: Option<String>,
    pub body: String,
    pub content_event_sequence_no: i64,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
