/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # rustok-content
//!
//! Shared content helpers, richtext validation, locale resolution, and cross-domain
//! content orchestration core for RusToK.

#[cfg(feature = "server")]
pub mod analytics;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "graphql")]
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "server")]
pub mod locale;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub use rustok_content_richtext as richtext;
// Compatibility path for native consumers of the former Content asset
// router. UI delivery is independent of the Content runtime.
#[cfg(feature = "richtext-assets")]
pub use rustok_web::richtext_assets;
#[cfg(feature = "server")]
mod search_consistency;
#[cfg(feature = "server")]
pub mod services;
#[cfg(feature = "server")]
pub mod state_machine;

#[cfg(test)]
#[cfg(feature = "server")]
mod state_machine_proptest;

#[cfg(feature = "server")]
pub use analytics::{ContentCountSnapshot, load_post_stats_snapshot};
#[cfg(feature = "server")]
pub use dto::validation::CONTENT_NODE_KINDS;
#[cfg(feature = "server")]
pub use dto::{
    CreateTagInput, ListTagsFilter, TagListItem, TagResponse, UpdateTagInput, format_single_error,
    format_validation_errors,
};
#[cfg(feature = "server")]
pub use entities::{Body, Node, NodeTranslation};
#[cfg(feature = "server")]
pub use error::{ContentError, ContentResult};
#[cfg(feature = "server")]
pub use locale::{
    ResolvedLocale, available_locales_from, normalize_locale_code, resolve_by_locale,
    resolve_by_locale_with_fallback,
};
#[cfg(feature = "server")]
pub use module::ContentModule;
#[cfg(feature = "server")]
pub use richtext::{
    RichTextError, RichTextErrorCode, RichTextLimits, RichTextProfile, RichTextProfileManifest,
    all_profile_manifests, canonical_json, parse_json, plain_text, profile_from_id, project,
    render_html, validate, validate_and_normalize,
};
#[cfg(feature = "server")]
pub use services::{
    CanonicalRouteResolver, ContentOrchestrationBridge, ContentOrchestrationService,
    ContentRouteResult, DemotePostToTopicInput, DemotePostToTopicOutput, MergeTopicsInput,
    MergeTopicsOutput, OrchestrationResult, PromoteTopicToPostInput, PromoteTopicToPostOutput,
    ResolvedContentRoute, SharedCanonicalRouteResolver, SplitTopicInput, SplitTopicOutput,
    normalize_route,
};
#[cfg(feature = "server")]
pub use state_machine::{Archived, ContentNode, Draft, Published, ToContentStatus};

#[cfg(test)]
#[cfg(feature = "server")]
mod contract_tests;
