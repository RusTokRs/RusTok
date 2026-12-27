//! Connected read-only Backup command; separate from privileged offline tools.
mod transport;

use rustok_backup_ports::{BackupOverviewRequest, BackupReadPort, valid_archive_digest};
use rustok_cli_core::{
    CliCoreError, CliCoreResult, CommandDescriptor, CommandOutcome, CommandProvider, CommandRequest,
};
use rustok_runtime::RuntimeComposition;

use transport::{ConnectedBackupReader, valid_endpoint};

pub const HOST_TOKEN_ENV: &str = "RUSTOK_BACKUP_HOST_TOKEN";

#[derive(Default)]
pub struct BackupCommandProvider;

pub fn command_provider(_runtime: &RuntimeComposition) -> Box<dyn CommandProvider> {
    Box::new(BackupCommandProvider)
}

fn invalid(message: &'static str) -> CliCoreError {
    CliCoreError::InvalidInput {
        message: message.into(),
    }
}

fn failed(message: &'static str) -> CliCoreError {
    CliCoreError::CommandFailed {
        message: message.into(),
    }
}

fn parse(request: &CommandRequest) -> CliCoreResult<(reqwest::Url, BackupOverviewRequest)> {
    if request.dry_run {
        return Err(CliCoreError::DryRunNotSupported {
            namespace: request.namespace.clone(),
            name: request.name.clone(),
        });
    }
    let options = request
        .args
        .get("options")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| invalid("Expected command options"))?;
    if request
        .args
        .get("positionals")
        .and_then(serde_json::Value::as_array)
        .is_none_or(|args| !args.is_empty())
        || options
            .keys()
            .any(|key| !matches!(key.as_str(), "endpoint" | "limit" | "after"))
    {
        return Err(invalid("Only --endpoint, --limit and --after are accepted"));
    }
    let raw = options
        .get("endpoint")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| invalid("A trusted --endpoint URL is required"))?;
    let endpoint = valid_endpoint(raw).ok_or_else(|| {
        invalid("Expected HTTPS /api/graphql endpoint or numeric loopback HTTP endpoint")
    })?;
    let limit = match options.get("limit") {
        None => 25,
        Some(value) => value
            .as_str()
            .and_then(|value| value.parse::<i32>().ok())
            .filter(|value| (1..=100).contains(value))
            .ok_or_else(|| invalid("Expected --limit 1..=100"))?,
    };
    let after = options
        .get("after")
        .map(|value| {
            value
                .as_str()
                .filter(|cursor| valid_archive_digest(cursor))
                .map(str::to_owned)
                .ok_or_else(|| invalid("Expected --after archive SHA-256 cursor"))
        })
        .transpose()?;
    Ok((endpoint, BackupOverviewRequest { after, limit }))
}

#[async_trait::async_trait]
impl CommandProvider for BackupCommandProvider {
    fn commands(&self) -> Vec<CommandDescriptor> {
        vec![CommandDescriptor::new("backup", "overview",
            "Read the installation Backup catalog and schedule through authenticated host GraphQL")
            .with_explicit_target()]
    }

    async fn execute(&self, request: CommandRequest) -> CliCoreResult<CommandOutcome> {
        if !self
            .commands()
            .iter()
            .any(|command| command.matches(&request.namespace, &request.name))
        {
            return Err(CliCoreError::UnknownCommand {
                namespace: request.namespace,
                name: request.name,
            });
        }
        let (endpoint, query) = parse(&request)?;
        // The credential never enters command args or a printable request.
        let secret = std::env::var(HOST_TOKEN_ENV)
            .map_err(|_| failed("Set RUSTOK_BACKUP_HOST_TOKEN in the process environment"))?;
        let reader = ConnectedBackupReader::new(endpoint, &secret)?;
        let overview =
            reader
                .overview(query)
                .await
                .map_err(|error| CliCoreError::CommandFailed {
                    message: error.to_string(),
                })?;
        let data = serde_json::to_value(overview)
            .map_err(|_| failed("Unable to encode Backup overview"))?;
        Ok(CommandOutcome::success("").with_data(data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(options: serde_json::Value) -> CommandRequest {
        CommandRequest::new(
            "backup",
            "overview",
            json!({"options": options, "positionals": []}),
            false,
        )
    }

    #[test]
    fn explicit_target_rejects_unsafe_urls_and_unknown_inputs_before_credentials() {
        let provider = BackupCommandProvider;
        let descriptor = provider.commands().pop().unwrap();
        assert!(descriptor.uses_explicit_target);
        assert!(!descriptor.requires_workspace);
        for endpoint in [
            "http://example.test/api/graphql",
            "http://localhost/api/graphql",
            "https://user:pass@example.test/api/graphql",
            "https://example.test/api/graphql?secret=unexpected",
            "https://example.test/api/graphql#fragment",
            "https://example.test/other",
            "file:///api/graphql",
        ] {
            assert!(
                parse(&request(json!({"endpoint": endpoint}))).is_err(),
                "{endpoint}"
            );
        }
        for extra in [
            json!({"limit":"0"}),
            json!({"limit":"101"}),
            json!({"after":"nope"}),
            json!({"host_token":"never-in-args"}),
            json!({"tenant_id":"not-authority"}),
        ] {
            let mut options = json!({"endpoint":"https://example.test/api/graphql"});
            options
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(parse(&request(options)).is_err());
        }
        let (_, query) = parse(&request(
            json!({"endpoint":"http://127.0.0.1:12000/api/graphql","limit":"1"}),
        ))
        .unwrap();
        assert_eq!(query.limit, 1);
    }
}
