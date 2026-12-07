use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rustok_iggy::IggyTransport;
use rustok_iggy::config::{IggyConfig, IggyMode};
use rustok_iggy_connector::{
    ConnectorConfig, ExternalConnector, IggyConnector, IggyConnectorConfigurationSnapshot,
    IggyConnectorSettingsInput,
};
use rustok_secrets::{
    EnvResolver, MountedFileResolver, SecretAccessPolicy, SecretRef, SecretResolverRegistry,
};
use sea_orm::{EntityTrait, Set, sea_query::OnConflict};
use url::Url;
use uuid::Uuid;

use crate::models::_entities::iggy_connector_settings::{self, Entity, Model};
use crate::services::event_transport_factory::EventRuntime;
use crate::services::server_runtime_context::ServerRuntimeContext;

const SINGLETON_ID: i32 = 1;
const ENV_RESOLVER: &str = "env";
const MOUNTED_FILE_RESOLVER: &str = "mounted_file";
const SECRET_MOUNT_ROOT_ENV: &str = "RUSTOK_IGGY_SECRET_MOUNT_ROOT";
const CONNECTION_CHECK_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub enum IggyConnectorSettingsError {
    #[error("Iggy connector mode must be bundled or external")]
    InvalidMode,
    #[error("{0}")]
    InvalidConfiguration(String),
    #[error("Iggy connector settings database error: {0}")]
    Database(#[from] sea_orm::DbErr),
}

pub struct IggyConnectorSettingsService;

impl IggyConnectorSettingsService {
    pub async fn configuration(
        ctx: &ServerRuntimeContext,
    ) -> Result<IggyConnectorConfigurationSnapshot, IggyConnectorSettingsError> {
        let stored = Entity::find_by_id(SINGLETON_ID).one(ctx.db()).await?;
        let active_mode = ctx
            .shared_get::<Arc<EventRuntime>>()
            .and_then(|runtime| runtime.iggy_mode.clone());
        let desired_mode = match stored.as_ref() {
            Some(settings) => parse_mode(&settings.mode)?,
            None => ctx.settings().events.iggy.mode.clone(),
        };
        let bundled_supported = rustok_iggy_connector::bundled_runtime_supported();
        let bundled_available =
            bundled_supported && executable_exists(&ctx.settings().events.iggy.bundled.executable);
        let (addresses, username, resolver, key, tls_enabled, tls_domain) =
            external_snapshot(ctx, stored.as_ref());
        let desired_config = resolve_config(ctx, stored.as_ref()).await;
        let restart_required = active_mode.as_ref().is_some_and(|active| {
            active != &desired_mode
                || desired_config.as_ref().is_ok_and(|desired| {
                    desired.mode == IggyMode::External
                        && ctx
                            .shared_get::<Arc<IggyTransport>>()
                            .is_some_and(|transport| {
                                transport.config().external != desired.external
                            })
                })
        });
        let configuration_error = desired_config.err().map(|error| error.to_string());

        Ok(IggyConnectorConfigurationSnapshot {
            active_mode: active_mode
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| "inactive".to_string()),
            desired_mode: desired_mode.to_string(),
            bundled_supported,
            bundled_available,
            external_addresses: addresses,
            external_username: username,
            password_resolver: resolver,
            password_key: key.clone(),
            password_configured: !key.trim().is_empty(),
            tls_enabled,
            tls_domain,
            configured: configuration_error.is_none(),
            configuration_error,
            restart_required,
        })
    }

    pub async fn save(
        ctx: &ServerRuntimeContext,
        input: IggyConnectorSettingsInput,
        actor_id: Uuid,
        actor_tenant_id: Uuid,
    ) -> Result<(), IggyConnectorSettingsError> {
        let mode = parse_mode(&input.mode)?;
        use iggy_connector_settings::Column;
        let mut settings = iggy_connector_settings::ActiveModel {
            id: Set(SINGLETON_ID),
            mode: Set(mode.to_string()),
            external_addresses: Set(serde_json::json!([])),
            external_username: Set(String::new()),
            tls_enabled: Set(false),
            updated_by: Set(Some(actor_id)),
            ..Default::default()
        };
        let mut columns = vec![Column::Mode, Column::UpdatedBy, Column::UpdatedAt];
        if mode == IggyMode::External {
            let addresses = normalize_addresses(input.external_addresses)?;
            let username = input.external_username.trim().to_string();
            let resolver = input.password_resolver.trim().to_string();
            let key = input.password_key.trim().to_string();
            let tls_domain = normalize_optional(input.tls_domain);
            validate_external_fields(
                &addresses,
                &username,
                &resolver,
                &key,
                input.tls_enabled,
                tls_domain.as_deref(),
            )?;
            let password = resolve_password(ctx, actor_tenant_id, &resolver, &key).await?;
            let mut config = ctx.settings().events.iggy.clone();
            config.mode = IggyMode::External;
            config.external.addresses.clone_from(&addresses);
            config.external.protocol = "tcp".to_string();
            config.external.username = username.clone();
            config.external.password = password;
            config.external.tls_enabled = input.tls_enabled;
            config.external.tls_domain = tls_domain.clone();
            validate_external_connection(&config)?;
            check_external_connection(&config).await?;
            settings.external_addresses = Set(serde_json::json!(addresses));
            settings.external_username = Set(username);
            settings.password_resolver = Set(nonempty(resolver));
            settings.password_key = Set(nonempty(key));
            settings.secret_tenant_id = Set(Some(actor_tenant_id));
            settings.tls_enabled = Set(input.tls_enabled);
            settings.tls_domain = Set(tls_domain);
            columns.extend([
                Column::ExternalAddresses,
                Column::ExternalUsername,
                Column::PasswordResolver,
                Column::PasswordKey,
                Column::SecretTenantId,
                Column::TlsEnabled,
                Column::TlsDomain,
            ]);
        } else {
            validate_bundled(&ctx.settings().events.iggy)?;
        }

        let now: chrono::DateTime<chrono::FixedOffset> = chrono::Utc::now().into();
        settings.created_at = Set(now);
        settings.updated_at = Set(now);
        Entity::insert(settings)
            .on_conflict(
                OnConflict::column(Column::Id)
                    .update_columns(columns)
                    .to_owned(),
            )
            .exec_without_returning(ctx.db())
            .await?;
        Ok(())
    }

    pub async fn resolved_config(
        ctx: &ServerRuntimeContext,
    ) -> Result<IggyConfig, IggyConnectorSettingsError> {
        let stored = Entity::find_by_id(SINGLETON_ID).one(ctx.db()).await?;
        resolve_config(ctx, stored.as_ref()).await
    }

    pub async fn readiness_error(ctx: &ServerRuntimeContext) -> Option<String> {
        let stored = match Entity::find_by_id(SINGLETON_ID).one(ctx.db()).await {
            Ok(stored) => stored,
            Err(error) => return Some(format!("cannot read connector settings: {error}")),
        };
        resolve_config(ctx, stored.as_ref())
            .await
            .err()
            .map(|error| error.to_string())
    }
}

