//! Durable ownership and retirement of keyed reservation identities.
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(Identity::InventoryReservationIdentities)
                    .if_not_exists()
                    .col(ColumnDef::new(Identity::Id).uuid().not_null().primary_key())
                    .col(ColumnDef::new(Identity::TenantId).uuid().not_null())
                    .col(ColumnDef::new(Identity::VariantId).uuid().not_null())
                    .col(
                        ColumnDef::new(Identity::ExternalId)
                            .string_len(191)
                            .not_null(),
                    )
                    .col(ColumnDef::new(Identity::Retired).boolean().not_null())
                    .index(
                        Index::create()
                            .name("ux_inventory_reservation_identities_external")
                            .col(Identity::VariantId)
                            .col(Identity::ExternalId)
                            .unique(),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        // Dropping a committed retirement could let the same identity hold stock again.
        Err(DbErr::Migration(
            "inventory reservation identity retirement cannot be rolled back".into(),
        ))
    }
}

#[derive(DeriveIden)]
enum Identity {
    InventoryReservationIdentities,
    Id,
    TenantId,
    VariantId,
    ExternalId,
    Retired,
}
