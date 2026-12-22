use rustok_core::MigrationSource;
use rustok_outbox::SysEventsMigration;
use rustok_profiles::ProfilesModule;
use rustok_taxonomy::TaxonomyModule;
use rustok_test_utils::db::setup_test_db;
use sea_orm::DatabaseConnection;
use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};

pub async fn setup_profiles_test_db() -> DatabaseConnection {
    let db = setup_test_db().await;
    let schema_manager = SchemaManager::new(&db);

    SysEventsMigration
        .up(&schema_manager)
        .await
        .expect("failed to run outbox migration");

    for migration in TaxonomyModule.migrations() {
        migration
            .up(&schema_manager)
            .await
            .expect("failed to run taxonomy migration");
    }

    for migration in ProfilesModule.migrations() {
        migration
            .up(&schema_manager)
            .await
            .expect("failed to run profiles migration");
    }

    db
}

#[allow(dead_code)]
pub fn taxonomy_runtime(
    db: &DatabaseConnection,
) -> Option<rustok_profiles::ProfileTaxonomyRuntime> {
    use rustok_taxonomy::{EmbeddedTaxonomyOwnerPort, TaxonomyError, in_process_taxonomy_owner};
    use std::sync::Arc;
    struct Writer(Arc<dyn EmbeddedTaxonomyOwnerPort>);
    #[async_trait::async_trait]
    impl rustok_profiles::ProfileTagWritePort for Writer {
        async fn ensure_profile_tags_in_tx(
            &self,
            txn: &sea_orm::DatabaseTransaction,
            tenant_id: uuid::Uuid,
            locale: &str,
            labels: &[String],
        ) -> Result<Vec<uuid::Uuid>, rustok_api::PortError> {
            self.0
                .ensure_module_tags_in_tx(txn, tenant_id, "profiles", locale, labels)
                .await
                .map_err(|error| match error {
                    TaxonomyError::Database(_) | TaxonomyError::Internal(_) => {
                        rustok_api::PortError::unavailable(
                            "taxonomy.test_unavailable",
                            "Taxonomy unavailable",
                        )
                    }
                    _ => rustok_api::PortError::validation(
                        "taxonomy.test_invalid",
                        "Taxonomy invalid",
                    ),
                })
        }
    }
    let owner = in_process_taxonomy_owner(db.clone(), None);
    Some(rustok_profiles::ProfileTaxonomyRuntime::new(
        owner.clone(),
        Arc::new(Writer(owner)),
    ))
}
