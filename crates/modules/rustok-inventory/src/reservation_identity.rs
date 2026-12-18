//! Shared owner lock for a reservation UUID and its variant-scoped external identity.
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait, QueryFilter,
    QuerySelect, Set, sea_query::OnConflict,
};
use uuid::Uuid;

mod row {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "inventory_reservation_identities")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: Uuid,
        pub tenant_id: Uuid,
        pub variant_id: Uuid,
        pub external_id: String,
        pub retired: bool,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub(super) struct Identity<'a> {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub variant_id: Uuid,
    pub external_id: &'a str,
}

impl Identity<'_> {
    // Both operations enter through this unique insert as the first statement.
    // A competing uncommitted insert is observed only after it commits or rolls
    // back. This also acquires SQLite's writer before a read snapshot is taken.
    pub async fn lock(&self, txn: &DatabaseTransaction) -> Result<bool, sea_orm::DbErr> {
        let inserted = row::Entity::insert(row::ActiveModel {
            id: Set(self.id),
            tenant_id: Set(self.tenant_id),
            variant_id: Set(self.variant_id),
            external_id: Set(self.external_id.into()),
            retired: Set(false),
        })
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(txn)
        .await?;
        Ok(inserted == 1)
    }

    // Under the transaction's identity lock, return None for any mismatch,
    // including a different UUID claiming this same variant/external pair.
    pub async fn retired(&self, txn: &DatabaseTransaction) -> Result<Option<bool>, sea_orm::DbErr> {
        let query = row::Entity::find_by_id(self.id)
            .filter(row::Column::TenantId.eq(self.tenant_id))
            .filter(row::Column::VariantId.eq(self.variant_id))
            .filter(row::Column::ExternalId.eq(self.external_id));
        let row = if txn.get_database_backend() == DbBackend::Sqlite {
            query.one(txn).await?
        } else {
            query.lock_exclusive().one(txn).await?
        };
        Ok(row.map(|row| row.retired))
    }

    pub async fn retire(&self, txn: &DatabaseTransaction) -> Result<(), sea_orm::DbErr> {
        let update = row::Entity::update_many()
            .set(row::ActiveModel {
                retired: Set(true),
                ..Default::default()
            })
            .filter(row::Column::Id.eq(self.id))
            .filter(row::Column::TenantId.eq(self.tenant_id))
            .filter(row::Column::VariantId.eq(self.variant_id))
            .filter(row::Column::ExternalId.eq(self.external_id))
            .filter(row::Column::Retired.eq(false))
            .exec(txn)
            .await?;
        if update.rows_affected != 1 {
            return Err(sea_orm::DbErr::Custom(
                "inventory retirement did not update its exact identity".into(),
            ));
        }
        Ok(())
    }
}
