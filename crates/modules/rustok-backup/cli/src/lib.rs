//! Connected operator commands; separate from privileged offline tools.
mod transport;

use rustok_backup_ports::{
    BackupManualCapturePort, BackupManualCaptureRequest, BackupOverviewRequest, BackupReadPort,
    BackupRecoveryStatusPort, BackupRestoreReviewPort, BackupScheduleChangeRequest,
    BackupSchedulePort, valid_archive_digest,
};
use rustok_cli_core::{
    CliCoreError, CliCoreResult, CommandDescriptor, CommandOutcome, CommandProvider, CommandRequest,
};
use rustok_runtime::RuntimeComposition;
use serde::Serialize;
use serde_json::{Map, Value};
use uuid::Uuid;

use transport::{ConnectedBackupClient, valid_endpoint};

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

#[derive(Debug, Clone, PartialEq, Eq)]
enum ConnectedAction {
    Overview(BackupOverviewRequest),
    RestoreReview(String),
    RecoveryStatus(Uuid),
    ManualSettings,
    Create(BackupManualCaptureRequest),
    Status(Uuid),
    Cancel(Uuid),
    ScheduleSettings,
    ScheduleSet(BackupScheduleChangeRequest),
}

fn required_string<'a>(
    options: &'a Map<String, Value>,
    key: &str,
    message: &'static str,
) -> CliCoreResult<&'a str> {
    options
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(message))
}

fn required_uuid(
    options: &Map<String, Value>,
    key: &str,
    message: &'static str,
) -> CliCoreResult<Uuid> {
    let raw = required_string(options, key, message)?;
    Uuid::parse_str(raw)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string() == raw)
        .ok_or_else(|| invalid(message))
}

fn parse(request: &CommandRequest) -> CliCoreResult<(reqwest::Url, ConnectedAction)> {
    if request.dry_run {
        return Err(CliCoreError::DryRunNotSupported {
            namespace: request.namespace.clone(),
            name: request.name.clone(),
        });
    }
    let options = request
        .args
        .get("options")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("Expected command options"))?;
    if request
        .args
        .get("positionals")
        .and_then(Value::as_array)
        .is_none_or(|args| !args.is_empty())
    {
        return Err(invalid("Backup commands accept named options only"));
    }
    let allowed: &[&str] = match request.name.as_str() {
        "overview" => &["endpoint", "limit", "after"],
        "restore-review" => &["endpoint", "archive_sha256"],
        "recovery-status" => &["endpoint", "operation_id"],
        "manual-settings" | "schedule-settings" => &["endpoint"],
        "create" => &["endpoint", "request_id", "vault_id"],
        "status" | "cancel" => &["endpoint", "request_id"],
        "schedule-set" => &[
            "endpoint",
            "request_id",
            "expected_revision",
            "enabled",
            "first_due_epoch",
            "interval_hours",
            "vault_id",
        ],
        _ => return Err(invalid("Unknown Backup command")),
    };
    if options.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid("Unsupported Backup command option"));
    }
    let raw = required_string(options, "endpoint", "A trusted --endpoint URL is required")?;
    let endpoint = valid_endpoint(raw).ok_or_else(|| {
        invalid("Expected HTTPS /api/graphql endpoint or numeric loopback HTTP endpoint")
    })?;
    let id = || {
        required_uuid(
            options,
            "request_id",
            "A canonical nonzero --request-id UUID is required",
        )
    };
    let vault = || {
        required_uuid(
            options,
            "vault_id",
            "A canonical nonzero --vault-id UUID is required",
        )
    };
    let action = match request.name.as_str() {
        "overview" => {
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
            ConnectedAction::Overview(BackupOverviewRequest { after, limit })
        }
        "restore-review" => {
            let digest = required_string(
                options,
                "archive_sha256",
                "Expected --archive-sha256 archive digest",
            )?;
            if !valid_archive_digest(digest) {
                return Err(invalid("Expected --archive-sha256 archive digest"));
            }
            ConnectedAction::RestoreReview(digest.to_owned())
        }
        "recovery-status" => ConnectedAction::RecoveryStatus(required_uuid(
            options,
            "operation_id",
            "A canonical nonzero --operation-id UUID is required",
        )?),
        "manual-settings" => ConnectedAction::ManualSettings,
        "create" => ConnectedAction::Create(BackupManualCaptureRequest {
            request_id: id()?,
            vault_id: vault()?,
        }),
        "status" => ConnectedAction::Status(id()?),
        "cancel" => ConnectedAction::Cancel(id()?),
        "schedule-settings" => ConnectedAction::ScheduleSettings,
        "schedule-set" => {
            let enabled =
                match required_string(options, "enabled", "Expected --enabled true or false")? {
                    "true" => true,
                    "false" => false,
                    _ => return Err(invalid("Expected --enabled true or false")),
                };
            let raw = required_string(
                options,
                "interval_hours",
                "Expected --interval-hours 1..=168",
            )?;
            let interval_hours = raw
                .parse::<i32>()
                .ok()
                .filter(|value| value.to_string() == raw && (1..=168).contains(value))
                .ok_or_else(|| invalid("Expected --interval-hours 1..=168"))?;
            let change = BackupScheduleChangeRequest {
                request_id: id()?,
                expected_revision: required_string(
                    options,
                    "expected_revision",
                    "Expected --expected-revision canonical decimal",
                )?
                .into(),
                enabled,
                first_due_epoch: required_string(
                    options,
                    "first_due_epoch",
                    "Expected --first-due-epoch UTC epoch seconds",
                )?
                .into(),
                interval_hours,
                vault_id: vault()?,
            };
            change
                .validated_numbers()
                .map_err(|_| invalid("Invalid schedule revision or UTC first due epoch"))?;
            ConnectedAction::ScheduleSet(change)
        }
        _ => return Err(invalid("Unknown Backup command")),
    };
    Ok((endpoint, action))
}

