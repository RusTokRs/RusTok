#[cfg(any(feature = "mod-profiles", feature = "media-grpc"))]
use std::time::Duration;

use crate::error::{Error, Result};
use crate::services::server_runtime_context::ServerRuntimeContext;

const PROVIDER_ENV: &str = "RUSTOK_PROFILE_MEDIA_PROVIDER";
const GRPC_ENDPOINT_ENV: &str = "RUSTOK_PROFILE_MEDIA_GRPC_ENDPOINT";
const PUBLIC_ORIGIN_ENV: &str = "RUSTOK_PROFILE_MEDIA_PUBLIC_ORIGIN";
const TLS_DOMAIN_ENV: &str = "RUSTOK_PROFILE_MEDIA_GRPC_TLS_DOMAIN";
const CONNECT_TIMEOUT_MS_ENV: &str = "RUSTOK_PROFILE_MEDIA_GRPC_CONNECT_TIMEOUT_MS";
const ALLOW_INSECURE_LOOPBACK_ENV: &str = "RUSTOK_PROFILE_MEDIA_GRPC_ALLOW_INSECURE_LOOPBACK";
const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 5_000;

#[derive(Debug, Clone, Eq, PartialEq)]
enum ProfileMediaPublicImageDeployment {
    Embedded,
    Grpc(ProfileMediaPublicImageGrpcDeployment),
}

#[derive(Debug, Clone, Eq, PartialEq)]
struct ProfileMediaPublicImageGrpcDeployment {
    endpoint: String,
    public_origin: Option<String>,
    tls_domain: Option<String>,
    connect_timeout_ms: u64,
    allow_insecure_loopback: bool,
}

pub async fn configure_profile_media_public_image_deployment(
    ctx: &ServerRuntimeContext,
) -> Result<()> {
    let deployment = deployment_from_environment().map_err(Error::Message)?;
    configure_profile_media_public_image_deployment_from_config(ctx, deployment).await
}

fn remote_media_registry(
    ctx: &ServerRuntimeContext,
    deployment: &ProfileMediaPublicImageDeployment,
) -> Result<Option<rustok_core::ModuleRegistry>> {
    if *deployment == ProfileMediaPublicImageDeployment::Embedded {
        return Ok(None);
    }

    // The transport is for a Media-owned presentation capability, not
    // authority to activate Profiles or other consuming modules.
    ctx.require_remote_provider_owner(
        "media",
        "remote Media public-image deployment",
        cfg!(any(feature = "mod-profiles", feature = "media-grpc")),
        "mod-profiles or media-grpc",
    )
    .map(Some)
}

async fn configure_profile_media_public_image_deployment_from_config(
    ctx: &ServerRuntimeContext,
    deployment: ProfileMediaPublicImageDeployment,
) -> Result<()> {
    if remote_media_registry(ctx, &deployment)?.is_none() {
        return Ok(());
    }

    #[cfg(any(feature = "mod-profiles", feature = "media-grpc"))]
    {
        use std::sync::Arc;

        use rustok_media::{MediaPublicImageProvider, MediaPublicImageReadPort};
        use rustok_media_ports::grpc::GrpcMediaPublicImageConnectionConfig;

        let ProfileMediaPublicImageDeployment::Grpc(remote) = deployment else {
            return Ok(());
        };

        let connection = GrpcMediaPublicImageConnectionConfig::new(remote.endpoint)
            .with_public_origin(remote.public_origin.clone())
            .with_tls_domain(remote.tls_domain)
            .with_connect_timeout(Duration::from_millis(remote.connect_timeout_ms))
            .allow_insecure_loopback(remote.allow_insecure_loopback);
        let provider = connection.connect().await.map_err(|error| {
            Error::Message(format!(
                "remote Media public-image provider initialization failed: {error}"
            ))
        })?;
        let provider: Arc<dyn MediaPublicImageReadPort> = Arc::new(provider);
        ctx.shared_insert(MediaPublicImageProvider::new(provider));

        tracing::info!(
            provider = "grpc",
            public_origin_configured = remote.public_origin.is_some(),
            insecure_loopback = remote.allow_insecure_loopback,
            "Media public-image deployment provider initialized"
        );
        Ok(())
    }

    #[cfg(not(any(feature = "mod-profiles", feature = "media-grpc")))]
    {
        Err(Error::BadRequest(
            "remote Media public-image deployment requires a build with mod-profiles or media-grpc"
                .into(),
        ))
    }
}

