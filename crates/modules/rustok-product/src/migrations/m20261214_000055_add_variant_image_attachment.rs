use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DatabaseBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DatabaseBackend::Postgres {
            return Err(DbErr::Custom(
                "rustok-product migrations require PostgreSQL".into(),
            ));
        }
        manager
            .get_connection()
            .execute_unprepared(
                r#"
ALTER TABLE product_variants ADD COLUMN image_id UUID;

-- Point to a Product attachment, not to Media. The composite reference
-- prevents cross-product assignments even when a writer bypasses the service.
CREATE UNIQUE INDEX uq_product_images_product_attachment
    ON product_images (product_id, id);

ALTER TABLE product_variants
    ADD CONSTRAINT fk_product_variants_gallery_image
    FOREIGN KEY (product_id, image_id) REFERENCES product_images (product_id, id)
    ON DELETE SET NULL (image_id);

CREATE INDEX idx_product_variants_gallery_image
    ON product_variants (product_id, image_id) WHERE image_id IS NOT NULL;
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DatabaseBackend::Postgres {
            return Err(DbErr::Custom(
                "rustok-product migrations require PostgreSQL".into(),
            ));
        }
        manager
            .get_connection()
            .execute_unprepared(
                r#"
DROP INDEX idx_product_variants_gallery_image;
ALTER TABLE product_variants
    DROP CONSTRAINT fk_product_variants_gallery_image,
    DROP COLUMN image_id;
DROP INDEX uq_product_images_product_attachment;
"#,
            )
            .await?;
        Ok(())
    }
}
