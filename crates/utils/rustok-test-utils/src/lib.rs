//! # RusToK Test Utilities
//!
//! This crate provides testing utilities for RusToK modules:
//! - Database setup and teardown utilities
//! - Mock event bus for testing event publishing
//! - Test fixtures for common data types
//! - Helper functions for creating test contexts
//!
//! # Example
//!
//! ```rust
//! use rustok_test_utils::{setup_test_db, mock_event_bus, fixtures::UserFixture};
//! use rustok_core::SecurityContext;
//!
//! #[tokio::test]
//! async fn test_example() {
//!     let db = setup_test_db().await;
//!     let event_bus = mock_event_bus();
//!     let user = UserFixture::admin().build();
//!     let security = SecurityContext::system();
//! }
//! ```

pub mod calls;
pub mod db;
pub mod events;
pub mod fixtures;
pub mod helpers;
#[cfg(feature = "jwt")]
pub mod jwt;
pub mod locale_policy;
pub mod postgres_fixture;
pub mod response;
#[cfg(feature = "translation")]
pub mod translation;

pub use db::{
    assert_postgres_column_contract, assert_postgres_column_missing, assert_postgres_table_missing,
    assert_postgres_url, assert_valid_postgres_database_name, connect_postgres,
    create_postgres_database, drop_postgres_database_if_exists, postgres_database_url,
    setup_test_db, unique_postgres_database_name,
};
#[cfg(feature = "test-transport-fallback")]
pub use events::mock_non_durable_event_bus;
pub use events::{
    MockEventBus, MockEventTransport, mock_event_bus, mock_transactional_event_bus,
    strict_mock_transactional_event_bus,
};
pub use helpers::{
    admin_context, customer_context, json_payload, manager_context, super_admin_context,
    unique_email, unique_slug, unique_test_id, user_context, wait_for, with_roles,
};

#[cfg(test)]
mod contract_tests;
