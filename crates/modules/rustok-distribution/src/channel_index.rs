use async_trait::async_trait;
use rustok_channel_ports::postgres_projection::SALES_CHANNEL_QUERY_MATERIALIZED_FRESHNESS;
use rustok_core::events::{
    ContractEventEnvelope, ContractEventPayload, DomainEvent, EventEnvelope, EventHandler,
    HandlerResult,
};
use rustok_core::{
    ModuleEventListenerContext, ModuleEventListenerRegistry, ModuleRuntimeExtensions,
};
use rustok_events::SALES_CHANNEL_INDEX_REFRESH_EVENT_TYPE;
use rustok_index::{
    IndexSourceRefreshEventDelivery, IndexSourceRegistrationError, PostgresIndexSourceFactory,
    PostgresMutationStore, PostgresQueryEntityAdmission, SharedIndexMutationEventRegistry,
    SharedIndexSchemaRegistry, SharedIndexSourceRegistry, persist_index_source_refresh,
    register_index_mutation_event, register_index_schema_source, register_index_source,
    register_postgres_index_query_admission, register_postgres_index_source_factory,
};
use rustok_index_ports::EntityKey;
use sea_orm::DatabaseConnection;

mod source;

use source::{SalesChannelPostgresIndexSource, sales_channel_schema, sales_channel_schema_ref};

pub(crate) const SALES_CHANNEL_INDEX_SOURCE: &str = "sales-channel-postgres-primary";
const SALES_CHANNEL_INDEX_FACTORY: &str = "sales-channel-postgres-primary";

pub(crate) fn register(extensions: &mut ModuleRuntimeExtensions) -> rustok_core::Result<()> {
    if !extensions.contains::<rustok_channel::ChannelRuntimeSelected>() {
        return Ok(());
    }

    let schema = sales_channel_schema().map_err(|error| {
        rustok_core::Error::Validation(format!(
            "selected SalesChannel Index schema construction failed: {error}"
        ))
    })?;
    register_index_schema_source(extensions, "channel", schema).map_err(|error| {
        rustok_core::Error::Validation(format!(
            "selected SalesChannel Index schema registration failed: {error}"
        ))
    })?;
    register_postgres_index_source_factory(
        extensions,
        "channel",
        SALES_CHANNEL_INDEX_FACTORY,
        SalesChannelPostgresIndexSourceFactory,
    )
    .map_err(|error| {
        rustok_core::Error::Validation(format!(
            "selected SalesChannel Index source factory registration failed: {error}"
        ))
    })?;
    let admission = PostgresQueryEntityAdmission::new(SALES_CHANNEL_QUERY_MATERIALIZED_FRESHNESS)
        .map_err(|error| {
        rustok_core::Error::Validation(format!(
            "selected SalesChannel Index query admission construction failed: {error}"
        ))
    })?;
    let schema = sales_channel_schema_ref()
        .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
    register_postgres_index_query_admission(extensions, "channel", schema.clone(), admission)
        .map_err(|error| {
            rustok_core::Error::Validation(format!(
                "selected SalesChannel Index query admission registration failed: {error}"
            ))
        })?;
    register_index_mutation_event(
        extensions,
        "channel",
        SALES_CHANNEL_INDEX_REFRESH_EVENT_TYPE,
        SALES_CHANNEL_INDEX_SOURCE,
        schema,
    )
    .map_err(|error| rustok_core::Error::Validation(error.to_string()))
}

#[derive(Clone, Copy, Debug)]
struct SalesChannelPostgresIndexSourceFactory;

impl PostgresIndexSourceFactory for SalesChannelPostgresIndexSourceFactory {
    fn register_source(
        &self,
        extensions: &mut ModuleRuntimeExtensions,
        db: DatabaseConnection,
    ) -> Result<(), IndexSourceRegistrationError> {
        register_index_source(
            extensions,
            "channel",
            SALES_CHANNEL_INDEX_SOURCE,
            [sales_channel_schema_ref()?],
            SalesChannelPostgresIndexSource::new(db),
        )?;
        Ok(())
    }

