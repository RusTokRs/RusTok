use rustok_api::HostRuntimeContext;
use rustok_core::ModuleRegistry;
use rustok_page_builder::PageBuilderModule;
use sea_orm::DatabaseConnection;

/// Compose the actual registered Page Builder native implementations.
pub fn builder_host(db: DatabaseConnection) -> HostRuntimeContext {
    ModuleRegistry::new()
        .register(PageBuilderModule::new())
        .build_runtime_extensions()
        .expect("Page Builder runtime extensions")
        .apply_to_host_runtime(HostRuntimeContext::new(db))
}
