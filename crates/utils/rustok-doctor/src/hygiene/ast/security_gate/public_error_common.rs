//! Shared conventional backend-error binding selector for transport reviews.
use super::binding;
use syn::Pat;

pub(super) fn error_arm(pat: &Pat) -> Option<(&syn::Ident, bool)> {
    let Pat::TupleStruct(pattern) = pat else {
        return None;
    };
    if !pattern.attrs.is_empty() || pattern.qself.is_some() || pattern.elems.len() != 1 {
        return None;
    }
    let inner = pattern.elems.first()?;
    if pattern.path.is_ident("Err") {
        return binding(inner)
            .map(|name| (name, false))
            .or_else(|| internal_variant(inner));
    }
    internal_variant(pat)
}

fn internal_variant(pat: &Pat) -> Option<(&syn::Ident, bool)> {
    let Pat::TupleStruct(pattern) = pat else {
        return None;
    };
    if !pattern.attrs.is_empty()
        || pattern.qself.is_some()
        || pattern.elems.len() != 1
        || pattern.path.segments.len() < 2
    {
        return None;
    }
    let variant = &pattern.path.segments.last()?.ident;
    matches!(
        variant.to_string().as_str(),
        "Database"
            | "Storage"
            | "Backend"
            | "Core"
            | "Rich"
            | "Configuration"
            | "Internal"
            | "Serialization"
            | "Io"
            | "Transport"
            | "Provider"
            | "Network"
    )
    .then_some(())?;
    Some((binding(pattern.elems.first()?)?, true))
}

// Reviewed AiManagementService methods return AiResult. Keep GraphQL and
// native SSR owner selectors synchronized without name-only method inference.
pub(super) fn ai_management_arity(method: &syn::Ident) -> Option<usize> {
    let arity = match method.to_string().as_str() {
        "list_agent_principals"
        | "list_tenant_agent_model_assignments"
        | "list_provider_profiles"
        | "list_tool_profiles"
        | "list_task_profiles"
        | "list_chat_sessions" => 2,
        "list_agent_model_assignments"
        | "list_recent_runs"
        | "get_provider_profile"
        | "chat_session_detail"
        | "create_agent_model_assignment"
        | "create_agent_workflow_run"
        | "deactivate_provider_profile"
        | "create_tool_profile"
        | "create_task_profile"
        | "start_chat_session"
        | "run_task_job"
        | "cancel_run" => 3,
        "create_agent_principal"
        | "update_agent_model_assignment"
        | "list_tool_traces"
        | "update_tool_profile"
        | "update_task_profile"
        | "send_chat_message"
        | "resume_approval"
        | "resolve_agent_workflow_stage_approval" => 4,
        "update_agent_principal" => 5,
        "create_provider_profile" | "test_provider_profile" => 6,
        "update_provider_profile" => 7,
        _ => return None,
    };
    Some(arity)
}
