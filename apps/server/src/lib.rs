/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

#![recursion_limit = "256"]

pub mod auth;
pub mod channels;
pub mod common;
pub mod context;
pub mod controllers;
pub mod error;
pub mod extractors;
pub mod graphql;
pub mod guards;
pub mod host;
pub mod host_authority;
pub mod initializers;
pub mod installer_execution;
pub mod middleware;
pub mod models;
pub mod modules;
pub mod routes;
pub mod services;
pub mod static_settings_localization_registry;
#[cfg(feature = "mod-translation")]
pub mod static_settings_translation_target;
pub mod views;

#[cfg(test)]
mod contract_tests;

// Test-only host composition of the Auth-owned public configuration document.
#[cfg(test)]
#[path = "../../../crates/modules/rustok-auth/tests/support/jwt_keyring.rs"]
mod auth_jwt_fixture;
