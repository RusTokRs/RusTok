use std::env;

use rustok_artifact_node_transport::{
    InstallerControllerIdentityGrpcService, ModuleArtifactNodeAgentAuthenticator,
    ModuleArtifactNodeAgentIdentity, StaticModuleArtifactNodeAgentAuthenticator,
};
use rustok_modules::{
    CURRENT_OPERATIONS_TOOL_PROTOCOL, OperationsToolProtocolMatrix, OperationsToolRelease,
};
use rustok_worker_transport::{PeerCertificateFingerprint, WorkerAdmission};
use serde::Deserialize;
use uuid::Uuid;

const DATABASE_URL_ENV: &str = "RUSTOK_ARTIFACT_NODE_CONTROLLER_DATABASE_URL";
const AGENT_IDENTITIES_JSON_ENV: &str = "RUSTOK_ARTIFACT_NODE_CONTROLLER_AGENT_IDENTITIES_JSON";
const NATIVE_AGENT_IDENTITIES_JSON_ENV: &str =
    "RUSTOK_ARTIFACT_NODE_CONTROLLER_NATIVE_AGENT_IDENTITIES_JSON";

const INSTALLER_IDENTITY_ENV: &str = "RUSTOK_ARTIFACT_NODE_CONTROLLER_INSTALLER_IDENTITY_JSON";
const MAX_INSTALLER_CONFIG_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallerIdentityConfig {
    release: OperationsToolRelease,
    trusted_signer_public_key: String,
    allowed_certificate_fingerprints: Vec<String>,
}

impl InstallerIdentityConfig {
    pub fn into_service(
        self,
        admission: WorkerAdmission,
    ) -> Result<InstallerControllerIdentityGrpcService, String> {
        let now = chrono::Utc::now();
        let release = self
            .release
            .verify(&self.trusted_signer_public_key, now)
            .map_err(|_| "installer controller operations release is not trusted or current")?;
        if release.payload().release_id.is_nil()
            || !OperationsToolProtocolMatrix::default().is_compatible(
                CURRENT_OPERATIONS_TOOL_PROTOCOL,
                release.payload().protocol_revision,
            )
        {
            return Err(
                "installer controller operations release or protocol is incompatible".into(),
            );
        }

        // Linux opens the active image inode even if the original path was
        // replaced. On Windows independent provisioning protects the image path.
        #[cfg(target_os = "linux")]
        let executable = std::path::PathBuf::from("/proc/self/exe");
        #[cfg(windows)]
        let executable = std::env::current_exe()
            .map_err(|_| "cannot resolve the running installer controller image")?;
        #[cfg(not(any(target_os = "linux", windows)))]
        return Err("installer controller identity is supported on Linux and Windows only".into());
        #[cfg(any(target_os = "linux", windows))]
        {
            let file = std::fs::File::open(&executable)
                .map_err(|_| "cannot open the running installer controller image")?;
            rustok_runtime::verify_open_native_artifact(
                &file,
                &executable,
                &release.payload().controller_digest,
            )
            .map_err(|_| "running installer controller image does not match the signed release")?;
            let peers = self
                .allowed_certificate_fingerprints
                .iter()
                .map(|fp| PeerCertificateFingerprint::parse(fp))
                .collect::<Result<Vec<_>, _>>()?;
            InstallerControllerIdentityGrpcService::new(release, peers, admission)
        }
    }
}

fn parse_installer_identity(
    value: Result<String, env::VarError>,
) -> Result<Option<InstallerIdentityConfig>, String> {
    match value {
        Err(env::VarError::NotPresent) => Ok(None),
        Ok(value) if value.len() <= MAX_INSTALLER_CONFIG_BYTES => serde_json::from_str(&value)
            .map(Some)
            .map_err(|_| format!("{INSTALLER_IDENTITY_ENV} is invalid")),
        _ => Err(format!(
            "{INSTALLER_IDENTITY_ENV} must be bounded UTF-8 JSON"
        )),
    }
}

/// All deployment-owned controller configuration that is independent from the
/// shared mTLS listener settings. The controller holds only agent ports;
/// it does not configure topology, artifact identity, or policy selection.
pub struct ArtifactNodeControllerConfig {
    pub database_url: Option<String>,
    pub installer_identity: Option<InstallerIdentityConfig>,
    pub agent_authenticator: Option<StaticModuleArtifactNodeAgentAuthenticator>,
    pub native_agent_authenticator: Option<StaticModuleArtifactNodeAgentAuthenticator>,
}