fn deployment_from_environment() -> std::result::Result<ProfileMediaPublicImageDeployment, String> {
    deployment_from_reader(|name| {
        crate::common::settings::read_optional_environment_value(name)
            .map_err(|error| error.to_string())
    })
}

fn deployment_from_reader(
    read: impl Fn(&str) -> std::result::Result<Option<String>, String>,
) -> std::result::Result<ProfileMediaPublicImageDeployment, String> {
    let optional_env = |name: &str| {
        read(name).map(|value| {
            value
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        })
    };
    parse_deployment(
        optional_env(PROVIDER_ENV)?.as_deref(),
        optional_env(GRPC_ENDPOINT_ENV)?.as_deref(),
        optional_env(PUBLIC_ORIGIN_ENV)?.as_deref(),
        optional_env(TLS_DOMAIN_ENV)?.as_deref(),
        optional_env(CONNECT_TIMEOUT_MS_ENV)?.as_deref(),
        optional_env(ALLOW_INSECURE_LOOPBACK_ENV)?.as_deref(),
    )
}

fn parse_deployment(
    provider: Option<&str>,
    endpoint: Option<&str>,
    public_origin: Option<&str>,
    tls_domain: Option<&str>,
    connect_timeout_ms: Option<&str>,
    allow_insecure_loopback: Option<&str>,
) -> std::result::Result<ProfileMediaPublicImageDeployment, String> {
    let provider = provider
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("embedded")
        .to_ascii_lowercase();
    let endpoint = normalize_optional(endpoint);
    let public_origin = normalize_optional(public_origin);
    let tls_domain = normalize_optional(tls_domain);
    let timeout = parse_timeout(connect_timeout_ms)?;
    let allow_insecure_loopback_is_configured = allow_insecure_loopback
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    let allow_insecure_loopback =
        parse_bool(allow_insecure_loopback, ALLOW_INSECURE_LOOPBACK_ENV, false)?;

    match provider.as_str() {
        "embedded" => {
            if endpoint.is_some()
                || public_origin.is_some()
                || tls_domain.is_some()
                || connect_timeout_ms.is_some()
                || allow_insecure_loopback_is_configured
            {
                return Err(format!(
                    "remote Media variables require {PROVIDER_ENV}=grpc"
                ));
            }
            Ok(ProfileMediaPublicImageDeployment::Embedded)
        }
        "grpc" => {
            let endpoint = endpoint.ok_or_else(|| {
                format!("{GRPC_ENDPOINT_ENV} is required when {PROVIDER_ENV}=grpc")
            })?;
            Ok(ProfileMediaPublicImageDeployment::Grpc(
                ProfileMediaPublicImageGrpcDeployment {
                    endpoint,
                    public_origin,
                    tls_domain,
                    connect_timeout_ms: timeout,
                    allow_insecure_loopback,
                },
            ))
        }
        _ => Err(format!("{PROVIDER_ENV} must be either embedded or grpc")),
    }
}

fn parse_timeout(value: Option<&str>) -> std::result::Result<u64, String> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(DEFAULT_CONNECT_TIMEOUT_MS);
    };
    value
        .parse::<u64>()
        .map_err(|_| format!("{CONNECT_TIMEOUT_MS_ENV} must be an integer number of milliseconds"))
}

fn parse_bool(value: Option<&str>, name: &str, default: bool) -> std::result::Result<bool, String> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(default);
    };
    match value.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(format!("{name} must be a boolean")),
    }
}

