//! # RusToK CLI Core
//!
//! Core traits and data structures for the RusToK platform CLI runner and module command providers.
//! Decouples command discovery and execution semantics from terminal argument parsing.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommandDescriptor {
    pub namespace: String,
    pub name: String,
    pub summary: String,
    pub supports_dry_run: bool,
    /// The provider owns any target setup and must not inherit the CLI host runtime.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uses_explicit_target: bool,
    /// Host dispatch needs a resolved workspace. This is not an operator grant.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requires_workspace: bool,
}

impl CommandDescriptor {
    pub fn new(
        namespace: impl Into<String>,
        name: impl Into<String>,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            namespace: namespace.into(),
            name: name.into(),
            summary: summary.into(),
            supports_dry_run: false,
            uses_explicit_target: false,
            requires_workspace: false,
        }
    }

    pub fn with_dry_run(mut self) -> Self {
        self.supports_dry_run = true;
        self
    }

    pub fn with_workspace(mut self) -> Self {
        self.requires_workspace = true;
        self
    }

    pub fn with_explicit_target(mut self) -> Self {
        self.uses_explicit_target = true;
        self
    }

    pub fn matches(&self, namespace: &str, name: &str) -> bool {
        self.namespace == namespace && self.name == name
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommandRequest {
    pub namespace: String,
    pub name: String,
    pub args: serde_json::Value,
    pub dry_run: bool,
}

impl CommandRequest {
    pub fn new(
        namespace: impl Into<String>,
        name: impl Into<String>,
        args: serde_json::Value,
        dry_run: bool,
    ) -> Self {
        Self {
            namespace: namespace.into(),
            name: name.into(),
            args,
            dry_run,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommandOutcome {
    pub exit_code: i32,
    pub message: String,
    pub data: serde_json::Value,
}

impl CommandOutcome {
    pub fn new(exit_code: i32, message: impl Into<String>, data: serde_json::Value) -> Self {
        Self {
            exit_code,
            message: message.into(),
            data,
        }
    }

    pub fn success(message: impl Into<String>) -> Self {
        Self {
            exit_code: 0,
            message: message.into(),
            data: serde_json::Value::Null,
        }
    }

    pub fn failure(exit_code: i32, message: impl Into<String>) -> Self {
        Self {
            exit_code,
            message: message.into(),
            data: serde_json::Value::Null,
        }
    }

    pub fn is_success(&self) -> bool {
        self.exit_code == 0
    }

    pub fn with_data(mut self, data: serde_json::Value) -> Self {
        self.data = data;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CliCoreError {
    #[error("unknown command: {namespace} {name}")]
    UnknownCommand { namespace: String, name: String },
    #[error("invalid command input: {message}")]
    InvalidInput { message: String },
    #[error("command failed: {message}")]
    CommandFailed { message: String },
    #[error("command {namespace} {name} does not support --dry-run")]
    DryRunNotSupported { namespace: String, name: String },
}

pub type CliCoreResult<T> = Result<T, CliCoreError>;

/// Host-resolved metadata for one command. Never deserialize this from CLI arguments.
#[derive(Debug, Clone)]
pub struct CommandWorkspace {
    pub id: uuid::Uuid,
    pub slug: String,
    pub default_locale: String,
}

impl CommandWorkspace {
    /// Project the resolved workspace into the existing flat CLI report format.
    /// Command payloads cannot override the host's identity fields.
    pub fn report(&self, mut payload: serde_json::Value) -> CliCoreResult<serde_json::Value> {
        let fields = payload
            .as_object_mut()
            .ok_or_else(|| CliCoreError::CommandFailed {
                message: "A workspace report must be a JSON object".into(),
            })?;
        fields.insert("tenant_id".into(), self.id.to_string().into());
        fields.insert("tenant_slug".into(), self.slug.clone().into());
        fields.insert(
            "tenant_default_locale".into(),
            self.default_locale.clone().into(),
        );
        Ok(payload)
    }
}

#[async_trait::async_trait]
pub trait CommandProvider: Send + Sync {
    fn commands(&self) -> Vec<CommandDescriptor>;

    async fn execute_in_workspace(
        &self,
        _request: CommandRequest,
        _workspace: CommandWorkspace,
    ) -> CliCoreResult<CommandOutcome> {
        Err(CliCoreError::CommandFailed {
            message: "Command does not implement workspace execution".into(),
        })
    }

    async fn execute(&self, request: CommandRequest) -> CliCoreResult<CommandOutcome> {
        Err(CliCoreError::UnknownCommand {
            namespace: request.namespace,
            name: request.name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{CliCoreError, CommandDescriptor, CommandProvider, CommandRequest};

    struct DiscoveryOnlyProvider;

    #[async_trait::async_trait]
    impl CommandProvider for DiscoveryOnlyProvider {
        fn commands(&self) -> Vec<CommandDescriptor> {
            vec![CommandDescriptor::new("test", "noop", "No-op command")]
        }
    }

    #[tokio::test]
    async fn discovery_only_provider_reports_unknown_execution_by_default() {
        let provider = DiscoveryOnlyProvider;
        let error = provider
            .execute(CommandRequest {
                namespace: "test".to_string(),
                name: "noop".to_string(),
                args: serde_json::Value::Null,
                dry_run: false,
            })
            .await
            .unwrap_err();

        assert!(matches!(
            error,
            CliCoreError::UnknownCommand { namespace, name }
                if namespace == "test" && name == "noop"
        ));
    }
}

#[cfg(test)]
mod contract_tests;