async fn resolve_config(
    ctx: &ServerRuntimeContext,
    stored: Option<&Model>,
) -> Result<IggyConfig, IggyConnectorSettingsError> {
    match stored {
        Some(settings) => resolved_stored_config(ctx, settings).await,
        None => resolved_deployment_config(&ctx.settings().events.iggy),
    }
}

async fn resolved_stored_config(
    ctx: &ServerRuntimeContext,
    stored: &Model,
) -> Result<IggyConfig, IggyConnectorSettingsError> {
    let mut config = ctx.settings().events.iggy.clone();
    config.mode = parse_mode(&stored.mode)?;
    match config.mode {
        IggyMode::Bundled => validate_bundled(&config)?,
        IggyMode::External => {
            let addresses = addresses_from_model(stored)?;
            let resolver = stored.password_resolver.as_deref().unwrap_or_default();
            let key = stored.password_key.as_deref().unwrap_or_default();
            let tenant_id = stored.secret_tenant_id.ok_or_else(|| {
                IggyConnectorSettingsError::InvalidConfiguration(
                    "external password secret owner is missing".to_string(),
                )
            })?;
            validate_external_fields(
                &addresses,
                &stored.external_username,
                resolver,
                key,
                stored.tls_enabled,
                stored.tls_domain.as_deref(),
            )?;
            let password = resolve_password(ctx, tenant_id, resolver, key).await?;
            config.external.addresses = addresses;
            config.external.protocol = "tcp".to_string();
            config.external.username = stored.external_username.clone();
            config.external.password = password;
            config.external.tls_enabled = stored.tls_enabled;
            config.external.tls_domain = stored.tls_domain.clone();
            validate_external_connection(&config)?;
        }
    }
    Ok(config)
}

