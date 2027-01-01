use async_graphql::{InputObject, SimpleObject};
use rustok_email::ports::EmailAdminSettingsSnapshot;
use rustok_iggy_connector_ports::{IggyConnectorConfigurationSnapshot, IggyConnectorSettingsInput};

/// The active, read-only Email deployment settings view.
#[derive(SimpleObject)]
pub struct EmailAdminSettingsPayload {
    pub settings: EmailAdminDeploymentSettingsPayload,
    pub schema_version: i32,
}

#[derive(SimpleObject)]
pub struct EmailAdminDeploymentSettingsPayload {
    pub enabled: bool,
    pub provider: String,
    pub from: String,
    pub reset_base_url: Option<String>,
    pub smtp: EmailAdminSmtpSettingsPayload,
}

#[derive(SimpleObject)]
pub struct EmailAdminSmtpSettingsPayload {
    pub host: String,
    pub port: u16,
    pub username: String,
}

impl From<EmailAdminSettingsSnapshot> for EmailAdminSettingsPayload {
    fn from(snapshot: EmailAdminSettingsSnapshot) -> Self {
        let settings = snapshot.settings;
        Self {
            settings: EmailAdminDeploymentSettingsPayload {
                enabled: settings.enabled,
                provider: settings.provider,
                from: settings.from,
                reset_base_url: settings.reset_base_url,
                smtp: EmailAdminSmtpSettingsPayload {
                    host: settings.smtp.host,
                    port: settings.smtp.port,
                    username: settings.smtp.username,
                },
            },
            schema_version: snapshot.schema_version,
        }
    }
}

/// A single platform settings category and its JSON payload.
#[derive(Debug, Clone, SimpleObject)]
pub struct PlatformSettingsPayload {
    pub category: String,
    /// Settings serialised as a JSON string so clients can parse it dynamically.
    pub settings: String,
    /// Persisted CAS revision. Zero means the category has no persisted row yet.
    pub schema_version: i32,
}

/// Input for updating a single category.
#[derive(Debug, Clone, InputObject)]
pub struct UpdatePlatformSettingsInput {
    pub category: String,
    /// Full replacement JSON string for the category settings.
    pub settings: String,
    /// Revision returned by the corresponding settings read. The write is
    /// rejected with `CONFLICT` when another writer has advanced the category.
    pub expected_schema_version: i32,
}

#[derive(Debug, Clone, SimpleObject)]
pub struct UpdatePlatformSettingsPayload {
    pub success: bool,
    pub category: String,
    pub settings: String,
    pub schema_version: i32,
}

/// Global event delivery control plane. It is intentionally not tenant-scoped
/// and contains no Iggy credentials.
#[derive(Debug, Clone, SimpleObject)]
pub struct EventDeliveryConfigurationPayload {
    pub active_profile: String,
    pub desired_profile: String,
    pub iggy_mode: String,
    pub iggy_configured: bool,
    pub iggy_journal_ready: bool,
    /// Health of the admitted route; null when this host has no active delivery runtime.
    pub active_route_ready: Option<bool>,
    pub restart_required: bool,
}

#[derive(Debug, Clone, InputObject)]
pub struct UpdateEventDeliveryConfigurationInput {
    pub profile: String,
}

#[derive(Debug, Clone, SimpleObject)]
pub struct UpdateEventDeliveryConfigurationPayload {
    pub desired_profile: String,
    pub restart_required: bool,
}

#[derive(Debug, Clone, SimpleObject)]
pub struct IggyConnectorConfigurationPayload {
    pub active_mode: String,
    pub desired_mode: String,
    pub bundled_supported: bool,
    pub bundled_available: bool,
    pub external_addresses: Vec<String>,
    pub external_username: String,
    pub password_resolver: String,
    pub password_key: String,
    pub password_configured: bool,
    pub tls_enabled: bool,
    pub tls_domain: Option<String>,
    pub configured: bool,
    pub configuration_error: Option<String>,
    pub restart_required: bool,
}

impl From<IggyConnectorConfigurationSnapshot> for IggyConnectorConfigurationPayload {
    fn from(value: IggyConnectorConfigurationSnapshot) -> Self {
        Self {
            active_mode: value.active_mode,
            desired_mode: value.desired_mode,
            bundled_supported: value.bundled_supported,
            bundled_available: value.bundled_available,
            external_addresses: value.external_addresses,
            external_username: value.external_username,
            password_resolver: value.password_resolver,
            password_key: value.password_key,
            password_configured: value.password_configured,
            tls_enabled: value.tls_enabled,
            tls_domain: value.tls_domain,
            configured: value.configured,
            configuration_error: value.configuration_error,
            restart_required: value.restart_required,
        }
    }
}

#[derive(Debug, Clone, InputObject)]
pub struct UpdateIggyConnectorConfigurationInput {
    pub mode: String,
    pub external_addresses: Vec<String>,
    pub external_username: String,
    pub password_resolver: String,
    pub password_key: String,
    pub tls_enabled: bool,
    pub tls_domain: Option<String>,
}

impl From<UpdateIggyConnectorConfigurationInput> for IggyConnectorSettingsInput {
    fn from(value: UpdateIggyConnectorConfigurationInput) -> Self {
        Self {
            mode: value.mode,
            external_addresses: value.external_addresses,
            external_username: value.external_username,
            password_resolver: value.password_resolver,
            password_key: value.password_key,
            tls_enabled: value.tls_enabled,
            tls_domain: value.tls_domain,
        }
    }
}

#[derive(Debug, Clone, SimpleObject)]
pub struct UpdateIggyConnectorConfigurationPayload {
    pub desired_mode: String,
    pub configured: bool,
    pub restart_required: bool,
}