fn outcome<T: Serialize, E: std::fmt::Display>(
    result: Result<T, E>,
) -> CliCoreResult<CommandOutcome> {
    let value = result.map_err(|error| CliCoreError::CommandFailed {
        message: error.to_string(),
    })?;
    let data = serde_json::to_value(value).map_err(|_| failed("Unable to encode Backup result"))?;
    Ok(CommandOutcome::success("").with_data(data))
}

#[async_trait::async_trait]
impl CommandProvider for BackupCommandProvider {
    fn commands(&self) -> Vec<CommandDescriptor> {
        [
            ("overview","Read the installation Backup catalog and schedule through authenticated host GraphQL"),
            ("restore-review","Compare one exact archive with the current native registry; diagnostic only (host Read or Manage)"),
            ("recovery-status","Read one exact recovery journal by UUID; historical evidence only (host Read or Manage)"),
            ("manual-settings","Read the configured manual backup destination (host Manage)"),
            ("create","Submit one exact manual backup request; acceptance is not completed capture (host Manage)"),
            ("status","Read one exact manual backup request by UUID (host Manage)"),
            ("cancel","Cancel an unclaimed manual backup request, never an active capture (host Manage)"),
            ("schedule-settings","Read the installation schedule and enrolled vaults (host Manage)"),
            ("schedule-set","Persist one reviewed schedule revision with an exact request UUID (host Manage)"),
        ].into_iter().map(|(name,summary)|CommandDescriptor::new("backup",name,summary).with_explicit_target()).collect()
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
        let (endpoint, action) = parse(&request)?;
        // The credential never enters command args or a printable request.
        let secret = std::env::var(HOST_TOKEN_ENV)
            .map_err(|_| failed("Set RUSTOK_BACKUP_HOST_TOKEN in the process environment"))?;
        let client = ConnectedBackupClient::new(endpoint, &secret)?;
        match action {
            ConnectedAction::Overview(request) => outcome(client.overview(request).await),
            ConnectedAction::RestoreReview(digest) => outcome(client.review_restore(digest).await),
            ConnectedAction::RecoveryStatus(id) => outcome(client.recovery_status(id).await),
            ConnectedAction::ManualSettings => outcome(client.manual_settings().await),
            ConnectedAction::Create(request) => outcome(client.request_capture(request).await),
            ConnectedAction::Status(id) => outcome(client.capture_status(id).await),
            ConnectedAction::Cancel(id) => outcome(client.cancel_capture(id).await),
            ConnectedAction::ScheduleSettings => outcome(client.settings().await),
            ConnectedAction::ScheduleSet(request) => outcome(client.change_schedule(request).await),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(command: &str, options: Value) -> CommandRequest {
        CommandRequest::new(
            "backup",
            command,
            json!({"options":options,"positionals":[]}),
            false,
        )
    }

    #[test]
    fn explicit_target_rejects_unsafe_urls_and_unknown_inputs_before_credentials() {
        let provider = BackupCommandProvider;
        let descriptors = provider.commands();
        assert_eq!(descriptors.len(), 9);
        assert!(
            descriptors
                .iter()
                .all(|descriptor| descriptor.uses_explicit_target
                    && !descriptor.requires_workspace
                    && !descriptor.supports_dry_run)
        );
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
                parse(&request("overview", json!({"endpoint":endpoint}))).is_err(),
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
            assert!(parse(&request("overview", options)).is_err());
        }
        let sha = "a".repeat(64);
        let endpoint = "https://example.test/api/graphql";
        assert_eq!(
            parse(&request(
                "restore-review",
                json!({"endpoint":endpoint,"archive_sha256":sha})
            ))
            .unwrap()
            .1,
            ConnectedAction::RestoreReview(sha.clone())
        );
        for options in [
            json!({"endpoint":endpoint}),
            json!({"endpoint":endpoint,"archive_sha256":"A".repeat(64)}),
            json!({"endpoint":endpoint,"archive_sha256":"../archive.tar"}),
            json!({"endpoint":endpoint,"archive_sha256":sha,"target_modules":["backup"]}),
            json!({"endpoint":endpoint,"archive_sha256":sha,"force":true}),
            json!({"endpoint":endpoint,"archive_sha256":sha,"tenant_id":"forbidden"}),
        ] {
            assert!(parse(&request("restore-review", options)).is_err());
        }
        let recovery_id = Uuid::new_v4();
        assert_eq!(
            parse(&request(
                "recovery-status",
                json!({"endpoint":endpoint,"operation_id":recovery_id})
            ))
            .unwrap()
            .1,
            ConnectedAction::RecoveryStatus(recovery_id)
        );
        for options in [
            json!({"endpoint":endpoint}),
            json!({"endpoint":endpoint,"operation_id":Uuid::nil()}),
            json!({"endpoint":endpoint,"operation_id":recovery_id,"force":true}),
            json!({"endpoint":endpoint,"operation_id":recovery_id,"tenant_id":"forbidden"}),
        ] {
            assert!(parse(&request("recovery-status", options)).is_err());
        }
        let mut dry = request(
            "restore-review",
            json!({"endpoint":endpoint,"archive_sha256":sha}),
        );
        dry.dry_run = true;
        assert!(parse(&dry).is_err());
        let (_, action) = parse(&request(
            "overview",
            json!({"endpoint":"http://127.0.0.1:12000/api/graphql","limit":"1"}),
        ))
        .unwrap();
        assert_eq!(
            action,
            ConnectedAction::Overview(BackupOverviewRequest {
                after: None,
                limit: 1
            })
        );
    }

    #[test]
    fn connected_mutations_require_explicit_exact_reviewed_payloads() {
        let id = Uuid::new_v4();
        let vault = Uuid::new_v4();
        let endpoint = "https://example.test/api/graphql";
        let create = json!({"endpoint":endpoint,"request_id":id,"vault_id":vault});
        assert_eq!(
            parse(&request("create", create.clone())).unwrap().1,
            ConnectedAction::Create(BackupManualCaptureRequest {
                request_id: id,
                vault_id: vault
            })
        );
        for (command, options) in [
            ("create", json!({"endpoint":endpoint,"vault_id":vault})),
            (
                "create",
                json!({"endpoint":endpoint,"request_id":id,"vault_id":Uuid::nil()}),
            ),
            (
                "create",
                json!({"endpoint":endpoint,"request_id":id,"vault_id":vault,"actor_id":id}),
            ),
            (
                "create",
                json!({"endpoint":endpoint,"request_id":id,"vault_id":vault,"source":"forbidden"}),
            ),
            (
                "status",
                json!({"endpoint":endpoint,"request_id":"not-a-uuid"}),
            ),
            (
                "cancel",
                json!({"endpoint":endpoint,"request_id":id,"claim_id":vault}),
            ),
            (
                "manual-settings",
                json!({"endpoint":endpoint,"vault_id":vault}),
            ),
            (
                "schedule-settings",
                json!({"endpoint":endpoint,"host_token":"never"}),
            ),
        ] {
            assert!(parse(&request(command, options)).is_err(), "{command}");
        }
        for command in ["status", "cancel"] {
            assert!(
                parse(&request(
                    command,
                    json!({"endpoint":endpoint,"request_id":id})
                ))
                .is_ok()
            );
        }
        let mut dry = request("create", create);
        dry.dry_run = true;
        assert!(matches!(
            parse(&dry),
            Err(CliCoreError::DryRunNotSupported { .. })
        ));
        let schedule = json!({"endpoint":endpoint,"request_id":id,"vault_id":vault,"expected_revision":"9007199254740993","enabled":"false","first_due_epoch":"1798329600","interval_hours":"24"});
        let (_, action) = parse(&request("schedule-set", schedule.clone())).unwrap();
        let ConnectedAction::ScheduleSet(change) = action else {
            panic!("wrong action")
        };
        assert_eq!(change.expected_revision, "9007199254740993");
        for (field, value) in [
            ("expected_revision", json!("01")),
            ("first_due_epoch", json!("0")),
            ("enabled", json!("yes")),
            ("interval_hours", json!("169")),
        ] {
            let mut changed = schedule.clone();
            changed[field] = value;
            assert!(parse(&request("schedule-set", changed)).is_err());
        }
    }
}
