//! Bounded reverse lookup from an Inventory location to affected stock items.
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_index(
                Index::create()
                    .name("idx_inventory_levels_location_item")
                    .table(Alias::new("inventory_levels"))
                    .col(Alias::new("location_id"))
                    .col(Alias::new("inventory_item_id"))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_index(
                Index::drop()
                    .name("idx_inventory_levels_location_item")
                    .table(Alias::new("inventory_levels"))
                    .to_owned(),
            )
            .await
    }
}
