use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "blog_scheduled_publish_cursors")]
pub struct Model {
    /// Nil is the global tenant-rotation scope; all other IDs are tenant IDs.
    #[sea_orm(primary_key, auto_increment = false)]
    pub scope_id: Uuid,
    pub position_at: Option<DateTimeWithTimeZone>,
    pub position_id: Option<Uuid>,
    /// Fresh equality token, including across deletion and recreation.
    pub token: Uuid,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
