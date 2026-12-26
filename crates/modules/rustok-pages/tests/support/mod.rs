use rustok_core::events::TransactionalEventBus;
use rustok_modules::DatabaseStaticModuleSettingsReader;
use rustok_pages::PageService;
use sea_orm::DatabaseConnection;

/// Detached fixtures explicitly compose the same Modules participant as the host.
pub fn page_service(db: DatabaseConnection, events: TransactionalEventBus) -> PageService {
    let reader = DatabaseStaticModuleSettingsReader::new(db.clone());
    let host = builder_host(db.clone());
    PageService::new(db, events)
        .with_module_settings(reader)
        .with_builder_computations_host(Some(&host))
}

mod builder;
pub use builder::builder_host;
