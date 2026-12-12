use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Historical attempts have no trustworthy enrollment generation.
        // Keep NULL for them rather than authorizing an unproven replay.
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE notification_delivery_attempts \
                 ADD COLUMN mention_email_enrollment_revision BIGINT NULL \
                 CHECK (mention_email_enrollment_revision IS NULL OR \
                        (mention_email_enrollment_revision > 0 AND channel = 'email'))",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE notification_delivery_attempts DROP COLUMN mention_email_enrollment_revision",
            )
            .await?;
        Ok(())
    }
}
