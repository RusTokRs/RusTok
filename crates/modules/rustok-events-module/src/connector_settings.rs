use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rustok_api::{PortActor, PortContext, PortError};
use rustok_iggy::config::{IggyConfig, IggyMode};
use rustok_iggy_connector_ports::{
    ConnectorSettingsUpdate, ConnectorSettingsWriteRequest, ExternalConnectorSettings,
    IggyConnectorConfigurationSnapshot, IggyConnectorSettingsInput, IggyConnectorSettingsPort,
    SharedIggyConnectorSettingsPort, StoredConnectorSettings,
};
use rustok_secrets::{
    EnvResolver, MountedFileResolver, SecretAccessPolicy, SecretRef, SecretResolverRegistry,
};
use sea_orm::DatabaseConnection;
use url::Url;
use uuid::Uuid;

use crate::{EventDeliveryProfile, EventModuleSelection, EventRuntime};

pub struct IggyConnectorSettingsContext<'a> {
    pub db: &'a DatabaseConnection,
    pub deployment: &'a IggyConfig,
    pub selection: EventModuleSelection,
    pub active_runtime: Option<Arc<EventRuntime>>,
    pub secrets: Option<SecretResolverRegistry>,
    pub settings_provider: Option<SharedIggyConnectorSettingsPort<IggyConfig>>,
}
const ENV_RESOLVER: &str = "env";
const MOUNTED_FILE_RESOLVER: &str = "mounted_file";
const SECRET_MOUNT_ROOT_ENV: &str = "RUSTOK_IGGY_SECRET_MOUNT_ROOT";

