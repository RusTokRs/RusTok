//! Rebuildable Blog worker fairness positions, not publication receipts.
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        use BlogScheduledPublishCursors as Cursor;
        manager
            .create_table(
                Table::create()
                    .table(Cursor::Table)
                    .col(
                        ColumnDef::new(Cursor::ScopeId)
                            .uuid()
                            .not_null()
                            .primary_key(),
                    )
                    .col(ColumnDef::new(Cursor::PositionAt).timestamp_with_time_zone())
                    .col(ColumnDef::new(Cursor::PositionId).uuid())
                    .col(ColumnDef::new(Cursor::Token).uuid().not_null())
                    .check(Expr::cust("position_at IS NULL OR position_id IS NOT NULL"))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Dropping a fairness hint only restarts discovery, not publication.
        manager
            .drop_table(
                Table::drop()
                    .table(BlogScheduledPublishCursors::Table)
                    .to_owned(),
            )
            .await
    }
}

#[derive(DeriveIden)]
enum BlogScheduledPublishCursors {
    Table,
    ScopeId,
    PositionAt,
    PositionId,
    Token,
}
