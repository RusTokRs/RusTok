use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, QueryFilter, QueryOrder, Statement,
};
use sea_orm_migration::prelude::*;

use sha2::{Digest, Sha256};

// Frozen schema and revision format for this historical data backfill.
mod seller {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "marketplace_sellers")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: Uuid,
        pub tenant_id: Uuid,
        pub handle: String,
        pub legal_name: Option<String>,
        pub status: String,
        pub onboarding_status: String,
        pub metadata: Json,
        pub created_at: DateTimeWithTimeZone,
        pub updated_at: DateTimeWithTimeZone,
        pub activated_at: Option<DateTimeWithTimeZone>,
        pub suspended_at: Option<DateTimeWithTimeZone>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

mod seller_translation {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "marketplace_seller_translations")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: Uuid,
        pub tenant_id: Uuid,
        pub seller_id: Uuid,
        pub locale: String,
        pub display_name: String,
        pub created_at: DateTimeWithTimeZone,
        pub updated_at: DateTimeWithTimeZone,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

fn resource_revision(seller: &seller::Model, translations: &[seller_translation::Model]) -> String {
    let mut digest = Sha256::new();
    append_text(
        &mut digest,
        "rustok-marketplace-seller/translation-resource/v1",
    );
    append_text(&mut digest, &seller.id.to_string());
    append_text(&mut digest, &seller.tenant_id.to_string());
    for translation in translations {
        append_translation(&mut digest, translation);
    }
    format!("sha256:{}", hex::encode(digest.finalize()))
}

fn append_translation(digest: &mut Sha256, translation: &seller_translation::Model) {
    append_text(digest, &translation.tenant_id.to_string());
    append_text(digest, &translation.seller_id.to_string());
    append_text(digest, &translation.locale);
    append_text(digest, &translation.display_name);
}

fn append_text(digest: &mut Sha256, value: &str) {
    digest.update((value.len() as u64).to_be_bytes());
    digest.update(value.as_bytes());
}

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let mut table = Table::create();
        table
            .table(MarketplaceSellerTranslationChangeJournal::Table)
            .if_not_exists();
        if manager.get_database_backend() == DatabaseBackend::Sqlite {
            table.col(
                ColumnDef::new(MarketplaceSellerTranslationChangeJournal::ChangeSeq)
                    .integer()
                    .not_null()
                    .auto_increment()
                    .primary_key(),
            );
        } else {
            table.col(
                ColumnDef::new(MarketplaceSellerTranslationChangeJournal::ChangeSeq)
                    .big_integer()
                    .not_null()
                    .auto_increment()
                    .primary_key(),
            );
        }
        table
            .col(ColumnDef::new(MarketplaceSellerTranslationChangeJournal::OperationId).uuid())
            .col(
                ColumnDef::new(MarketplaceSellerTranslationChangeJournal::TenantId)
                    .uuid()
                    .not_null(),
            )
            .col(
                ColumnDef::new(MarketplaceSellerTranslationChangeJournal::SellerId)
                    .uuid()
                    .not_null(),
            )
            .col(
                ColumnDef::new(MarketplaceSellerTranslationChangeJournal::ResourceRevision)
                    .string_len(96)
                    .not_null(),
            )
            .col(
                ColumnDef::new(MarketplaceSellerTranslationChangeJournal::Lifecycle)
                    .string_len(16)
                    .not_null(),
            )
            .col(
                ColumnDef::new(MarketplaceSellerTranslationChangeJournal::CreatedAt)
                    .timestamp_with_time_zone()
                    .not_null()
                    .default(Expr::current_timestamp()),
            );
        manager.create_table(table.to_owned()).await?;

        for index in [
            Index::create()
                .name("ux_marketplace_seller_translation_change_operation")
                .table(MarketplaceSellerTranslationChangeJournal::Table)
                .col(MarketplaceSellerTranslationChangeJournal::OperationId)
                .col(MarketplaceSellerTranslationChangeJournal::SellerId)
                .unique()
                .to_owned(),
            Index::create()
                .name("idx_marketplace_seller_translation_change_tenant_seq")
                .table(MarketplaceSellerTranslationChangeJournal::Table)
                .col(MarketplaceSellerTranslationChangeJournal::TenantId)
                .col(MarketplaceSellerTranslationChangeJournal::ChangeSeq)
                .to_owned(),
            Index::create()
                .name("idx_marketplace_seller_translation_change_seller_seq")
                .table(MarketplaceSellerTranslationChangeJournal::Table)
                .col(MarketplaceSellerTranslationChangeJournal::TenantId)
                .col(MarketplaceSellerTranslationChangeJournal::SellerId)
                .col(MarketplaceSellerTranslationChangeJournal::ChangeSeq)
                .to_owned(),
        ] {
            manager.create_index(index).await?;
        }

        backfill_existing_resources(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(
                Table::drop()
                    .table(MarketplaceSellerTranslationChangeJournal::Table)
                    .if_exists()
                    .to_owned(),
            )
            .await
    }
}

async fn backfill_existing_resources(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let connection = manager.get_connection();
    let sellers = seller::Entity::find()
        .order_by_asc(seller::Column::TenantId)
        .order_by_asc(seller::Column::Id)
        .all(connection)
        .await?;
    let backend = connection.get_database_backend();

    for seller in sellers {
        let translations = seller_translation::Entity::find()
            .filter(seller_translation::Column::TenantId.eq(seller.tenant_id))
            .filter(seller_translation::Column::SellerId.eq(seller.id))
            .order_by_asc(seller_translation::Column::Locale)
            .all(connection)
            .await?;
        if translations.is_empty() {
            continue;
        }
        let lifecycle = match seller.status.as_str() {
            "draft" | "active" | "suspended" => "active",
            "closed" => "archived",
            status => {
                return Err(DbErr::Custom(format!(
                    "unknown marketplace seller status `{status}`"
                )));
            }
        };
        let revision = resource_revision(&seller, &translations);
        let sql = match backend {
            DatabaseBackend::Postgres => {
                r#"
INSERT INTO marketplace_seller_translation_change_journal (
    tenant_id, seller_id, resource_revision, lifecycle
) VALUES ($1, $2, $3, $4)
"#
            }
            _ => {
                r#"
INSERT INTO marketplace_seller_translation_change_journal (
    tenant_id, seller_id, resource_revision, lifecycle
) VALUES (?, ?, ?, ?)
"#
            }
        };
        connection
            .execute_raw(Statement::from_sql_and_values(
                backend,
                sql,
                vec![
                    seller.tenant_id.into(),
                    seller.id.into(),
                    revision.into(),
                    lifecycle.into(),
                ],
            ))
            .await?;
    }
    Ok(())
}

#[derive(DeriveIden)]
enum MarketplaceSellerTranslationChangeJournal {
    Table,
    ChangeSeq,
    OperationId,
    TenantId,
    SellerId,
    ResourceRevision,
    Lifecycle,
    CreatedAt,
}