#[derive(Debug, thiserror::Error)]
pub enum IggyConnectorSettingsError {
    #[error("Iggy connector mode must be bundled or external")]
    InvalidMode,
    #[error("{0}")]
    InvalidConfiguration(String),
    #[error("Iggy connector settings owner error: {0}")]
    Owner(#[from] PortError),
}

pub struct IggyConnectorSettingsService;

impl IggyConnectorSettingsService {
    pub async fn configuration(
        ctx: &IggyConnectorSettingsContext<'_>,
    ) -> Result<IggyConnectorConfigurationSnapshot, IggyConnectorSettingsError> {
        if let Err(error) = ctx.selection.require_profile(EventDeliveryProfile::Iggy) {
            // Events is available on a Core-only host. Do not read a table
            // whose module is absent, resolve secrets or expose deployment
            // connector details via the operator API.
            return Ok(IggyConnectorConfigurationSnapshot {
                active_mode: "inactive".into(),
                desired_mode: "inactive".into(),
                bundled_supported: false,
                bundled_available: false,
                external_addresses: Vec::new(),
                external_username: String::new(),
                password_resolver: String::new(),
                password_key: String::new(),
                password_configured: false,
                tls_enabled: false,
                tls_domain: None,
                configured: false,
                configuration_error: Some(error.to_string()),
                restart_required: false,
            });
        }
        let provider = require_provider(ctx)?;
        let stored = read_selected(provider.as_ref()).await?;
        let runtime = &ctx.active_runtime;
        let active_mode = runtime
            .as_ref()
            .and_then(|runtime| runtime.iggy_mode.clone());
        let desired_mode = match stored.as_ref() {
            Some(settings) => parse_mode(&settings.mode)?,
            None => ctx.deployment.mode.clone(),
        };
        let bundled_supported = provider.bundled_supported();
        let bundled_available =
            bundled_supported && executable_exists(&ctx.deployment.bundled.executable);
        let (addresses, username, resolver, key, tls_enabled, tls_domain) =
            external_snapshot(ctx, stored.as_ref());
        let desired_config = resolve_config(ctx, stored.as_ref()).await;
        let restart_required = active_mode.as_ref().is_some_and(|active| {
            active != &desired_mode
                || desired_config.as_ref().is_ok_and(|desired| {
                    desired.mode == IggyMode::External
                        && runtime
                            .as_ref()
                            .is_some_and(|runtime| runtime.external_iggy_settings_changed(desired))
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
        ctx: &IggyConnectorSettingsContext<'_>,
        input: IggyConnectorSettingsInput,
        actor_id: Uuid,
        actor_tenant_id: Uuid,
    ) -> Result<(), IggyConnectorSettingsError> {
        require_installed(ctx)?;
        let provider = require_provider(ctx)?;
        let mode = parse_mode(&input.mode)?;
        let update = if mode == IggyMode::External {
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
            ConnectorSettingsUpdate::External(ExternalConnectorSettings {
                addresses,
                username,
                password_resolver: resolver,
                password_key: key,
                secret_tenant_id: actor_tenant_id,
                tls_enabled: input.tls_enabled,
                tls_domain,
            })
        } else {
            ConnectorSettingsUpdate::Bundled
        };
        let request = ConnectorSettingsWriteRequest {
            actor_id,
            actor_tenant_id,
            update,
        };
        let context = PortContext::new(
            actor_tenant_id.to_string(),
            PortActor::user(actor_id.to_string()),
            "und",
            Uuid::new_v4().to_string(),
        )
        .with_idempotency_key(Uuid::new_v4().to_string())
        .with_deadline(Duration::from_secs(30));
        // Authenticate the exact scope before touching a secret or probe.
        request.validate(&context)?;
        match &request.update {
            ConnectorSettingsUpdate::External(external) => {
                let password = resolve_password(
                    ctx,
                    external.secret_tenant_id,
                    &external.password_resolver,
                    &external.password_key,
                )
                .await?;
                let mut config = (*ctx.deployment).clone();
                config.mode = IggyMode::External;
                config.external.addresses.clone_from(&external.addresses);
                config.external.protocol = "tcp".to_string();
                config.external.username.clone_from(&external.username);
                config.external.password = password;
                config.external.tls_enabled = external.tls_enabled;
                config.external.tls_domain.clone_from(&external.tls_domain);
                validate_external_connection(provider.as_ref(), &config)?;
                provider.probe_external(&config).await.map_err(|error| {
                    IggyConnectorSettingsError::InvalidConfiguration(error.message)
                })?;
            }
            ConnectorSettingsUpdate::Bundled => {
                validate_bundled(provider.as_ref(), ctx.deployment)?
            }
        }
        let projection = provider.save(context, request.clone()).await?;
        projection.validate(&request)?;
        Ok(())
    }

    pub async fn resolved_config(
        ctx: &IggyConnectorSettingsContext<'_>,
    ) -> Result<IggyConfig, IggyConnectorSettingsError> {
        require_installed(ctx)?;
        let provider = require_provider(ctx)?;
        let stored = read_selected(provider.as_ref()).await?;
        resolve_config(ctx, stored.as_ref()).await
    }

    pub async fn readiness_error(ctx: &IggyConnectorSettingsContext<'_>) -> Option<String> {
        if let Err(error) = require_installed(ctx) {
            return Some(error.to_string());
        }
        let provider = match require_provider(ctx) {
            Ok(provider) => provider,
            Err(error) => return Some(error.to_string()),
        };
        let stored = match read_selected(provider.as_ref()).await {
            Ok(stored) => stored,
            Err(error) => return Some(format!("cannot read connector settings: {error}")),
        };
        resolve_config(ctx, stored.as_ref())
            .await
            .err()
            .map(|error| error.to_string())
    }
}

fn require_installed(
    ctx: &IggyConnectorSettingsContext<'_>,
) -> Result<(), IggyConnectorSettingsError> {
    ctx.selection
        .require_profile(EventDeliveryProfile::Iggy)
        .map_err(|error| IggyConnectorSettingsError::InvalidConfiguration(error.to_string()))
}

fn require_provider(
    ctx: &IggyConnectorSettingsContext<'_>,
) -> Result<SharedIggyConnectorSettingsPort<IggyConfig>, IggyConnectorSettingsError> {
    ctx.settings_provider.clone().ok_or_else(|| {
        PortError::unavailable(
            "iggy.settings_provider_unavailable",
            "selected Iggy connector settings owner unavailable",
        )
        .into()
    })
}

async fn read_selected(
    provider: &dyn IggyConnectorSettingsPort<Config = IggyConfig>,
) -> Result<Option<StoredConnectorSettings>, IggyConnectorSettingsError> {
    let context = PortContext::new(
        "platform",
        PortActor::service("rustok-events.connector-settings"),
        "und",
        Uuid::new_v4().to_string(),
    )
    .with_deadline(Duration::from_secs(30));
    Ok(provider.read(context).await?.into_selected()?)
}

async fn resolve_config(
    ctx: &IggyConnectorSettingsContext<'_>,
    stored: Option<&StoredConnectorSettings>,
) -> Result<IggyConfig, IggyConnectorSettingsError> {
    match stored {
        Some(settings) => resolved_stored_config(ctx, settings).await,
        None => resolved_deployment_config(require_provider(ctx)?.as_ref(), ctx.deployment),
    }
}

async fn resolved_stored_config(
    ctx: &IggyConnectorSettingsContext<'_>,
    stored: &StoredConnectorSettings,
) -> Result<IggyConfig, IggyConnectorSettingsError> {
    let provider = require_provider(ctx)?;
    let mut config = (*ctx.deployment).clone();
    config.mode = parse_mode(&stored.mode)?;
    match config.mode {
        IggyMode::Bundled => validate_bundled(provider.as_ref(), &config)?,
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
            validate_external_connection(provider.as_ref(), &config)?;
        }
    }
    Ok(config)
}

fn resolved_deployment_config(
    provider: &dyn IggyConnectorSettingsPort<Config = IggyConfig>,
    config: &IggyConfig,
) -> Result<IggyConfig, IggyConnectorSettingsError> {
    let mut config = config.clone();
    match config.mode {
        IggyMode::Bundled => validate_bundled(provider, &config)?,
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
            validate_external_connection(provider, &config)?;
        }
    }
    Ok(config)
}

fn validate_external_connection(
    provider: &dyn IggyConnectorSettingsPort<Config = IggyConfig>,
    config: &IggyConfig,
) -> Result<(), IggyConnectorSettingsError> {
    provider
        .validate_external(config)
        .map_err(|error| IggyConnectorSettingsError::InvalidConfiguration(error.message))
}

fn validate_bundled(
    provider: &dyn IggyConnectorSettingsPort<Config = IggyConfig>,
    config: &IggyConfig,
) -> Result<(), IggyConnectorSettingsError> {
    if !provider.bundled_supported() {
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

fn addresses_from_model(
    model: &StoredConnectorSettings,
) -> Result<Vec<String>, IggyConnectorSettingsError> {
    let addresses = serde_json::from_value::<Vec<String>>(model.external_addresses.clone())
        .map_err(|_| {
            IggyConnectorSettingsError::InvalidConfiguration(
                "stored external Iggy addresses are invalid".to_string(),
            )
        })?;
    normalize_addresses(addresses)
}

fn external_snapshot(
    ctx: &IggyConnectorSettingsContext<'_>,
    stored: Option<&StoredConnectorSettings>,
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
            ctx.deployment.external.addresses.clone(),
            ctx.deployment.external.username.clone(),
            "deployment".to_string(),
            if ctx.deployment.external.password.is_empty() {
                String::new()
            } else {
                "configured".to_string()
            },
            ctx.deployment.external.tls_enabled,
            ctx.deployment.external.tls_domain.clone(),
        ),
    }
}

async fn resolve_password(
    ctx: &IggyConnectorSettingsContext<'_>,
    tenant_id: Uuid,
    resolver: &str,
    key: &str,
) -> Result<String, IggyConnectorSettingsError> {
    let reference = SecretRef {
        resolver: resolver.to_string(),
        key: key.to_string(),
    };
    let registry = if let Some(registry) = ctx.secrets.clone() {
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
    fn selected(db: &DatabaseConnection) -> SharedIggyConnectorSettingsPort<IggyConfig> {
        Arc::new(rustok_iggy::config::IggySettingsAdapter::new(Arc::new(
            rustok_iggy_connector::settings_store::NativeIggyConnectorSettings::new(db.clone()),
        )))
    }

    struct ForeignSettings;
    #[async_trait::async_trait]
    impl IggyConnectorSettingsPort for ForeignSettings {
        type Config = IggyConfig;
        async fn read(
            &self,
            _: PortContext,
        ) -> Result<rustok_iggy_connector_ports::ConnectorSettingsReadProjection, PortError>
        {
            Ok(
                rustok_iggy_connector_ports::ConnectorSettingsReadProjection {
                    singleton_id: 2,
                    stored: None,
                },
            )
        }
        async fn save(
            &self,
            _: PortContext,
            request: ConnectorSettingsWriteRequest,
        ) -> Result<rustok_iggy_connector_ports::ConnectorSettingsWriteProjection, PortError>
        {
            Ok(
                rustok_iggy_connector_ports::ConnectorSettingsWriteProjection {
                    singleton_id: rustok_iggy_connector_ports::CONNECTOR_SETTINGS_SINGLETON_ID,
                    request,
                    before: None,
                    stored: StoredConnectorSettings {
                        mode: "bundled".into(),
                        external_addresses: serde_json::json!([]),
                        external_username: String::new(),
                        password_resolver: None,
                        password_key: None,
                        secret_tenant_id: None,
                        tls_enabled: false,
                        tls_domain: None,
                        updated_by: Some(Uuid::new_v4()),
                    },
                },
            )
        }
        fn bundled_supported(&self) -> bool {
            true
        }
        fn validate_external(&self, _: &IggyConfig) -> Result<(), PortError> {
            panic!("must not validate external")
        }
        async fn probe_external(&self, _: &IggyConfig) -> Result<(), PortError> {
            panic!("must not probe external")
        }
    }

    #[tokio::test]
    async fn installed_connector_withdrawal_and_foreign_singleton_never_fall_back() {
        let db = DatabaseConnection::default();
        let config = IggyConfig::default();
        for provider in [
            None,
            Some(Arc::new(ForeignSettings) as SharedIggyConnectorSettingsPort<IggyConfig>),
        ] {
            let expected = if provider.is_none() {
                "iggy.settings_provider_unavailable"
            } else {
                "iggy.settings_scope_mismatch"
            };
            let ctx = IggyConnectorSettingsContext {
                db: &db,
                deployment: &config,
                selection: EventModuleSelection::from_slugs(["iggy_connector"]),
                active_runtime: None,
                secrets: None,
                settings_provider: provider,
            };
            for error in [
                IggyConnectorSettingsService::configuration(&ctx)
                    .await
                    .unwrap_err(),
                IggyConnectorSettingsService::resolved_config(&ctx)
                    .await
                    .unwrap_err(),
            ] {
                assert!(
                    matches!(error, IggyConnectorSettingsError::Owner(error) if error.code == expected)
                );
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn foreign_bundled_write_readback_is_refused() {
        let db = DatabaseConnection::default();
        let mut config = IggyConfig::default();
        config.bundled.executable = "/bin/sh".into();
        let ctx = IggyConnectorSettingsContext {
            db: &db,
            deployment: &config,
            selection: EventModuleSelection::from_slugs(["iggy_connector"]),
            active_runtime: None,
            secrets: None,
            settings_provider: Some(Arc::new(ForeignSettings)),
        };
        let input = IggyConnectorSettingsInput {
            mode: "bundled".into(),
            external_addresses: vec![],
            external_username: String::new(),
            password_resolver: String::new(),
            password_key: String::new(),
            tls_enabled: false,
            tls_domain: None,
        };
        let error = IggyConnectorSettingsService::save(&ctx, input, Uuid::new_v4(), Uuid::new_v4())
            .await
            .unwrap_err();
        assert!(
            matches!(error, IggyConnectorSettingsError::Owner(error) if error.code == "iggy.settings_write_mismatch")
        );
    }

    #[tokio::test]
    async fn uninstalled_connector_is_inactive_and_rejects_probe_and_secret_access() {
        let db = DatabaseConnection::default();
        let mut deployment = IggyConfig::default();
        deployment.external.addresses = vec!["private.example:8090".into()];
        deployment.external.username = "private-user".into();
        deployment.external.password = "private-password".into();
        let ctx = IggyConnectorSettingsContext {
            db: &db,
            deployment: &deployment,
            selection: EventModuleSelection::default(),
            active_runtime: None,
            secrets: None,
            settings_provider: None,
        };
        let snapshot = IggyConnectorSettingsService::configuration(&ctx)
            .await
            .unwrap();
        assert_eq!(snapshot.desired_mode, "inactive");
        assert!(!snapshot.configured && !snapshot.password_configured);
        assert!(snapshot.external_addresses.is_empty() && snapshot.external_username.is_empty());
        assert!(
            IggyConnectorSettingsService::readiness_error(&ctx)
                .await
                .unwrap()
                .contains("not installed")
        );
        assert!(
            IggyConnectorSettingsService::resolved_config(&ctx)
                .await
                .unwrap_err()
                .to_string()
                .contains("not installed")
        );
        let input = IggyConnectorSettingsInput {
            mode: "external".into(),
            external_addresses: vec!["broker.example:8090".into()],
            external_username: "operator".into(),
            password_resolver: "env".into(),
            password_key: "BROKER_PASSWORD".into(),
            tls_enabled: false,
            tls_domain: None,
        };
        let error = IggyConnectorSettingsService::save(&ctx, input, Uuid::nil(), Uuid::nil())
            .await
            .unwrap_err();
        assert!(
            matches!(error, IggyConnectorSettingsError::InvalidConfiguration(message) if message.contains("not installed"))
        );
    }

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
        let mut config = IggyConfig::default();
        config.bundled.executable = "/bin/sh".into();
        let ctx = IggyConnectorSettingsContext {
            db: &db,
            deployment: &config,
            selection: EventModuleSelection::from_slugs(["iggy_connector"]),
            active_runtime: None,
            secrets: None,
            settings_provider: Some(selected(&db)),
        };
        let owner = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let request = ConnectorSettingsWriteRequest {
            actor_id: actor,
            actor_tenant_id: owner,
            update: ConnectorSettingsUpdate::External(ExternalConnectorSettings {
                addresses: vec!["broker.example:8090".into()],
                username: "operator".into(),
                password_resolver: "env".into(),
                password_key: "BROKER_PASSWORD".into(),
                secret_tenant_id: owner,
                tls_enabled: true,
                tls_domain: Some("broker.example".into()),
            }),
        };
        let context = PortContext::new(
            owner.to_string(),
            PortActor::user(actor.to_string()),
            "und",
            "fixture",
        )
        .with_idempotency_key("fixture")
        .with_deadline(Duration::from_secs(5));
        selected(&db).save(context, request).await.unwrap();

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

        let current = read_selected(ctx.settings_provider.as_ref().unwrap().as_ref())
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
        use sea_orm::ConnectionTrait;
        db.execute_unprepared("CREATE TRIGGER refuse_iggy_settings_update BEFORE UPDATE ON iggy_connector_settings BEGIN SELECT RAISE(IGNORE); END")
            .await.unwrap();
        let next_actor = Uuid::new_v4();
        let error = IggyConnectorSettingsService::save(
            &ctx,
            IggyConnectorSettingsInput {
                mode: "bundled".into(),
                external_addresses: vec![],
                external_username: String::new(),
                password_resolver: String::new(),
                password_key: String::new(),
                tls_enabled: false,
                tls_domain: None,
            },
            next_actor,
            Uuid::new_v4(),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(error, IggyConnectorSettingsError::Owner(error) if error.code == "iggy.settings_write_mismatch")
        );
        assert_eq!(
            read_selected(ctx.settings_provider.as_ref().unwrap().as_ref())
                .await
                .unwrap(),
            Some(current)
        );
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
        let resolved =
            resolved_deployment_config(selected(&DatabaseConnection::default()).as_ref(), &config)
                .expect("valid deployment");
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
        assert!(
            resolved_deployment_config(selected(&DatabaseConnection::default()).as_ref(), &config)
                .is_err()
        );

        config.external.protocol = "tcp".to_string();
        config.external.password = "secret@delimiter".to_string();
        let error =
            resolved_deployment_config(selected(&DatabaseConnection::default()).as_ref(), &config)
                .expect_err("invalid password");
        assert!(!error.to_string().contains("secret@delimiter"));

        config.external.password.clear();
        assert!(
            resolved_deployment_config(selected(&DatabaseConnection::default()).as_ref(), &config)
                .is_err()
        );

        config.external.password = "valid".to_string();
        config.external.tls_domain = Some("invalid&domain".to_string());
        assert!(
            resolved_deployment_config(selected(&DatabaseConnection::default()).as_ref(), &config)
                .is_err()
        );
    }

    #[test]
    fn invalid_address_diagnostics_do_not_echo_credentials() {
        let error = validate_address("user:secret@broker.example:8090")
            .expect_err("credentials must be rejected");
        assert!(!error.to_string().contains("secret"));
    }
}