fn resolved_deployment_config(
    config: &IggyConfig,
) -> Result<IggyConfig, IggyConnectorSettingsError> {
    let mut config = config.clone();
    match config.mode {
        IggyMode::Bundled => validate_bundled(&config)?,
        IggyMode::External => {
            config.external.addresses = normalize_addresses(config.external.addresses)?;
            validate_external_fields(
                &config.external.addresses,
                &config.external.username,
                "deployment",
                "configured",
                config.external.tls_enabled,
                config.external.tls_domain.as_deref(),
            )?;
            validate_external_connection(&config)?;
        }
    }
    Ok(config)
}

fn validate_external_connection(config: &IggyConfig) -> Result<(), IggyConnectorSettingsError> {
    if config.external.password.is_empty() {
        return Err(IggyConnectorSettingsError::InvalidConfiguration(
            "external password is not configured".to_string(),
        ));
    }
    rustok_iggy_connector::ConnectorConfig::from(config)
        .external
        .validate_connection_settings()
        .map_err(|error| IggyConnectorSettingsError::InvalidConfiguration(error.to_string()))
}

async fn check_external_connection(config: &IggyConfig) -> Result<(), IggyConnectorSettingsError> {
    // The configuration form checks SDK authentication without creating broker topology.
    let connector = ExternalConnector::new();
    let config = ConnectorConfig::from(config);
    let result = tokio::time::timeout(CONNECTION_CHECK_TIMEOUT, async {
        connector.connect(&config).await?;
        connector.shutdown().await
    })
    .await;
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(IggyConnectorSettingsError::InvalidConfiguration(
            "Unable to connect to external Iggy. Check the addresses, credentials and TLS settings."
                .to_string(),
        )),
        Err(_) => Err(IggyConnectorSettingsError::InvalidConfiguration(
            "External Iggy connection check timed out.".to_string(),
        )),
    }
}

fn validate_bundled(config: &IggyConfig) -> Result<(), IggyConnectorSettingsError> {
    if !rustok_iggy_connector::bundled_runtime_supported() {
        return Err(IggyConnectorSettingsError::InvalidConfiguration(
            "bundled Iggy is unavailable in this build or operating system; select external mode"
                .to_string(),
        ));
    }
    if config.bundled.data_dir.trim().is_empty() {
        return Err(IggyConnectorSettingsError::InvalidConfiguration(
            "bundled Iggy data directory is not configured".to_string(),
        ));
    }
    if !executable_exists(&config.bundled.executable) {
        return Err(IggyConnectorSettingsError::InvalidConfiguration(format!(
            "bundled Iggy artifact `{}` is not installed",
            config.bundled.executable
        )));
    }
    Ok(())
}

fn executable_exists(executable: &str) -> bool {
    if executable.is_empty() {
        return false;
    }
    let path = Path::new(executable);
    if path.file_name() != Some(std::ffi::OsStr::new(executable)) {
        return executable_file(path);
    }
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths)
                .map(|directory| directory.join(executable))
                .any(|candidate| executable_file(&candidate))
        })
        .unwrap_or(false)
}

