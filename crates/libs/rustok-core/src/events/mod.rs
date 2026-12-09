pub mod backpressure;
mod bus;
mod consumer;
mod contract_delivery;
mod handler;
mod intake;
mod memory;
mod schema;
mod transactional;
mod transport;
mod types;
pub mod validation;

pub use backpressure::{
    BackpressureConfig, BackpressureController, BackpressureError, BackpressureMetrics,
    BackpressureOwnership, BackpressureState,
};
pub use bus::{EventBus, EventBusStats, PrimaryEventReceiver};
pub use consumer::EventConsumerRuntime;
pub use contract_delivery::AcknowledgedModuleDelivery;
pub use handler::{
    DispatcherConfig, EventDispatcher, EventHandler, HandlerBuilder, HandlerResult,
    RunningDispatcher,
};
pub use intake::{
    MAX_SQL_EVENT_INTAKE_BATCH_SIZE, SqlEventIntakeCursor, SqlEventIntakePage,
    SqlEventIntakeRecord, SqlEventIntakeSource,
};
pub use memory::MemoryTransport;
pub use schema::{EVENT_SCHEMAS, EventSchema, FieldSchema, event_schema};
pub use transactional::TransactionalEventBus;
pub use transport::{
    ContractEventWriteOnceError, EventDispatchFence, EventTransport, ReliabilityLevel,
    TransactionalEventWriter, check_event_dispatch, with_event_dispatch_fence,
};
pub use types::{DomainEvent, EventEnvelope};
// The public handler trait uses these canonical sealed types; expose the same types, not wrappers.
pub use rustok_events::{ContractEventEnvelope, ContractEventPayload};
pub use validation::{EventValidationError, ValidateEvent};