fn normalize_optional(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::{
        ProfileMediaPublicImageDeployment, ProfileMediaPublicImageGrpcDeployment, parse_deployment,
    };

    #[test]
    fn unreadable_deployment_values_do_not_fall_back_to_embedded() {
        for variable in [
            super::PROVIDER_ENV,
            super::GRPC_ENDPOINT_ENV,
            super::PUBLIC_ORIGIN_ENV,
            super::TLS_DOMAIN_ENV,
            super::CONNECT_TIMEOUT_MS_ENV,
            super::ALLOW_INSECURE_LOOPBACK_ENV,
        ] {
            let error = super::deployment_from_reader(|name| {
                if name == variable {
                    Err(format!("{name} must be valid UTF-8"))
                } else {
                    Ok(None)
                }
            })
            .expect_err("unreadable deployment variable must not become absence");
            assert_eq!(error, format!("{variable} must be valid UTF-8"));
        }
    }

    #[tokio::test]
    async fn remote_deployment_requires_selected_compiled_owner_before_connecting() {
        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        super::configure_profile_media_public_image_deployment_from_config(
            &ctx,
            ProfileMediaPublicImageDeployment::Embedded,
        )
        .await
        .unwrap();
        let deployment =
            parse_deployment(Some("grpc"), Some("not-a-url"), None, None, None, None).unwrap();

        let transport_compiled = cfg!(any(feature = "mod-profiles", feature = "media-grpc"));
        let error = super::configure_profile_media_public_image_deployment_from_config(
            &ctx,
            deployment.clone(),
        )
        .await
        .expect_err("remote provider requires a selected owner");
        if transport_compiled {
            assert!(error.to_string().contains("module registry is unavailable"));
        } else {
            assert!(
                error
                    .to_string()
                    .contains("requires a build with mod-profiles or media-grpc")
            );
        }

        ctx.shared_insert(rustok_core::ModuleRegistry::new());
        let error = super::configure_profile_media_public_image_deployment_from_config(
            &ctx,
            deployment.clone(),
        )
        .await
        .expect_err("unselected Media must never connect");
        if transport_compiled {
            assert!(
                error
                    .to_string()
                    .contains("requires the selected media module")
            );
        } else {
            assert!(
                error
                    .to_string()
                    .contains("requires a build with mod-profiles or media-grpc")
            );
        }

        #[cfg(any(feature = "mod-profiles", feature = "media-grpc"))]
        {
            assert!(
                ctx.shared_get::<rustok_media::MediaPublicImageProvider>()
                    .is_none()
            );
            ctx.shared_insert(
                rustok_core::ModuleRegistry::new().register(rustok_media::MediaModule),
            );
            let registry = super::remote_media_registry(&ctx, &deployment)
                .unwrap()
                .unwrap();
            assert!(registry.contains("media"));
            assert!(!registry.contains("profiles"));
            let error = super::configure_profile_media_public_image_deployment_from_config(
                &ctx, deployment,
            )
            .await
            .expect_err("selected Media must still validate the transport");
            assert!(error.to_string().contains("provider initialization failed"));
            assert!(
                ctx.shared_get::<rustok_media::MediaPublicImageProvider>()
                    .is_none()
            );
        }
    }

    #[test]
    fn embedded_is_the_default() {
        assert_eq!(
            parse_deployment(None, None, None, None, None, None).unwrap(),
            ProfileMediaPublicImageDeployment::Embedded
        );
    }

    #[test]
    fn grpc_requires_an_endpoint() {
        let error = parse_deployment(Some("grpc"), None, None, None, None, None)
            .expect_err("remote deployment without endpoint must fail closed");
        assert!(error.contains("RUSTOK_PROFILE_MEDIA_GRPC_ENDPOINT"));
    }

    #[test]
    fn grpc_configuration_preserves_transport_inputs() {
        assert_eq!(
            parse_deployment(
                Some("grpc"),
                Some("https://media.internal:7443"),
                Some("https://media.example.com"),
                Some("media.internal"),
                Some("2500"),
                Some("false"),
            )
            .unwrap(),
            ProfileMediaPublicImageDeployment::Grpc(ProfileMediaPublicImageGrpcDeployment {
                endpoint: "https://media.internal:7443".to_string(),
                public_origin: Some("https://media.example.com".to_string()),
                tls_domain: Some("media.internal".to_string()),
                connect_timeout_ms: 2500,
                allow_insecure_loopback: false,
            })
        );
    }

    #[test]
    fn remote_variables_are_not_silently_ignored_in_embedded_mode() {
        let error = parse_deployment(
            Some("embedded"),
            Some("https://media.internal"),
            None,
            None,
            None,
            None,
        )
        .expect_err("remote variables in embedded mode must be rejected");
        assert!(error.contains("require RUSTOK_PROFILE_MEDIA_PROVIDER=grpc"));
    }

    #[test]
    fn explicit_loopback_flag_is_not_silently_ignored_in_embedded_mode() {
        let error = parse_deployment(Some("embedded"), None, None, None, None, Some("false"))
            .expect_err("explicit remote loopback configuration must require grpc mode");
        assert!(error.contains("require RUSTOK_PROFILE_MEDIA_PROVIDER=grpc"));
    }

    #[test]
    fn invalid_boolean_is_rejected() {
        let error = parse_deployment(
            Some("grpc"),
            Some("https://media.internal"),
            None,
            None,
            None,
            Some("maybe"),
        )
        .expect_err("invalid loopback flag must fail closed");
        assert!(error.contains("must be a boolean"));
    }
}
