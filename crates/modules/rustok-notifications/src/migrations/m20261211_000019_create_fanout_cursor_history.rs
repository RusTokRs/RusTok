use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(CursorHistory::Table)
                    .col(ColumnDef::new(CursorHistory::TenantId).uuid().not_null())
                    .col(ColumnDef::new(CursorHistory::FanoutJobId).uuid().not_null())
                    .col(
                        ColumnDef::new(CursorHistory::Cursor)
                            .string_len(512)
                            .not_null(),
                    )
                    .primary_key(
                        Index::create()
                            .col(CursorHistory::TenantId)
                            .col(CursorHistory::FanoutJobId)
                            .col(CursorHistory::Cursor),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from(
                                CursorHistory::Table,
                                (CursorHistory::TenantId, CursorHistory::FanoutJobId),
                            )
                            .to(
                                Alias::new("notification_fanout_jobs"),
                                (Alias::new("tenant_id"), Alias::new("id")),
                            )
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        // Earlier releases retained only the current checkpoint, not its history.
        manager
            .get_connection()
            .execute_unprepared(
                "INSERT INTO notification_fanout_cursors (tenant_id, fanout_job_id, cursor) \
                 SELECT tenant_id, id, audience_cursor FROM notification_fanout_jobs \
                 WHERE audience_cursor IS NOT NULL",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(CursorHistory::Table).to_owned())
            .await
    }
}

#[derive(DeriveIden)]
enum CursorHistory {
    #[sea_orm(iden = "notification_fanout_cursors")]
    Table,
    TenantId,
    FanoutJobId,
    Cursor,
}