impl std::fmt::Debug for ArtifactNodeControllerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArtifactNodeControllerConfig")
            .field("database_url", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl ArtifactNodeControllerConfig {
    pub fn from_environment() -> Result<Self, String> {
        let installer_identity = parse_installer_identity(env::var(INSTALLER_IDENTITY_ENV))?;
        let (agent_authenticator, native_agent_authenticator) = parse_agent_maps(
            env::var(AGENT_IDENTITIES_JSON_ENV),
            env::var(NATIVE_AGENT_IDENTITIES_JSON_ENV),
            installer_identity.is_some(),
        )?;
        if let Some(identity) = installer_identity.as_ref() {
            for peer in &identity.allowed_certificate_fingerprints {
                let peer = PeerCertificateFingerprint::parse(peer)?;
                if [&agent_authenticator, &native_agent_authenticator]
                    .into_iter()
                    .any(|map| {
                        map.as_ref()
                            .is_some_and(|map| map.authenticate(&peer).is_ok())
                    })
                {
                    return Err(
                        "installer certificate is also authorized as an artifact node agent".into(),
                    );
                }
            }
        }
        let database_url = if agent_authenticator.is_some() || native_agent_authenticator.is_some()
        {
            Some(required_nonempty_env(DATABASE_URL_ENV)?)
        } else {
            None
        };
        Ok(Self {
            database_url,
            installer_identity,
            agent_authenticator,
            native_agent_authenticator,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentIdentityConfig {
    certificate_fingerprint: String,
    node_id: Uuid,
    agent_id: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum NativeAgentScope {
    #[default]
    Preparation,
    Execution,
    Drain,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeAgentIdentityConfig {
    certificate_fingerprint: String,
    node_id: Uuid,
    agent_id: String,
    #[serde(default)]
    scope: NativeAgentScope,
}

fn parse_native_agent_authenticator(
    value: &str,
) -> Result<StaticModuleArtifactNodeAgentAuthenticator, String> {
    let entries: Vec<NativeAgentIdentityConfig> = serde_json::from_str(value).map_err(|_| {
        "artifact node controller native identity configuration is invalid".to_string()
    })?;
    let identities = entries
        .into_iter()
        .map(|entry| {
            let identity = ModuleArtifactNodeAgentIdentity::new(entry.node_id, entry.agent_id)?;
            let identity = match entry.scope {
                NativeAgentScope::Preparation => identity,
                NativeAgentScope::Execution => identity.with_native_execution(),
                NativeAgentScope::Drain => identity.with_native_drain(),
            };
            Ok((
                PeerCertificateFingerprint::parse(entry.certificate_fingerprint)?,
                identity,
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    StaticModuleArtifactNodeAgentAuthenticator::new(identities)
}

fn parse_agent_authenticator(
    value: &str,
) -> Result<StaticModuleArtifactNodeAgentAuthenticator, String> {
    let entries: Vec<AgentIdentityConfig> = serde_json::from_str(value).map_err(|_| {
        "artifact node controller agent identity configuration is invalid".to_string()
    })?;
    let identities = entries
        .into_iter()
        .map(|entry| {
            Ok((
                PeerCertificateFingerprint::parse(entry.certificate_fingerprint)?,
                ModuleArtifactNodeAgentIdentity::new(entry.node_id, entry.agent_id)?,
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    StaticModuleArtifactNodeAgentAuthenticator::new(identities)
}

fn required_nonempty_env(name: &str) -> Result<String, String> {
    let value = env::var(name).map_err(|_| format!("{name} must be configured"))?;
    if value.is_empty() || value.trim() != value {
        return Err(format!("{name} must be a non-empty trimmed value"));
    }
    Ok(value)
}

fn parse_agent_maps(
    dynamic: Result<String, env::VarError>,
    native: Result<String, env::VarError>,
    installer_configured: bool,
) -> Result<
    (
        Option<StaticModuleArtifactNodeAgentAuthenticator>,
        Option<StaticModuleArtifactNodeAgentAuthenticator>,
    ),
    String,
> {
    let dynamic = parse_optional_authenticator(
        AGENT_IDENTITIES_JSON_ENV,
        dynamic,
        parse_agent_authenticator,
    )?;
    let native = parse_optional_authenticator(
        NATIVE_AGENT_IDENTITIES_JSON_ENV,
        native,
        parse_native_agent_authenticator,
    )?;
    if !installer_configured && dynamic.is_none() && native.is_none() {
        return Err(format!(
            "configure at least one of {AGENT_IDENTITIES_JSON_ENV}, {NATIVE_AGENT_IDENTITIES_JSON_ENV}, or {INSTALLER_IDENTITY_ENV}"
        ));
    }
    Ok((dynamic, native))
}

fn parse_optional_authenticator(
    name: &str,
    value: Result<String, env::VarError>,
    parse: fn(&str) -> Result<StaticModuleArtifactNodeAgentAuthenticator, String>,
) -> Result<Option<StaticModuleArtifactNodeAgentAuthenticator>, String> {
    match value {
        Ok(value) => parse(&value)
            .map(Some)
            .map_err(|error| format!("{name}: {error}")),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(format!("{name} must be valid UTF-8")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ModuleArtifactNodeAgentIdentity, PeerCertificateFingerprint, Uuid,
        parse_agent_authenticator, parse_agent_maps, parse_native_agent_authenticator,
    };
    use rustok_artifact_node_transport::ModuleArtifactNodeAgentAuthenticator;

    #[test]
    fn native_scope_defaults_to_preparation_and_execution_is_explicit() {
        let fp = format!("sha256:{}", "a".repeat(64));
        let node_id = Uuid::new_v4();
        let fingerprint = PeerCertificateFingerprint::parse(fp.clone()).unwrap();
        let config = |scope: &str| {
            format!(
                r#"[{{"certificate_fingerprint":"{fp}","node_id":"{node_id}","agent_id":"node-a"{scope}}}]"#
            )
        };
        let expected = ModuleArtifactNodeAgentIdentity::new(node_id, "node-a").unwrap();
        assert_eq!(
            parse_native_agent_authenticator(&config(""))
                .unwrap()
                .authenticate(&fingerprint)
                .unwrap(),
            expected,
        );
        let execution = config(r#","scope":"execution""#);
        assert_eq!(
            parse_native_agent_authenticator(&execution)
                .unwrap()
                .authenticate(&fingerprint)
                .unwrap(),
            expected.clone().with_native_execution(),
        );
        let drain = config(r#","scope":"drain""#);
        assert_eq!(
            parse_native_agent_authenticator(&drain)
                .unwrap()
                .authenticate(&fingerprint)
                .unwrap(),
            expected.with_native_drain(),
        );
        assert!(parse_agent_authenticator(&drain).is_err());
        assert!(parse_agent_authenticator(&execution).is_err());
        assert!(parse_native_agent_authenticator(&config(r#","scope":"unknown""#)).is_err());
    }

    #[test]
    fn services_have_independent_opt_in_maps_and_present_invalid_values_fail_closed() {
        let absent = || Err(std::env::VarError::NotPresent);
        let valid = || {
            Ok(
            r#"[{"certificate_fingerprint":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","node_id":"d7d5eaef-47f1-49d8-96c4-60f25b714d40","agent_id":"node-a"}]"#.into()
        )
        };
        assert!(parse_agent_maps(absent(), absent(), false).is_err());
        assert!(parse_agent_maps(valid(), Ok(String::new()), true).is_err());
        assert!(parse_agent_maps(Ok("[]".into()), valid(), false).is_err());
        let (dynamic, native) = parse_agent_maps(valid(), absent(), false).unwrap();
        assert!(dynamic.is_some() && native.is_none());
        let (dynamic, native) = parse_agent_maps(absent(), valid(), false).unwrap();
        assert!(dynamic.is_none() && native.is_some());
        let (dynamic, native) = parse_agent_maps(absent(), absent(), true).unwrap();
        assert!(dynamic.is_none() && native.is_none());
    }

    #[test]
    fn agent_identity_map_requires_canonical_fingerprints_and_principals() {
        assert!(parse_agent_authenticator("[]").is_err());
        assert!(parse_agent_authenticator(
            r#"[{"certificate_fingerprint":"sha256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","node_id":"d7d5eaef-47f1-49d8-96c4-60f25b714d40","agent_id":"node-a"}]"#
        )
        .is_err());
        assert!(parse_agent_authenticator(
            r#"[{"certificate_fingerprint":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","node_id":"00000000-0000-0000-0000-000000000000","agent_id":"node-a"}]"#
        )
        .is_err());
    }

    #[test]
    fn agent_identity_map_rejects_duplicates_and_unknown_fields() {
        let duplicate = r#"[
            {"certificate_fingerprint":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","node_id":"d7d5eaef-47f1-49d8-96c4-60f25b714d40","agent_id":"node-a"},
            {"certificate_fingerprint":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","node_id":"466c597d-2112-433a-b341-fd43125f4675","agent_id":"node-b"}
        ]"#;
        assert!(parse_agent_authenticator(duplicate).is_err());
        assert!(parse_agent_authenticator(
            r#"[{"certificate_fingerprint":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","node_id":"d7d5eaef-47f1-49d8-96c4-60f25b714d40","agent_id":"node-a","unexpected":true}]"#
        )
        .is_err());
    }
}
