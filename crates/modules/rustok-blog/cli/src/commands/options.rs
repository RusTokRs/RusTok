use rustok_cli_core::{CliCoreError, CliCoreResult};
use uuid::Uuid;

pub(crate) fn storage_scope(binding: Uuid) -> CliCoreResult<rustok_blog::StorageScope> {
    rustok_blog::StorageScope::try_from(binding).map_err(|_| CliCoreError::InvalidInput {
        message: "Invalid Blog storage binding".into(),
    })
}

pub(crate) fn parse_optional_tenant_id(
    options: &serde_json::Map<String, serde_json::Value>,
) -> CliCoreResult<Option<Uuid>> {
    parse_optional_uuid(options, "tenant_id", "tenant-id")
}

// Normalized requests can also be constructed directly by CLI providers.
// Never silently prefer one spelling when both select different identities.
pub(crate) fn parse_optional_uuid(
    options: &serde_json::Map<String, serde_json::Value>,
    normalized: &str,
    flag: &str,
) -> CliCoreResult<Option<Uuid>> {
    let parse = |value: &serde_json::Value| -> CliCoreResult<Uuid> {
        let raw = value.as_str().ok_or_else(|| CliCoreError::InvalidInput {
            message: format!("--{flag} must be a UUID string"),
        })?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(CliCoreError::InvalidInput {
                message: format!("--{flag} cannot be empty"),
            });
        }
        let id = Uuid::parse_str(trimmed).map_err(|_| CliCoreError::InvalidInput {
            message: format!("--{flag} '{trimmed}' must be a valid UUID"),
        })?;
        if id.is_nil() {
            return Err(CliCoreError::InvalidInput {
                message: format!("--{flag} cannot be nil UUID"),
            });
        }
        Ok(id)
    };

    let canonical = options.get(normalized).map(&parse).transpose()?;
    let alias = options.get(flag).map(parse).transpose()?;
    match (canonical, alias) {
        (Some(left), Some(right)) if left != right => Err(CliCoreError::InvalidInput {
            message: format!("conflicting values for --{flag}"),
        }),
        (left, right) => Ok(left.or(right)),
    }
}

pub(crate) fn parse_limit(
    options: &serde_json::Map<String, serde_json::Value>,
    default_limit: u32,
    max_limit: u32,
) -> CliCoreResult<u32> {
    let Some(value) = options.get("limit") else {
        return Ok(default_limit);
    };

    let limit = match value {
        serde_json::Value::Number(n) => n.as_u64().ok_or_else(|| CliCoreError::InvalidInput {
            message: "--limit must be a positive integer".to_string(),
        })?,
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            trimmed
                .parse::<u64>()
                .map_err(|_| CliCoreError::InvalidInput {
                    message: format!("invalid integer value for --limit: '{trimmed}'"),
                })?
        }
        _ => {
            return Err(CliCoreError::InvalidInput {
                message: "--limit must be a positive integer".to_string(),
            });
        }
    };

    if limit == 0 {
        return Err(CliCoreError::InvalidInput {
            message: "--limit must be a positive integer".to_string(),
        });
    }

    if limit > u64::from(max_limit) {
        return Err(CliCoreError::InvalidInput {
            message: format!("--limit cannot exceed {max_limit}"),
        });
    }

    Ok(limit as u32)
}
