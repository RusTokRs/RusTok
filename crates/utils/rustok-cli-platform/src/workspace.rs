use std::time::Duration;

use rustok_api::{PortActor, PortContext};
use rustok_cli_core::{
    CliCoreError, CliCoreResult, CommandDescriptor, CommandOutcome, CommandProvider,
    CommandRequest, CommandWorkspace,
};
use rustok_runtime::RuntimeComposition;
use rustok_tenant::{TenantReadFactory, TenantReadRequest, TenantReadSelector};
use uuid::Uuid;

const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Add host resolution only to providers declaring workspace commands.
/// Discovery never needs a database or performs a metadata read.
pub fn bind_command_workspace(
    runtime: &RuntimeComposition,
    provider: Box<dyn CommandProvider>,
) -> Box<dyn CommandProvider> {
    let commands = provider.commands();
    if !commands.iter().any(|command| command.requires_workspace) {
        return provider;
    }
    Box::new(ScopedProvider {
        runtime: runtime.clone(),
        provider,
        commands,
    })
}

struct ScopedProvider {
    runtime: RuntimeComposition,
    provider: Box<dyn CommandProvider>,
    commands: Vec<CommandDescriptor>,
}

#[async_trait::async_trait]
impl CommandProvider for ScopedProvider {
    fn commands(&self) -> Vec<CommandDescriptor> {
        self.commands.clone()
    }

    async fn execute(&self, request: CommandRequest) -> CliCoreResult<CommandOutcome> {
        let Some(command) = self
            .commands
            .iter()
            .find(|command| command.matches(&request.namespace, &request.name))
        else {
            return Err(CliCoreError::UnknownCommand {
                namespace: request.namespace,
                name: request.name,
            });
        };
        if !command.requires_workspace {
            return self.provider.execute(request).await;
        }
        let workspace = resolve_workspace(&self.runtime, &request).await?;
        self.provider.execute_in_workspace(request, workspace).await
    }
}

async fn resolve_workspace(
    runtime: &RuntimeComposition,
    request: &CommandRequest,
) -> CliCoreResult<CommandWorkspace> {
    let options = request
        .args
        .get("options")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| CliCoreError::InvalidInput {
            message: "Expected normalized command options".into(),
        })?;
    let id = required_uuid(options, "tenant_id")?;
    let failed = |message: &str| CliCoreError::CommandFailed {
        message: message.to_owned(),
    };
    let host = runtime
        .require_host()
        .map_err(|error| failed(&error.to_string()))?;
    let factory = host
        .shared_get::<TenantReadFactory<_>>()
        .ok_or_else(|| failed("Tenant read provider is unavailable"))?;
    let reader = (factory.0)(host.db_clone());
    let context = PortContext::new(
        id.to_string(),
        PortActor::system(),
        "en",
        format!("{}-{}", request.namespace, request.name),
    )
    .with_deadline(READ_TIMEOUT);
    let tenant = tokio::time::timeout(
        READ_TIMEOUT,
        reader.read_tenant(
            context,
            TenantReadRequest {
                selector: TenantReadSelector::Id(id),
                // Maintenance commands also target inactive installations.
                include_inactive: true,
            },
        ),
    )
    .await
    .map_err(|_| failed("Workspace metadata read timed out"))?
    .map_err(|error| failed(&error.to_string()))?;
    if tenant.id != id {
        return Err(failed("Tenant read returned a different workspace"));
    }
    Ok(CommandWorkspace {
        id,
        slug: tenant.slug,
        default_locale: tenant.default_locale,
    })
}

fn required_uuid(
    options: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> CliCoreResult<Uuid> {
    options
        .get(key)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| CliCoreError::InvalidInput {
            message: format!("--{key} is required"),
        })
        .and_then(|raw| {
            Uuid::parse_str(raw).map_err(|_| CliCoreError::InvalidInput {
                message: format!("--{key} must be a UUID"),
            })
        })
        .and_then(|uuid| {
            if uuid.is_nil() {
                Err(CliCoreError::InvalidInput {
                    message: format!("--{key} must not be nil"),
                })
            } else {
                Ok(uuid)
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn test_required_uuid_parsing() {
        let mut map = serde_json::Map::new();
        assert!(required_uuid(&map, "tenant_id").is_err());

        map.insert("tenant_id".to_string(), json!("not-a-uuid"));
        assert!(required_uuid(&map, "tenant_id").is_err());

        let id = Uuid::new_v4();
        map.insert("tenant_id".to_string(), json!(id.to_string()));
        assert_eq!(required_uuid(&map, "tenant_id").unwrap(), id);
    }
    #[test]
    fn test_required_uuid_rejects_nil_uuid() {
        let mut options = serde_json::Map::new();
        options.insert(
            "tenant_id".to_string(),
            serde_json::Value::String(Uuid::nil().to_string()),
        );
        let err = super::required_uuid(&options, "tenant_id").unwrap_err();
        assert!(matches!(err, CliCoreError::InvalidInput { .. }));
    }
}
