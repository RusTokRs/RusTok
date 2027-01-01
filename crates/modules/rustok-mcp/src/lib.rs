/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # rustok-mcp
//!
//! Model Context Protocol (MCP) server adapter and tools for RusToK modules.
//!
//! This crate provides a Model Context Protocol (MCP) server for exploring
//! and interacting with RusToK modules, including Alloy scaffold assistance.

#[cfg(feature = "runtime")]
pub mod access;
#[cfg(feature = "runtime")]
pub mod alloy_authoring;
#[cfg(feature = "runtime")]
pub mod alloy_import;
#[cfg(feature = "runtime")]
pub mod alloy_scaffold;
#[path = "alloy_tools.rs"]
#[cfg(feature = "runtime")]
mod alloy_tools_unchecked;
#[cfg(feature = "runtime")]
pub mod alloy_tools {
    pub use super::alloy_scaffold::AlloyScaffoldError;
    pub use super::alloy_tools_unchecked::{
        ALL_ALLOY_TOOLS, AlloyScaffoldState, ApplyModuleScaffoldRequest,
        ApplyModuleScaffoldResponse, ModuleScaffoldDraftStatus, ReviewModuleScaffoldRequest,
        ReviewModuleScaffoldResponse, ScaffoldModulePreview, ScaffoldModuleRequest,
        ScriptHelperInfo, ScriptHelpersResponse, StageModuleScaffoldResponse, StagedModuleScaffold,
        TOOL_ALLOY_APPLY_MODULE_SCAFFOLD, TOOL_ALLOY_LIST_ENTITY_TYPES,
        TOOL_ALLOY_REVIEW_MODULE_SCAFFOLD, TOOL_ALLOY_SCAFFOLD_MODULE, TOOL_ALLOY_SCRIPT_HELPERS,
        alloy_list_entity_types, alloy_review_module_scaffold, alloy_scaffold_module,
        alloy_script_helpers,
    };

    pub async fn alloy_apply_module_scaffold(
        state: &AlloyScaffoldState,
        context: Option<crate::McpScaffoldDraftRuntimeContext>,
        request: ApplyModuleScaffoldRequest,
    ) -> Result<ApplyModuleScaffoldResponse, AlloyScaffoldError> {
        super::scaffold_workspace::apply_authorized_module_scaffold(state, context, request).await
    }
}
#[cfg(feature = "graphql")]
#[cfg(feature = "runtime")]
pub mod graphql;
#[cfg(feature = "runtime")]
pub mod management;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "migrations")]
mod module;
#[cfg(feature = "persistence")]
#[cfg(feature = "runtime")]
pub mod persistence;
#[cfg(feature = "runtime")]
pub mod runtime;
#[cfg(feature = "runtime")]
pub mod scaffold_workspace;
#[cfg(feature = "runtime")]
pub mod server;
#[cfg(feature = "runtime")]
pub mod tools;

