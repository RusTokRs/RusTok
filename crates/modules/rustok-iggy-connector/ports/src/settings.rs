//! The connector owns its single global settings row. External credentials
//! remain a secret reference and owner; resolved passwords never enter DTOs.
use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

pub const CONNECTOR_SETTINGS_SINGLETON_ID: i32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredConnectorSettings {
    pub mode: String,
    pub external_addresses: serde_json::Value,
    pub external_username: String,
    pub password_resolver: Option<String>,
    pub password_key: Option<String>,
    pub secret_tenant_id: Option<Uuid>,
    pub tls_enabled: bool,
    pub tls_domain: Option<String>,
    pub updated_by: Option<Uuid>,
}

/// Validated external reference, not a resolved password.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalConnectorSettings {
    pub addresses: Vec<String>,
    pub username: String,
    pub password_resolver: String,
    pub password_key: String,
    pub secret_tenant_id: Uuid,
    pub tls_enabled: bool,
    pub tls_domain: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectorSettingsUpdate {
    Bundled,
    External(ExternalConnectorSettings),
}

pub fn require_connector_settings_read(context: &PortContext) -> Result<(), PortError> {
    if context.tenant_id != "platform"
        || context.actor.id.trim().is_empty()
        || !matches!(
            context.actor.kind,
            PortActorKind::Service | PortActorKind::System
        )
    {
        return Err(PortError::forbidden(
            "iggy.settings_scope_denied",
            "connector settings read requires admitted platform authority",
        ));
    }
    context.require_policy(PortCallPolicy::read())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorSettingsReadProjection {
    pub singleton_id: i32,
    pub stored: Option<StoredConnectorSettings>,
}

impl ConnectorSettingsReadProjection {
    pub fn into_selected(self) -> Result<Option<StoredConnectorSettings>, PortError> {
        if self.singleton_id != CONNECTOR_SETTINGS_SINGLETON_ID {
            return Err(PortError::conflict(
                "iggy.settings_scope_mismatch",
                "connector settings response is not the singleton",
            ));
        }
        Ok(self.stored)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorSettingsWriteRequest {
    pub actor_id: Uuid,
    pub actor_tenant_id: Uuid,
    pub update: ConnectorSettingsUpdate,
}

impl ConnectorSettingsWriteRequest {
    pub fn validate(&self, context: &PortContext) -> Result<(), PortError> {
        if self.actor_id.is_nil()
            || self.actor_tenant_id.is_nil()
            || context.actor.kind != PortActorKind::User
            || context.actor.id.parse::<Uuid>().ok() != Some(self.actor_id)
            || context.tenant_id.parse::<Uuid>().ok() != Some(self.actor_tenant_id)
        {
            return Err(PortError::forbidden(
                "iggy.settings_scope_denied",
                "connector settings actor or secret owner differs from admission",
            ));
        }
        context.require_policy(PortCallPolicy::write())?;
        if let ConnectorSettingsUpdate::External(external) = &self.update {
            if external.secret_tenant_id != self.actor_tenant_id {
                return Err(PortError::forbidden(
                    "iggy.settings_secret_owner_mismatch",
                    "external secret must belong to the admitted actor tenant",
                ));
            }
            if external.addresses.is_empty()
                || external
                    .addresses
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    != external.addresses.len()
                || external
                    .addresses
                    .iter()
                    .any(|v| v.is_empty() || v.trim() != v)
                || [
                    &external.username,
                    &external.password_resolver,
                    &external.password_key,
                ]
                .iter()
                .any(|v| v.is_empty() || v.trim() != v.as_str())
            {
                return Err(PortError::validation(
                    "iggy.settings_invalid",
                    "external connector reference is incomplete or not normalized",
                ));
            }
        }
        Ok(())
    }
}

/// Evidence from the owner transaction, not a durable idempotency receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorSettingsWriteProjection {
    pub singleton_id: i32,
    pub request: ConnectorSettingsWriteRequest,
    pub before: Option<StoredConnectorSettings>,
    pub stored: StoredConnectorSettings,
}

impl ConnectorSettingsWriteProjection {
    pub fn validate(&self, request: &ConnectorSettingsWriteRequest) -> Result<(), PortError> {
        let matches = match &request.update {
            ConnectorSettingsUpdate::Bundled => {
                let mut preserved = self.before.clone().unwrap_or(StoredConnectorSettings {
                    mode: "bundled".into(),
                    external_addresses: serde_json::json!([]),
                    external_username: String::new(),
                    password_resolver: None,
                    password_key: None,
                    secret_tenant_id: None,
                    tls_enabled: false,
                    tls_domain: None,
                    updated_by: None,
                });
                preserved.mode = "bundled".into();
                preserved.updated_by = Some(request.actor_id);
                self.stored == preserved
            }
            ConnectorSettingsUpdate::External(external) => {
                self.stored.mode == "external"
                    && self.stored.external_addresses == serde_json::json!(external.addresses)
                    && self.stored.external_username == external.username
                    && self.stored.password_resolver.as_ref() == Some(&external.password_resolver)
                    && self.stored.password_key.as_ref() == Some(&external.password_key)
                    && self.stored.secret_tenant_id == Some(external.secret_tenant_id)
                    && self.stored.tls_enabled == external.tls_enabled
                    && self.stored.tls_domain == external.tls_domain
            }
        };
        if self.singleton_id != CONNECTOR_SETTINGS_SINGLETON_ID
            || &self.request != request
            || self.stored.updated_by != Some(request.actor_id)
            || !matches
        {
            return Err(PortError::conflict(
                "iggy.settings_write_mismatch",
                "connector settings readback differs from admitted update",
            ));
        }
        Ok(())
    }
}

/// Selected in-process store and diagnostics. Config is opaque: native
/// resolved credentials must not be serialized into a public transport.
/// The probe owns connect/close and its bounded cleanup; callers do not
/// cancel a started probe. Save is a singleton update, not durable replay.
#[async_trait]
pub trait IggyConnectorSettingsPort: Send + Sync {
    type Config: Sync;
    async fn read(
        &self,
        context: PortContext,
    ) -> Result<ConnectorSettingsReadProjection, PortError>;
    async fn save(
        &self,
        context: PortContext,
        request: ConnectorSettingsWriteRequest,
    ) -> Result<ConnectorSettingsWriteProjection, PortError>;
    fn bundled_supported(&self) -> bool;
    fn validate_external(&self, config: &Self::Config) -> Result<(), PortError>;
    async fn probe_external(&self, config: &Self::Config) -> Result<(), PortError>;
}

pub type SharedIggyConnectorSettingsPort<C> = Arc<dyn IggyConnectorSettingsPort<Config = C>>;

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortActor;
    #[test]
    fn connector_scope_and_exact_write_proof() {
        let actor = Uuid::new_v4();
        let tenant = Uuid::new_v4();
        let ctx = PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "und",
            "test",
        )
        .with_idempotency_key("test")
        .with_deadline(std::time::Duration::from_secs(5));
        let mut request = ConnectorSettingsWriteRequest {
            actor_id: actor,
            actor_tenant_id: tenant,
            update: ConnectorSettingsUpdate::External(ExternalConnectorSettings {
                addresses: vec!["broker:8090".into()],
                username: "user".into(),
                password_resolver: "env".into(),
                password_key: "PASSWORD_REF".into(),
                secret_tenant_id: tenant,
                tls_enabled: true,
                tls_domain: Some("broker".into()),
            }),
        };
        request.validate(&ctx).unwrap();
        let mut proof = ConnectorSettingsWriteProjection {
            singleton_id: CONNECTOR_SETTINGS_SINGLETON_ID,
            request: request.clone(),
            before: None,
            stored: StoredConnectorSettings {
                mode: "external".into(),
                external_addresses: serde_json::json!(["broker:8090"]),
                external_username: "user".into(),
                password_resolver: Some("env".into()),
                password_key: Some("PASSWORD_REF".into()),
                secret_tenant_id: Some(tenant),
                tls_enabled: true,
                tls_domain: Some("broker".into()),
                updated_by: Some(actor),
            },
        };
        proof.validate(&request).unwrap();
        let bundled = ConnectorSettingsWriteRequest {
            actor_id: actor,
            actor_tenant_id: tenant,
            update: ConnectorSettingsUpdate::Bundled,
        };
        let mut bundled_proof = ConnectorSettingsWriteProjection {
            singleton_id: CONNECTOR_SETTINGS_SINGLETON_ID,
            request: bundled.clone(),
            before: Some(proof.stored.clone()),
            stored: proof.stored.clone(),
        };
        bundled_proof.stored.mode = "bundled".into();
        bundled_proof.validate(&bundled).unwrap();
        bundled_proof.stored.password_key = Some("substituted".into());
        assert!(bundled_proof.validate(&bundled).is_err());
        proof.stored.secret_tenant_id = Some(Uuid::new_v4());
        assert!(proof.validate(&request).is_err());
        if let ConnectorSettingsUpdate::External(external) = &mut request.update {
            external.secret_tenant_id = Uuid::new_v4();
        }
        assert!(request.validate(&ctx).is_err());
        assert!(
            ConnectorSettingsReadProjection {
                singleton_id: 2,
                stored: None
            }
            .into_selected()
            .is_err()
        );
    }
}
