//! # RusToK Customer
//!
//! Storefront customer domain module extracted from commerce.
//! Provides customer profile schema, lifecycle services, and transport-neutral
//! read-projection ports for checkout and order snapshots.

#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
mod read_context;
#[cfg(feature = "server")]
pub mod services;

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;

#[cfg(feature = "server")]
pub use dto::{
    CreateCustomerInput, CustomerResponse, CustomerWithProfileResponse, ListCustomersInput,
    UpdateCustomerInput,
};
#[cfg(feature = "server")]
pub use entities::customer as customer_entity;
#[cfg(feature = "server")]
pub use error::{CustomerError, CustomerResult};
#[cfg(feature = "server")]
pub use module::CustomerModule;
#[cfg(feature = "server")]
pub use ports::{
    CustomerListProjectionRequest, CustomerListProjectionResponse, CustomerProfileEnrichment,
    CustomerProfileEnrichmentRequest, CustomerProjectionRequest, CustomerReadPort,
    CustomerUserProjectionRequest,
};
#[cfg(feature = "server")]
pub use read_context::{InProcessCustomerReadPort, in_process_customer_read_port};
#[cfg(feature = "server")]
pub use services::CustomerService;