fn executable_file(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn validate_external_fields(
    addresses: &[String],
    username: &str,
    resolver: &str,
    key: &str,
    tls_enabled: bool,
    tls_domain: Option<&str>,
) -> Result<(), IggyConnectorSettingsError> {
    if addresses.is_empty() {
        return Err(IggyConnectorSettingsError::InvalidConfiguration(
            "at least one external Iggy address is required".to_string(),
        ));
    }
    for address in addresses {
        validate_address(address)?;
    }
    if username.trim().is_empty() {
        return Err(IggyConnectorSettingsError::InvalidConfiguration(
            "external Iggy username is required".to_string(),
        ));
    }
    if resolver.trim().is_empty() || key.trim().is_empty() {
        return Err(IggyConnectorSettingsError::InvalidConfiguration(
            "external Iggy password secret reference is required".to_string(),
        ));
    }
    if tls_enabled && tls_domain.is_some_and(|domain| domain.trim().is_empty()) {
        return Err(IggyConnectorSettingsError::InvalidConfiguration(
            "TLS domain must not be blank".to_string(),
        ));
    }
    Ok(())
}

fn validate_address(address: &str) -> Result<(), IggyConnectorSettingsError> {
    let invalid = || {
        // Do not echo the submitted value: a mistakenly supplied URL may
        // contain credentials or other sensitive information.
        IggyConnectorSettingsError::InvalidConfiguration(
            "invalid external Iggy address; expected host:port with a nonzero port".to_string(),
        )
    };
    let address = address.trim();
    if address.chars().any(|character| {
        character.is_whitespace()
            || character.is_control()
            || matches!(character, '@' | '/' | '?' | '#' | '\\')
    }) {
        return Err(invalid());
    }
    let url = Url::parse(&format!("tcp://{address}")).map_err(|_| invalid())?;
    if url.host_str().is_none_or(str::is_empty)
        || matches!(url.port(), None | Some(0))
        || !url.username().is_empty()
        || url.password().is_some()
        || !url.path().is_empty()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    Ok(())
}

fn normalize_addresses(addresses: Vec<String>) -> Result<Vec<String>, IggyConnectorSettingsError> {
    let mut normalized = addresses
        .into_iter()
        .map(|address| address.trim().to_string())
        .filter(|address| !address.is_empty())
        .collect::<Vec<_>>();
    // The connector attempts endpoints in order; keep the operator's
    // preferred broker first while eliminating repeated addresses.
    let mut seen = std::collections::HashSet::new();
    normalized.retain(|address| seen.insert(address.clone()));
    for address in &normalized {
        validate_address(address)?;
    }
    Ok(normalized)
}

fn addresses_from_model(model: &Model) -> Result<Vec<String>, IggyConnectorSettingsError> {
    let addresses = serde_json::from_value::<Vec<String>>(model.external_addresses.clone())
        .map_err(|_| {
            IggyConnectorSettingsError::InvalidConfiguration(
                "stored external Iggy addresses are invalid".to_string(),
            )
        })?;
    normalize_addresses(addresses)
}

fn external_snapshot(
    ctx: &ServerRuntimeContext,
    stored: Option<&Model>,
) -> (Vec<String>, String, String, String, bool, Option<String>) {
    match stored.filter(|settings| settings.secret_tenant_id.is_some()) {
        Some(settings) => (
            addresses_from_model(settings).unwrap_or_default(),
            settings.external_username.clone(),
            settings.password_resolver.clone().unwrap_or_default(),
            settings.password_key.clone().unwrap_or_default(),
            settings.tls_enabled,
            settings.tls_domain.clone(),
        ),
        None => (
            ctx.settings().events.iggy.external.addresses.clone(),
            ctx.settings().events.iggy.external.username.clone(),
            "deployment".to_string(),
            if ctx.settings().events.iggy.external.password.is_empty() {
                String::new()
            } else {
                "configured".to_string()
            },
            ctx.settings().events.iggy.external.tls_enabled,
            ctx.settings().events.iggy.external.tls_domain.clone(),
        ),
    }
}

async fn resolve_password(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
    resolver: &str,
    key: &str,
) -> Result<String, IggyConnectorSettingsError> {
    let reference = SecretRef {
        resolver: resolver.to_string(),
        key: key.to_string(),
    };
    let registry = if let Some(registry) = ctx.shared_get::<SecretResolverRegistry>() {
        registry
    } else {
        local_secret_registry(resolver, key)?
    };
    let password = registry
        .resolve_for_tenant(tenant_id, &reference)
        .await
        .map_err(|error| {
            IggyConnectorSettingsError::InvalidConfiguration(format!(
                "external Iggy password secret cannot be resolved: {error}"
            ))
        })?;
    use rustok_secrets::ExposeSecret;
    Ok(password.expose_secret().to_string())
}

fn local_secret_registry(
    resolver: &str,
    key: &str,
) -> Result<SecretResolverRegistry, IggyConnectorSettingsError> {
    let policy = SecretAccessPolicy::Exact(vec![key.to_string()]);
    let builder = SecretResolverRegistry::builder();
    let builder = match resolver {
        ENV_RESOLVER => builder.resolver(ENV_RESOLVER, EnvResolver, policy),
        MOUNTED_FILE_RESOLVER => {
            let root = std::env::var_os(SECRET_MOUNT_ROOT_ENV)
                .map(PathBuf::from)
                .ok_or_else(|| {
                    IggyConnectorSettingsError::InvalidConfiguration(format!(
                        "{SECRET_MOUNT_ROOT_ENV} is required for mounted_file secrets"
                    ))
                })?;
            builder.resolver(
                MOUNTED_FILE_RESOLVER,
                MountedFileResolver::new(root),
                policy,
            )
        }
        _ => {
            return Err(IggyConnectorSettingsError::InvalidConfiguration(format!(
                "secret resolver `{resolver}` is not registered"
            )));
        }
    };
    Ok(builder.build())
}

fn parse_mode(value: &str) -> Result<IggyMode, IggyConnectorSettingsError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "bundled" => Ok(IggyMode::Bundled),
        "external" => Ok(IggyMode::External),
        _ => Err(IggyConnectorSettingsError::InvalidMode),
    }
}

