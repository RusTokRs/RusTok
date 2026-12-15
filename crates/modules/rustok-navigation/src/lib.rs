/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # rustok-navigation
//!
//! Canonical platform owner of localized navigation menus and channel slot bindings in RusToK.
//!
//! # Architecture and Guidelines
//!
//! This crate follows Fluid Backend Architecture (FBA).
//! For design and implementation standards, see:
//! - [Backend Module Implementation Guide](https://github.com/RusTokRs/RusTok/blob/main/docs/backend/module-backend-implementation.md)
//! - [Module Platform Overview](https://github.com/RusTokRs/RusTok/blob/main/docs/modules/overview.md)

#[cfg(feature = "server")]
pub mod controllers;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "server")]
pub mod http;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod openapi;
#[cfg(feature = "server")]
pub mod services;

#[cfg(feature = "server")]
mod translation_evidence;
#[cfg(feature = "server")]
mod translation_target;

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;
#[cfg(test)]
#[cfg(feature = "server")]
mod translation_target_tests;

#[cfg(feature = "server")]
pub use dto::{
    ActiveMenuBindingResponse, BindActiveMenuInput, CreateMenuInput, MenuItemInput,
    MenuItemResponse, MenuItemTranslationInput, MenuLocation, MenuResponse, MenuTranslationInput,
};

#[cfg(feature = "server")]
pub use entities::{Menu, MenuBinding, MenuItem};
#[cfg(feature = "server")]
pub use error::{NavigationError, NavigationResult};
#[cfg(feature = "server")]
pub use graphql::{NavigationMutation, NavigationQuery};
#[cfg(feature = "server")]
pub use module::NavigationModule;
#[cfg(feature = "server")]
pub use services::channel_availability::public_menu_available_from_host;
#[cfg(feature = "server")]
pub use services::{
    MENU_LOCALE_NOT_FOUND_ERROR_CODE, MENU_TRANSLATION_INTEGRITY_ERROR_CODE, MenuBindingService,
    MenuService,
};
#[cfg(feature = "server")]
pub use translation_target::NavigationMenuTranslationTargetProvider;