    fn register_event_listeners(
        &self,
        registry: &mut ModuleEventListenerRegistry,
        context: &ModuleEventListenerContext<'_>,
    ) {
        registry.register(SalesChannelIndexListener {
            store: PostgresMutationStore::new(context.db.clone()),
            schemas: context
                .extensions
                .get::<SharedIndexSchemaRegistry>()
                .cloned(),
            sources: context
                .extensions
                .get::<SharedIndexSourceRegistry>()
                .cloned(),
            events: context
                .extensions
                .get::<SharedIndexMutationEventRegistry>()
                .cloned(),
        });
    }
}

struct SalesChannelIndexListener {
    store: PostgresMutationStore,
    schemas: Option<SharedIndexSchemaRegistry>,
    sources: Option<SharedIndexSourceRegistry>,
    events: Option<SharedIndexMutationEventRegistry>,
}

#[async_trait]
impl EventHandler for SalesChannelIndexListener {
    fn name(&self) -> &'static str {
        "sales_channel_index"
    }

    fn handles(&self, _: &DomainEvent) -> bool {
        false
    }

    async fn handle(&self, _: &EventEnvelope) -> HandlerResult {
        Err(refusal("sales_channel.index_sealed_delivery_required"))
    }

    fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
        matches!(payload, ContractEventPayload::SalesChannelIndexRefresh(_))
    }

    async fn handle_contract(&self, envelope: &ContractEventEnvelope) -> HandlerResult {
        let invalid = || refusal("sales_channel.index_contract_invalid");
        envelope
            .validate_registered_schema()
            .map_err(|_| invalid())?;
        let ContractEventPayload::SalesChannelIndexRefresh(fact) =
            envelope.payload().map_err(|_| invalid())?
        else {
            return Err(invalid());
        };
        let (Some(schemas), Some(sources), Some(events)) =
            (&self.schemas, &self.sources, &self.events)
        else {
            return Err(refusal("sales_channel.index_capability_unavailable"));
        };
        let delivery = IndexSourceRefreshEventDelivery::new(
            SALES_CHANNEL_INDEX_REFRESH_EVENT_TYPE,
            envelope.id(),
            EntityKey {
                tenant_id: envelope.tenant_id(),
                schema: sales_channel_schema_ref().map_err(|_| invalid())?,
                entity_id: fact.channel_id,
                locale: None,
            },
            fact.source_version,
            (),
        )
        .map_err(|_| invalid())?;
        let schemas = schemas.shared();
        persist_index_source_refresh(&self.store, schemas.as_ref(), sources, events, &delivery)
            .await
            .map_err(|_| refusal("sales_channel.index_refresh_unavailable"))?;
        // Events may acknowledge its delivery only after the source mutation commits.
        Ok(())
    }
}

fn refusal(code: &'static str) -> rustok_core::Error {
    rustok_core::Error::External(code.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_sales_channel_bridge_skips_partial_registry_without_channel_module() {
        let mut extensions = ModuleRuntimeExtensions::default();
        extensions.insert(rustok_index::IndexSchemaSourceCatalog::new());
        extensions.insert(rustok_index::PostgresIndexSourceFactoryCatalog::new());
        register(&mut extensions).unwrap();
        assert!(
            extensions
                .get::<rustok_index::IndexSchemaSourceCatalog>()
                .unwrap()
                .is_empty()
        );
        assert!(
            extensions
                .get::<rustok_index::PostgresIndexSourceFactoryCatalog>()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn selected_sales_channel_bridge_registers_schema_and_factory() {
        let mut extensions = ModuleRuntimeExtensions::default();
        extensions.insert(rustok_channel::ChannelRuntimeSelected);
        extensions.insert(rustok_index::IndexSchemaSourceCatalog::new());
        extensions.insert(rustok_index::PostgresIndexSourceFactoryCatalog::new());
        register(&mut extensions).unwrap();
        let schema = sales_channel_schema().unwrap();
        assert_eq!(
            extensions
                .get::<rustok_index::IndexSchemaSourceCatalog>()
                .unwrap()
                .get(&schema.reference)
                .unwrap()
                .owner_module,
            "channel"
        );
        assert_eq!(
            extensions
                .get::<rustok_index::PostgresIndexSourceFactoryCatalog>()
                .unwrap()
                .len(),
            1
        );
    }
}