#[cfg(feature = "runtime")]
pub use access::{
    McpAccessContext, McpAccessPolicy, McpActorType, McpAuthorizationDecision, McpIdentity,
    McpToolRequirement, McpWhoAmIResponse, default_tool_requirement,
};
#[cfg(feature = "runtime")]
pub use alloy_authoring::{
    REMOTE_ALLOY_AUTHORING_TOOL_NAMES, TOOL_ALLOY_CHANGE_DELETED_EVIDENCE_RETENTION,
    TOOL_ALLOY_CHANGE_SCRIPT_LIFECYCLE, TOOL_ALLOY_CREATE_SCRIPT, TOOL_ALLOY_DELETE_SCRIPT,
    TOOL_ALLOY_GET_DELETED_EVIDENCE_RETENTION, TOOL_ALLOY_GET_SCRIPT,
    TOOL_ALLOY_LIST_SCRIPT_REVIEWS, TOOL_ALLOY_LIST_SCRIPT_REVISIONS, TOOL_ALLOY_LIST_SCRIPTS,
    TOOL_ALLOY_REVIEW_SCRIPT, TOOL_ALLOY_RUN_SCRIPT, TOOL_ALLOY_RUN_WORKSPACE_TEST,
    TOOL_ALLOY_UPDATE_SCRIPT, TOOL_ALLOY_VALIDATE_SCRIPT, is_remote_alloy_authoring_tool,
};
#[cfg(feature = "alloy-owner")]
pub use alloy_import::import_published_release;
#[cfg(feature = "runtime")]
pub use alloy_import::{
    AlloyPublishedReleaseImportRequest, AlloyPublishedReleaseImportResponse,
    AlloyPublishedReleaseRef, TOOL_ALLOY_IMPORT_PUBLISHED_RELEASE,
};
#[cfg(feature = "runtime")]
pub use alloy_scaffold::{
    AlloyScaffoldError, ApplyModuleScaffoldRequest, ApplyModuleScaffoldResponse,
    ModuleScaffoldDraftStatus, ReviewModuleScaffoldRequest, ReviewModuleScaffoldResponse,
    ScaffoldModuleFile, ScaffoldModulePreview, ScaffoldModuleRequest, StageModuleScaffoldResponse,
    StagedModuleScaffold, apply_staged_scaffold, generate_module_scaffold, scaffold_source_digest,
};
#[cfg(feature = "runtime")]
pub use alloy_tools::{
    ALL_ALLOY_TOOLS, AlloyScaffoldState, TOOL_ALLOY_APPLY_MODULE_SCAFFOLD,
    TOOL_ALLOY_LIST_ENTITY_TYPES, TOOL_ALLOY_REVIEW_MODULE_SCAFFOLD, TOOL_ALLOY_SCAFFOLD_MODULE,
    TOOL_ALLOY_SCRIPT_HELPERS,
};
#[cfg(feature = "runtime")]
pub use management::{
    ApplyMcpModuleScaffoldDraftRequest, ApplyMcpScaffoldDraftCommand,
    BootstrapMcpRemoteSessionRequest, CreateMcpClientCommand, CreateMcpClientRequest,
    CreateMcpClientResponse, McpAuditEventRecord, McpAuditEventResponse, McpAuditQuery,
    McpClientDetailsRecord, McpClientDetailsResponse, McpClientRecord, McpClientSummaryResponse,
    McpManagementAuthorityError, McpManagementContext, McpManagementMutationError,
    McpManagementPort, McpManagementRuntime, McpModuleScaffoldDraftResponse, McpPolicyRecord,
    McpPolicyResponse, McpRemoteBootstrapResponse, McpRemoteToolCallRequest,
    McpRemoteToolCallResponse, McpScaffoldDraftRecord, McpTokenRecord, McpTokenResponse,
    McpTokenSecretResult, RotateMcpTokenCommand, RotateMcpTokenRequest, RotateMcpTokenResponse,
    StageMcpModuleScaffoldDraftRequest, StageMcpScaffoldDraftCommand, UpdateMcpPolicyCommand,
    UpdateMcpPolicyRequest,
};
#[cfg(feature = "runtime")]
pub use runtime::{
    McpAccessResolver, McpAuditSink, McpRuntimeBinding, McpRuntimeError, McpRuntimeResult,
    McpScaffoldDraftRuntimeContext, McpScaffoldDraftStore, McpSessionContext,
    McpToolCallAuditEvent, McpToolCallOutcome, SharedMcpAccessResolver, SharedMcpAuditSink,
    SharedMcpScaffoldDraftStore,
};
#[cfg(feature = "runtime")]
pub use scaffold_workspace::{
    MCP_SCAFFOLD_WORKSPACE_ROOT_ENV, apply_authorized_module_scaffold, authorize_scaffold_workspace,
};
#[cfg(feature = "runtime")]
pub use server::{McpServerConfig, McpServerError, McpServerResult, RusToKMcpServer, serve_stdio};
#[cfg(feature = "runtime")]
pub use tools::{
    MODULE_BLOG, MODULE_CONTENT, MODULE_FORUM, MODULE_PAGES, McpHealthResponse, McpState,
    McpToolError, McpToolResponse, ModuleDetailsResponse, ModuleInfo, ModuleListResponse,
    ModuleLookupRequest, ModuleLookupResponse, ModuleQueryRequest, REGISTRY_TOOL_NAMES,
    RegistryToolInvocationError, TOOL_BLOG_MODULE, TOOL_CONTENT_MODULE, TOOL_FORUM_MODULE,
    TOOL_LIST_MODULES, TOOL_MCP_HEALTH, TOOL_MCP_WHOAMI, TOOL_MODULE_DETAILS, TOOL_MODULE_EXISTS,
    TOOL_PAGES_MODULE, TOOL_QUERY_MODULES, invoke_registry_tool,
};

#[cfg(test)]
#[cfg(feature = "runtime")]
mod contract_tests;

#[cfg(feature = "migrations")]
pub use module::McpModule;
