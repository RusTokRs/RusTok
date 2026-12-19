use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

// Expand only: existing nonempty Media slots remain unprotected and have NULL
// assignment IDs. Only a later, coordinated retention writer may populate them
// after confirming an exact live Media hold. No historical row is backfilled.
fn add_slot_columns(backend: DbBackend) -> Result<String, DbErr> {
    let non_nil = |column: &str| match backend {
        DbBackend::Postgres => format!("{column} <> '00000000-0000-0000-0000-000000000000'::uuid"),
        DbBackend::Sqlite => format!(
            "lower(CAST({column} AS TEXT)) <> '00000000-0000-0000-0000-000000000000' \
             AND hex({column}) <> '00000000000000000000000000000000'"
        ),
        _ => String::new(),
    };
    if !matches!(backend, DbBackend::Postgres | DbBackend::Sqlite) {
        return Err(DbErr::Custom(format!(
            "Taxonomy Category Media assignment slots are unsupported on {backend:?}"
        )));
    }
    Ok(format!(
        "ALTER TABLE taxonomy_category_presentations
            ADD COLUMN image_assignment_id UUID
            CHECK (image_assignment_id IS NULL OR
                (image_media_id IS NOT NULL AND {}));
         ALTER TABLE taxonomy_category_presentations
            ADD COLUMN cover_assignment_id UUID
            CHECK (cover_assignment_id IS NULL OR
                (cover_media_id IS NOT NULL AND {}
                 AND (image_assignment_id IS NULL OR cover_assignment_id <> image_assignment_id)));",
        non_nil("image_assignment_id"),
        non_nil("cover_assignment_id"),
    ))
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = add_slot_columns(manager.get_database_backend())?;
        let txn = manager.get_connection().begin().await?;
        txn.execute_unprepared(&sql).await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        if !matches!(backend, DbBackend::Postgres | DbBackend::Sqlite) {
            return Err(DbErr::Custom(format!(
                "Taxonomy Category Media assignment slots are unsupported on {backend:?}"
            )));
        }
        let txn = manager.get_connection().begin().await?;
        // Never discard assignment identities after a future retention cutover.
        let populated = txn
            .query_one_raw(sea_orm_migration::sea_orm::Statement::from_string(
                backend,
                "SELECT 1 AS present FROM taxonomy_category_presentations
                 WHERE image_assignment_id IS NOT NULL OR cover_assignment_id IS NOT NULL
                 LIMIT 1"
                    .to_owned(),
            ))
            .await?;
        if populated.is_some() {
            return Err(DbErr::Custom(
                "Cannot remove Category Media assignment slots while assignment identities exist"
                    .into(),
            ));
        }
        txn.execute_unprepared(
            "ALTER TABLE taxonomy_category_presentations DROP COLUMN cover_assignment_id;
             ALTER TABLE taxonomy_category_presentations DROP COLUMN image_assignment_id;",
        )
        .await?;
        txn.commit().await
    }
}