fn nonempty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value.and_then(|value| nonempty(value.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn enabling_local_broker_preserves_external_secret_owner_and_settings() {
        use sea_orm::Database;
        use sea_orm_migration::SchemaManager;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        let settings_migration = rustok_iggy_connector::migrations::migrations()
            .into_iter()
            .next()
            .unwrap();
        settings_migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let mut config = crate::common::settings::RustokSettings::default();
        config.events.iggy.bundled.executable = "/bin/sh".into();
        let ctx = ServerRuntimeContext::new(db, config);
        let owner = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let now: chrono::DateTime<chrono::FixedOffset> = chrono::Utc::now().into();
        Entity::insert(iggy_connector_settings::ActiveModel {
            id: Set(SINGLETON_ID),
            mode: Set("external".into()),
            external_addresses: Set(serde_json::json!(["broker.example:8090"])),
            external_username: Set("operator".into()),
            password_resolver: Set(Some("env".into())),
            password_key: Set(Some("BROKER_PASSWORD".into())),
            secret_tenant_id: Set(Some(owner)),
            tls_enabled: Set(true),
            tls_domain: Set(Some("broker.example".into())),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        })
        .exec_without_returning(ctx.db())
        .await
        .unwrap();

        IggyConnectorSettingsService::save(
            &ctx,
            IggyConnectorSettingsInput {
                mode: "bundled".into(),
                external_addresses: vec!["ignored malformed address".into()],
                external_username: String::new(),
                password_resolver: String::new(),
                password_key: String::new(),
                tls_enabled: false,
                tls_domain: None,
            },
            actor,
            Uuid::new_v4(),
        )
        .await
        .unwrap();

        let current = Entity::find_by_id(SINGLETON_ID)
            .one(ctx.db())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(current.mode, "bundled");
        assert_eq!(current.updated_by, Some(actor));
        assert_eq!(current.secret_tenant_id, Some(owner));
        assert_eq!(current.password_key.as_deref(), Some("BROKER_PASSWORD"));
        assert_eq!(
            current.external_addresses,
            serde_json::json!(["broker.example:8090"])
        );
        assert!(current.tls_enabled);
    }

    #[test]
    fn external_addresses_require_bare_host_and_nonzero_port() {
        for address in ["broker.example:8090", "127.0.0.1:8090", "[::1]:8090"] {
            assert!(validate_address(address).is_ok(), "{address}");
        }
        for address in [
            "broker.example",
            "broker.example:0",
            "broker.example:65536",
            "broker.example:8090?option=value",
            "broker.example:8090#fragment",
            "broker.example:8090/path",
            "tcp://broker.example:8090",
            "@broker.example:8090",
            "bro ker.example:8090",
            "broker.example:80\n90",
        ] {
            assert!(validate_address(address).is_err(), "{address}");
        }
    }

    #[test]
    fn deployment_validation_returns_the_same_normalized_addresses_used_at_startup() {
        let mut config = IggyConfig {
            mode: IggyMode::External,
            ..IggyConfig::default()
        };
        config.external.addresses = vec![
            " z.example:8090 ".to_string(),
            "a.example:8090".to_string(),
            "z.example:8090".to_string(),
            " ".to_string(),
        ];
        let resolved = resolved_deployment_config(&config).expect("valid deployment");
        assert_eq!(
            resolved.external.addresses,
            vec!["z.example:8090", "a.example:8090"]
        );
        assert_eq!(config.external.addresses.len(), 4);
    }

    #[test]
    fn deployment_validation_rejects_connector_incompatible_settings() {
        let mut config = IggyConfig {
            mode: IggyMode::External,
            ..IggyConfig::default()
        };
        config.external.protocol = "http".to_string();
        assert!(resolved_deployment_config(&config).is_err());

        config.external.protocol = "tcp".to_string();
        config.external.password = "secret@delimiter".to_string();
        let error = resolved_deployment_config(&config).expect_err("invalid password");
        assert!(!error.to_string().contains("secret@delimiter"));

        config.external.password.clear();
        assert!(resolved_deployment_config(&config).is_err());

        config.external.password = "valid".to_string();
        config.external.tls_domain = Some("invalid&domain".to_string());
        assert!(resolved_deployment_config(&config).is_err());
    }

    #[test]
    fn invalid_address_diagnostics_do_not_echo_credentials() {
        let error = validate_address("user:secret@broker.example:8090")
            .expect_err("credentials must be rejected");
        assert!(!error.to_string().contains("secret"));
    }
}
