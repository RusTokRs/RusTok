//! Selected Inventory native-owner source and real generic Index consumers.
//! All stock conversion stays here; source authority/state remain with Auth/Inventory.

mod backfill_worker;
mod channel_projection;
mod channel_scope;
mod consumer;
mod query_admission;
mod schema;
mod source;
#[cfg(test)]
mod tests;

use rustok_core::{
    ModuleEventListenerContext, ModuleEventListenerRegistry, ModuleRuntimeExtensions,
};
use rustok_index::{
    IndexSourceRegistrationError, PostgresIndexSourceFactory, register_index_mutation_event,
    register_index_schema_source, register_index_source, register_postgres_index_source_factory,
};
use sea_orm::DatabaseConnection;

#[cfg(all(feature = "mod-pricing", feature = "mod-marketplace_listing"))]
pub(crate) use channel_projection::verify_channel_stock_in_index_snapshot;
pub use channel_projection::{
    ChannelStockRefresh, ChannelStockRefreshError, VerifiedChannelStock, channel_stock_entity_id,
    channel_stock_index_schema, publish_channel_stock_to_separate_store,
    read_verified_channel_stock_from_separate_store, refresh_channel_stock_index,
    register_channel_stock_query_admission,
};
pub use channel_scope::{
    ChannelStockBackfillPage, ChannelStockCheckpoint, ChannelStockEventScopes,
    configure_channel_stock_events,
};
pub use query_admission::register_inventory_stock_query_admission;

pub const INVENTORY_STOCK_INDEX_SOURCE: &str = "inventory-stock-primary";
use rustok_inventory::source_history::INVENTORY_SOURCE_CHANGED_EVENT_TYPE;

pub(crate) fn register(extensions: &mut ModuleRuntimeExtensions) -> rustok_core::Result<()> {
    if !extensions.contains::<rustok_inventory::InventoryRuntimeSelected>() {
        return Ok(());
    }
    register_index_schema_source(
        extensions,
        "inventory",
        schema::stock_schema().map_err(invalid)?,
    )
    .map_err(invalid)?;
    register_postgres_index_source_factory(
        extensions,
        "inventory",
        INVENTORY_STOCK_INDEX_SOURCE,
        InventoryStockSourceFactory,
    )
    .map_err(invalid)?;
    register_index_mutation_event(
        extensions,
        "inventory",
        INVENTORY_SOURCE_CHANGED_EVENT_TYPE,
        INVENTORY_STOCK_INDEX_SOURCE,
        schema::schema_ref().map_err(invalid)?,
    )
    .map_err(invalid)
}

struct InventoryStockSourceFactory;

impl PostgresIndexSourceFactory for InventoryStockSourceFactory {
    fn register_source(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
        db: DatabaseConnection,
    ) -> Result<(), IndexSourceRegistrationError> {
        let source = source::InventoryStockSource::new(
            db,
            extensions
                .get::<rustok_auth::WorkerServiceContextRuntime>()
                .cloned(),
        );
        register_index_source(
            extensions,
            "inventory",
            INVENTORY_STOCK_INDEX_SOURCE,
            [schema::schema_ref()?],
            source,
        )?;
        Ok(())
    }

    fn register_event_listeners(
        &self,
        registry: &mut ModuleEventListenerRegistry,
        context: &ModuleEventListenerContext<'_>,
    ) {
        registry.register(consumer::InventoryStockEventHandler::new(context));
    }
}

fn invalid(error: impl std::fmt::Display) -> rustok_core::Error {
    rustok_core::Error::Validation(format!(
        "Selected Inventory Index composition failed: {error}"
    ))
}
