use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(Receipt::Table)
                    .col(
                        ColumnDef::new(Receipt::DeliveryId)
                            .uuid()
                            .not_null()
                            .primary_key(),
                    )
                    .col(ColumnDef::new(Receipt::AttemptCount).integer().not_null())
                    .col(ColumnDef::new(Receipt::ActorId).uuid().not_null())
                    .col(ColumnDef::new(Receipt::EvidenceId).uuid().not_null())
                    .col(ColumnDef::new(Receipt::Decision).string_len(24).not_null())
                    .col(
                        ColumnDef::new(Receipt::ResolvedAt)
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from(Receipt::Table, Receipt::DeliveryId)
                            .to(
                                Alias::new("notification_delivery_attempts"),
                                Alias::new("id"),
                            )
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .check(Expr::col(Receipt::AttemptCount).gt(0))
                    .check(Expr::col(Receipt::Decision).is_in(["accepted", "not_accepted"]))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(Receipt::Table).to_owned())
            .await
    }
}

#[derive(DeriveIden)]
enum Receipt {
    #[sea_orm(iden = "notification_mention_email_reconciliations")]
    Table,
    DeliveryId,
    AttemptCount,
    ActorId,
    EvidenceId,
    Decision,
    ResolvedAt,
}
