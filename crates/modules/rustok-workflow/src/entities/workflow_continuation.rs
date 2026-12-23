//! One durable cursor per non-cron execution. Context and step results stay in
//! their existing journals. The immutable plan survives editing the definition.
use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "workflow_continuations")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub execution_id: Uuid,
    pub tenant_id: Uuid,
    pub plan: Json,
    pub progress: Json,
    pub active: bool,
    pub generation: i64,
    pub due_at: Option<DateTimeWithTimeZone>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
