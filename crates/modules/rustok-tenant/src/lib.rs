//! # RusToK Tenant Module
//!
//! Multi-tenancy lifecycle and tenant-scoped module-state module for RusToK.
//!
//! Provides tenant CRUD, domain lookup, locale-policy aggregate management,
//! outbox event publishing, and tenant-scoped RBAC permissions.

pub mod dto;
pub mod entities;
pub mod error;
pub mod migrations;
pub mod module;
pub mod ports;
pub mod services;

mod settings_schema;
mod sqlite_active_tenant_cursor;

pub use dto::{CreateTenantInput, TenantModuleResponse, TenantResponse, UpdateTenantInput};
pub use error::TenantError;
pub use module::TenantModule;
pub use ports::{
    PortActor, PortCallPolicy, PortContext, PortError, PortErrorKind,
    ReplaceTenantLocalePolicyRequest, SharedTenantLocalePolicyTransactionPort, TenantLocale,
    TenantLocalePolicyEntry, TenantLocalePolicyPort, TenantLocalePolicyProjection,
    TenantLocalePolicyTransactionPort, TenantReadFactory, TenantReadPort, TenantReadProjection,
    TenantReadRequest, TenantReadSelector, TenantStorefrontReadBinding,
    application_locale_policy_port, in_process_tenant_locale_policy_transaction_port,
    in_process_tenant_storefront_binding, in_process_tenant_storefront_ports,
};
pub use services::{TenantService, TenantStatusProjection};

#[cfg(test)]
mod contract_tests;
