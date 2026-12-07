use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(Enrollment::Table)
                    .col(ColumnDef::new(Enrollment::TenantId).uuid().not_null())
                    .col(ColumnDef::new(Enrollment::RecipientId).uuid().not_null())
                    .col(
                        ColumnDef::new(Enrollment::Revision)
                            .big_integer()
                            .not_null(),
                    )
                    .col(ColumnDef::new(Enrollment::EnrolledAt).timestamp_with_time_zone())
                    .primary_key(
                        Index::create()
                            .col(Enrollment::TenantId)
                            .col(Enrollment::RecipientId),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from(
                                Enrollment::Table,
                                (Enrollment::TenantId, Enrollment::RecipientId),
                            )
                            .to(
                                Alias::new("users"),
                                (Alias::new("tenant_id"), Alias::new("id")),
                            )
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .check(Expr::col(Enrollment::Revision).gt(0))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(Enrollment::Table).to_owned())
            .await
    }
}

#[derive(DeriveIden)]
enum Enrollment {
    #[sea_orm(iden = "notification_mention_email_enrollments")]
    Table,
    TenantId,
    RecipientId,
    Revision,
    EnrolledAt,
}
