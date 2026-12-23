/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # RusToK Product Relations Module
//!
//! Merchandising product associations for cross-sells, up-sells, related products,
//! accessories, alternatives, and custom relationship types.
//!
//! ## Responsibilities & Guarantees
//!
//! - **Directed associations**: Directed links between source and target catalog products in the
//!   `product_relations` table.
//! - **Tenant isolation**: Enforces tenant scoping and tenant-coupled foreign keys to source and
//!   target products; self-relations are rejected.
//! - **Contiguous ordering**: Projects a complete, non-negative contiguous ordering `0..N` per
//!   `(tenant_id, product_id, relation_type)`. Native cascades may leave sparse storage sort keys.
//!   Reordering requests must supply the complete group.
//! - **Durable receipts**: Create, update, delete, and reorder commands complete durable owner
//!   receipts inside the same transaction as the write, replaying stored responses on retries.
//! - **Owner-held source lock**: Concurrent ordered writes serialize on their source Product
//!   through the selected native capability, with exact reference integrity enforced by FKs.
//!
//! ## Entry Points
//!
//! - [`ProductRelationsPort`]: Primary port trait for reading, creating, updating, deleting,
//!   and reordering product relations.
//! - [`ProductRelationService`]: Domain application service orchestrating transactions,
//!   validation, pessimistic locking, and receipt logging.
//! - [`ProductRelationsModule`]: Platform module lifecycle and migration provider descriptor.

#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub(crate) mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
pub mod storefront;

#[cfg(test)]
#[cfg(feature = "server")]
mod tests;

#[cfg(feature = "server")]
pub use dto::{
    CreateProductRelationInput, MAX_RELATION_TYPE_LEN, ProductRelationDto, RelationType,
    ReorderProductRelationsInput, UpdateProductRelationInput,
};
#[cfg(feature = "server")]
pub use error::{ProductRelationError, ProductRelationResult};
#[cfg(feature = "server")]
pub use module::ProductRelationsModule;
#[cfg(feature = "server")]
pub use ports::ProductRelationsPort;
#[cfg(feature = "server")]
pub use services::ProductRelationsReadRuntime;
#[cfg(feature = "server")]
pub use services::{
    CREATE_RELATION_OPERATION, DELETE_RELATION_OPERATION, PRODUCT_RELATION_OWNER_SLUG,
    ProductRelationCommandContext, ProductRelationCommandError, ProductRelationService,
    RELATION_CALLER_IDEMPOTENCY_NAMESPACE, REORDER_RELATIONS_OPERATION, UPDATE_RELATION_OPERATION,
    relation_command_error, scoped_caller_idempotency_key,
};

/// Concrete handle types for a host-selected, co-located Product reference proof.
#[cfg(feature = "server")]
pub type NativeProductStructuralReferencePort =
    dyn rustok_product_ports::ProductStructuralReferencePort<
            Transaction = sea_orm::DatabaseTransaction,
            StorageError = sea_orm::DbErr,
        >;
