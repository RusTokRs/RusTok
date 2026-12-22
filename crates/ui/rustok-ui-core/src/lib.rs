/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # RusToK UI Core
//!
//! Framework-agnostic route, input, busy-state, pagination, and presentation contracts
//! shared across RusToK UI adapters and module surfaces.

pub mod admin_document;
pub mod badges;
pub mod css;
pub mod money;
pub mod navigation;
pub mod pagination;
pub mod route_selection;
pub mod selection;
pub mod translation_workflow_route;
pub mod ui;

pub use badges::{UiBadgeTone, status_badge_class, status_badge_tone, ui_badge_container_class};
pub use css::{css_background_accent_class, css_hex_accent_class, normalize_css_hex_color};
pub use money::{format_ui_discount_badge, format_ui_price};
pub use navigation::{
    UiBreadcrumb, UiChildPageEntry, UiNavChild, UiNavGroup, UiNavItem, UiNavigationEntry,
    build_ui_breadcrumbs, build_ui_nav_groups, ui_href_is_active, ui_module_group_icon,
    ui_module_group_order,
};
pub use pagination::{UiPaginationState, UiSortDirection, UiSortState};
pub use route_selection::{
    AdminQueryDependency, AdminQueryKey, AdminRouteQuerySchema, RBAC_ADMIN_ROUTE_SEGMENT,
    admin_route_query_schema, is_legacy_admin_query_key, sanitize_admin_route_query,
};
pub use selection::{UiFilterOperator, UiFilterRule, UiSelectionState};
pub use ui::{
    UiCspNonce, UiEnabledModules, UiRouteContext, UiRouteQueryIntent, UiRouteQueryUpdate,
    UiRouteQueryWrite, apply_ui_query_pairs, decode_single_value_ui_query, encode_ui_query_pairs,
    normalize_optional_ui_text, normalize_required_ui_text, normalize_ui_text, parse_ui_csv,
    route_query_update_for_text, safe_join_url, ui_busy_key, ui_busy_key_last_segment_matches,
    ui_busy_key_matches_action, ui_busy_key_with_id, ui_optional_busy_key_with_id,
    ui_scoped_busy_key,
};

#[cfg(test)]
mod contract_tests;
