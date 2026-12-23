#[cfg(feature = "mod-product")]
use std::time::Duration;

use crate::error::{Error, Result};
use crate::services::server_runtime_context::ServerRuntimeContext;

use product_config::*;

#[cfg(feature = "mod-inventory")]
mod storefront_stock;

/// Selects and connects the deployment-owned Product catalog provider before host composition.
///
/// The default is the embedded owner service. When `grpc` is selected, invalid configuration,
/// credential format, or connection failure aborts startup; the server never silently falls back to
/// embedded execution. A build without Product transport, or a deployment without
/// the selected Product owner, rejects explicit remote configuration before connecting.
pub async fn configure_product_catalog_deployment(ctx: &ServerRuntimeContext) -> Result<()> {
    let config = deployment_from_environment().map_err(Error::Message)?;
    configure_product_catalog_deployment_from_config(ctx, config).await
}

fn remote_product_registry(
    ctx: &ServerRuntimeContext,
    config: &ProductDeploymentConfig,
) -> Result<Option<rustok_core::ModuleRegistry>> {
    if config.read == ProductCatalogDeployment::Embedded
        && config.command == ProductCatalogDeployment::Embedded
    {
        return Ok(None);
    }

    ctx.require_remote_provider_owner(
        "product",
        "remote Product catalog deployment",
        cfg!(feature = "mod-product"),
        "mod-product",
    )
    .map(Some)
}

async fn configure_product_catalog_deployment_from_config(
    ctx: &ServerRuntimeContext,
    config: ProductDeploymentConfig,
) -> Result<()> {
    let Some(registry) = remote_product_registry(ctx, &config)? else {
        return Ok(());
    };

    #[cfg(not(all(feature = "mod-product", feature = "mod-inventory")))]
    let _ = registry;

    #[cfg(feature = "mod-product")]
    {
        use std::sync::Arc;

        use rustok_product::{ProductCatalogCommandRuntime, ProductCatalogReadRuntime};
        use rustok_product_ports::grpc::{
            GrpcProductCatalogReadConnectionConfig, ProductCatalogGrpcBearerToken,
        };

        if let ProductCatalogDeployment::Grpc(remote) = config.read {
            let authentication = ProductCatalogGrpcBearerToken::new(remote.bearer_token.expose())
                .map_err(|error| {
                Error::Message(format!(
                    "remote Product catalog authentication configuration failed: {error}"
                ))
            })?;
            let mut provider = GrpcProductCatalogReadConnectionConfig::new(remote.endpoint)
                .with_tls_domain(remote.tls_domain)
                .with_connect_timeout(Duration::from_millis(remote.connect_timeout_ms))
                .allow_insecure_loopback(remote.allow_insecure_loopback)
                .connect()
                .await
                .map_err(|error| {
                    Error::Message(format!(
                        "remote Product catalog provider initialization failed: {error}"
                    ))
                })?
                .with_authentication(authentication);
            let attached_values_enabled = config.attached_values_read_token.is_some();
            if let Some(token) = config.attached_values_read_token {
                let authentication = ProductCatalogGrpcBearerToken::new(token.expose())
                    .map_err(|error| Error::Message(format!(
                        "remote Product attached values authentication configuration failed: {error}"
                    )))?;
                provider = provider.with_attached_values_authentication(authentication);
            }
            if let Some(token) = config.variant_replay_token {
                let authentication = ProductCatalogGrpcBearerToken::new(token.expose())
                    .map_err(|error| Error::Message(format!(
                        "remote Product variant replay authentication configuration failed: {error}"
                    )))?;
                provider = provider.with_variant_replay_authentication(authentication);
            }
            if let Some(token) = config.locale_replay_token {
                let authentication = ProductCatalogGrpcBearerToken::new(token.expose())
                    .map_err(|error| Error::Message(format!(
                        "remote Product locale replay authentication configuration failed: {error}"
                    )))?;
                provider = provider.with_locale_replay_authentication(authentication);
            }
            let provider = Arc::new(provider);
            ctx.shared_insert(
                provider.clone() as Arc<dyn rustok_product_ports::ProductVariantReplayPort>
            );
            ctx.shared_insert(
                provider.clone() as Arc<dyn rustok_product_ports::ProductLocaleReplayPort>
            );
            let mut runtime = ProductCatalogReadRuntime::external(provider.clone())
                .with_variant_identity_read_port(provider.clone())
                .with_storefront_http_read_port(provider.clone())
                .with_storefront_tag_read_port(provider.clone())
                .with_storefront_category_read_port(provider.clone())
                .with_storefront_attribute_filter_read_port(provider.clone());
            if attached_values_enabled {
                runtime = runtime.with_attached_values_read_port(provider);
            }
            #[cfg(feature = "mod-inventory")]
            let runtime = if registry.contains("inventory") {
                let identities = runtime.variant_identity_read_port().ok_or_else(|| {
                    Error::Message(
                        "remote Product storefront stock needs selected SKU identities".to_owned(),
                    )
                })?;
                runtime.with_storefront_stock_hydrator(Arc::new(
                    storefront_stock::InventoryStorefrontHydrator::new(
                        ctx.db_clone(),
                        identities,
                        registry.clone(),
                    ),
                ))
            } else {
                runtime
            };
            ctx.shared_insert(runtime);

            tracing::info!(
                provider = "grpc",
                capability = "read",
                authentication = "bearer",
                insecure_loopback = remote.allow_insecure_loopback,
                "Product catalog deployment provider initialized"
            );
        }

        if let ProductCatalogDeployment::Grpc(remote) = config.command {
            let authentication = ProductCatalogGrpcBearerToken::new(remote.bearer_token.expose())
                .map_err(|error| {
                Error::Message(format!(
                    "remote Product catalog command authentication configuration failed: {error}"
                ))
            })?;
            let mut provider = GrpcProductCatalogReadConnectionConfig::new(remote.endpoint)
                .with_tls_domain(remote.tls_domain)
                .with_connect_timeout(Duration::from_millis(remote.connect_timeout_ms))
                .allow_insecure_loopback(remote.allow_insecure_loopback)
                .connect_command()
                .await
                .map_err(|error| {
                    Error::Message(format!(
                        "remote Product catalog command provider initialization failed: {error}"
                    ))
                })?
                .with_authentication(authentication);
            let attached_values_enabled = config.attached_values_write_token.is_some();
            if let Some(token) = config.attached_values_write_token {
                let authentication = ProductCatalogGrpcBearerToken::new(token.expose())
                    .map_err(|error| Error::Message(format!("remote Product attached values write authentication configuration failed: {error}")))?;
                provider = provider.with_attached_values_authentication(authentication);
            }
            let provider = Arc::new(provider);
            let mut runtime = ProductCatalogCommandRuntime::external(provider.clone());
            if attached_values_enabled {
                runtime = runtime.with_attached_values_write_port(provider);
            }
            ctx.shared_insert(runtime);

            tracing::info!(
                provider = "grpc",
                capability = "command",
                authentication = "bearer",
                insecure_loopback = remote.allow_insecure_loopback,
                "Product catalog command deployment provider initialized"
            );
        }

        Ok(())
    }

    #[cfg(not(feature = "mod-product"))]
    {
        Err(Error::BadRequest(
            "remote Product catalog deployment requires a build with mod-product".into(),
        ))
    }
}

mod product_config {
    use std::fmt;

    pub(super) const DEPLOYMENT_ENV: &str = "RUSTOK_PRODUCT_DEPLOYMENT";
    pub(super) const PROVIDER_ENV: &str = "RUSTOK_PRODUCT_CATALOG_PROVIDER";
    pub(super) const COMMAND_PROVIDER_ENV: &str = "RUSTOK_PRODUCT_COMMAND_PROVIDER";
    pub(super) const GRPC_ENDPOINT_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT";
    pub(super) const GRPC_BEARER_TOKEN_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN";
    pub(super) const ATTACHED_VALUES_READ_TOKEN_ENV: &str =
        "RUSTOK_PRODUCT_ATTACHED_VALUES_READ_GRPC_BEARER_TOKEN";
    pub(super) const ATTACHED_VALUES_WRITE_TOKEN_ENV: &str =
        "RUSTOK_PRODUCT_ATTACHED_VALUES_WRITE_GRPC_BEARER_TOKEN";
    pub(super) const LOCALE_REPLAY_TOKEN_ENV: &str =
        "RUSTOK_PRODUCT_LOCALE_REPLAY_GRPC_BEARER_TOKEN";
    pub(super) const VARIANT_REPLAY_TOKEN_ENV: &str =
        "RUSTOK_PRODUCT_VARIANT_REPLAY_GRPC_BEARER_TOKEN";
    pub(super) const COMMAND_GRPC_BEARER_TOKEN_ENV: &str =
        "RUSTOK_PRODUCT_CATALOG_COMMAND_GRPC_BEARER_TOKEN";
    pub(super) const TLS_DOMAIN_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_TLS_DOMAIN";
    pub(super) const CONNECT_TIMEOUT_MS_ENV: &str =
        "RUSTOK_PRODUCT_CATALOG_GRPC_CONNECT_TIMEOUT_MS";
    pub(super) const ALLOW_INSECURE_LOOPBACK_ENV: &str =
        "RUSTOK_PRODUCT_CATALOG_GRPC_ALLOW_INSECURE_LOOPBACK";
    pub(super) const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 5_000;

    #[derive(Debug, Clone, Eq, PartialEq)]
    pub(super) enum ProductCatalogDeployment {
        Embedded,
        Grpc(ProductCatalogGrpcDeployment),
    }

    #[derive(Debug, Clone, Eq, PartialEq)]
    pub(super) struct ProductDeploymentConfig {
        pub(super) read: ProductCatalogDeployment,
        pub(super) command: ProductCatalogDeployment,
        pub(super) attached_values_read_token: Option<ProductCatalogBearerSecret>,
        pub(super) attached_values_write_token: Option<ProductCatalogBearerSecret>,
        pub(super) variant_replay_token: Option<ProductCatalogBearerSecret>,
        pub(super) locale_replay_token: Option<ProductCatalogBearerSecret>,
    }

    #[derive(Clone, Eq, PartialEq)]
    pub(super) struct ProductCatalogBearerSecret(String);

    impl ProductCatalogBearerSecret {
        pub(super) fn new(value: impl Into<String>) -> Self {
            Self(value.into())
        }

        #[cfg(feature = "mod-product")]
        pub(super) fn expose(&self) -> &str {
            self.0.as_str()
        }
    }

    impl fmt::Debug for ProductCatalogBearerSecret {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("[REDACTED]")
        }
    }

    #[derive(Debug, Clone, Eq, PartialEq)]
    pub(super) struct ProductCatalogGrpcDeployment {
        pub(super) endpoint: String,
        pub(super) bearer_token: ProductCatalogBearerSecret,
        pub(super) tls_domain: Option<String>,
        pub(super) connect_timeout_ms: u64,
        pub(super) allow_insecure_loopback: bool,
    }

    pub(super) fn deployment_from_environment()
    -> std::result::Result<ProductDeploymentConfig, String> {
        deployment_from_reader(|name| {
            crate::common::settings::read_optional_environment_value(name)
                .map_err(|error| error.to_string())
        })
    }

    pub(super) fn deployment_from_reader(
        read: impl Fn(&str) -> std::result::Result<Option<String>, String>,
    ) -> std::result::Result<ProductDeploymentConfig, String> {
        let optional_env = |name: &str| {
            read(name).map(|value| {
                value
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty())
            })
        };
        let optional_secret_env =
            |name: &str| read(name).map(|value| value.filter(|value| !value.is_empty()));
        parse_product_deployment_config(
            optional_env(DEPLOYMENT_ENV)?.as_deref(),
            optional_env(PROVIDER_ENV)?.as_deref(),
            optional_env(COMMAND_PROVIDER_ENV)?.as_deref(),
            ProductGrpcEnvironment {
                endpoint: optional_env(GRPC_ENDPOINT_ENV)?.as_deref(),
                bearer_token: optional_secret_env(GRPC_BEARER_TOKEN_ENV)?.as_deref(),
                attached_values_read_token: optional_secret_env(ATTACHED_VALUES_READ_TOKEN_ENV)?
                    .as_deref(),
                attached_values_write_token: optional_secret_env(ATTACHED_VALUES_WRITE_TOKEN_ENV)?
                    .as_deref(),
                variant_replay_token: read(VARIANT_REPLAY_TOKEN_ENV)?.as_deref(),
                locale_replay_token: read(LOCALE_REPLAY_TOKEN_ENV)?.as_deref(),
                command_bearer_token: optional_secret_env(COMMAND_GRPC_BEARER_TOKEN_ENV)?
                    .as_deref(),
                tls_domain: optional_env(TLS_DOMAIN_ENV)?.as_deref(),
                connect_timeout_ms: optional_env(CONNECT_TIMEOUT_MS_ENV)?.as_deref(),
                allow_insecure_loopback: optional_env(ALLOW_INSECURE_LOOPBACK_ENV)?.as_deref(),
            },
        )
    }

    #[derive(Default)]
    pub(super) struct ProductGrpcEnvironment<'a> {
        pub(super) endpoint: Option<&'a str>,
        pub(super) bearer_token: Option<&'a str>,
        pub(super) attached_values_read_token: Option<&'a str>,
        pub(super) attached_values_write_token: Option<&'a str>,
        pub(super) variant_replay_token: Option<&'a str>,
        pub(super) locale_replay_token: Option<&'a str>,
        pub(super) command_bearer_token: Option<&'a str>,
        pub(super) tls_domain: Option<&'a str>,
        pub(super) connect_timeout_ms: Option<&'a str>,
        pub(super) allow_insecure_loopback: Option<&'a str>,
    }

    pub(super) fn parse_product_deployment_config(
        deployment: Option<&str>,
        read_provider: Option<&str>,
        command_provider: Option<&str>,
        ProductGrpcEnvironment {
            endpoint,
            bearer_token,
            attached_values_read_token,
            attached_values_write_token,
            variant_replay_token,
            locale_replay_token,
            command_bearer_token,
            tls_domain,
            connect_timeout_ms,
            allow_insecure_loopback,
        }: ProductGrpcEnvironment<'_>,
    ) -> std::result::Result<ProductDeploymentConfig, String> {
        let default_remote = uses_grpc(deployment, DEPLOYMENT_ENV)?.unwrap_or(false);
        let read_remote = uses_grpc(read_provider, PROVIDER_ENV)?.unwrap_or(default_remote);
        let command_remote =
            uses_grpc(command_provider, COMMAND_PROVIDER_ENV)?.unwrap_or(default_remote);
        let endpoint = normalize_optional(endpoint);
        let bearer_token = bearer_token.filter(|value| !value.is_empty());
        let command_bearer_token = command_bearer_token.filter(|value| !value.is_empty());
        let attached_values_read_token =
            attached_values_read_token.filter(|value| !value.is_empty());
        let attached_values_write_token =
            attached_values_write_token.filter(|value| !value.is_empty());
        if let Some(token) = variant_replay_token {
            if !read_remote {
                return Err(format!(
                    "{VARIANT_REPLAY_TOKEN_ENV} requires a grpc read provider"
                ));
            }
            if token.is_empty()
                || [
                    bearer_token,
                    command_bearer_token,
                    attached_values_read_token,
                    attached_values_write_token,
                ]
                .contains(&Some(token))
            {
                return Err(format!(
                    "{VARIANT_REPLAY_TOKEN_ENV} must be nonempty and differ from the other Product credentials"
                ));
            }
        }
        if let Some(token) = locale_replay_token {
            if !read_remote {
                return Err(format!(
                    "{LOCALE_REPLAY_TOKEN_ENV} requires a grpc read provider"
                ));
            }
            if token.is_empty()
                || [
                    bearer_token,
                    command_bearer_token,
                    attached_values_read_token,
                    attached_values_write_token,
                    variant_replay_token,
                ]
                .contains(&Some(token))
            {
                return Err(format!(
                    "{LOCALE_REPLAY_TOKEN_ENV} must be nonempty and differ from the other Product credentials"
                ));
            }
        }
        let tls_domain = normalize_optional(tls_domain);
        let timeout = parse_timeout(connect_timeout_ms)?;
        let allow_insecure_loopback_is_configured = allow_insecure_loopback
            .map(str::trim)
            .is_some_and(|value| !value.is_empty());
        let allow_insecure_loopback =
            parse_bool(allow_insecure_loopback, ALLOW_INSECURE_LOOPBACK_ENV, false)?;

        if command_bearer_token.is_some() && !command_remote {
            return Err(format!(
                "{COMMAND_GRPC_BEARER_TOKEN_ENV} requires a grpc command provider"
            ));
        }
        if let Some(token) = attached_values_read_token {
            if !read_remote {
                return Err(format!(
                    "{ATTACHED_VALUES_READ_TOKEN_ENV} requires a grpc read provider"
                ));
            }
            if Some(token) == bearer_token || Some(token) == command_bearer_token {
                return Err(format!(
                    "{ATTACHED_VALUES_READ_TOKEN_ENV} must differ from the catalog read and command credentials"
                ));
            }
        }
        if let Some(token) = attached_values_write_token {
            if !command_remote {
                return Err(format!(
                    "{ATTACHED_VALUES_WRITE_TOKEN_ENV} requires a grpc command provider"
                ));
            }
            if [
                bearer_token,
                command_bearer_token,
                attached_values_read_token,
            ]
            .contains(&Some(token))
            {
                return Err(format!(
                    "{ATTACHED_VALUES_WRITE_TOKEN_ENV} must differ from the other Product credentials"
                ));
            }
        }
        if !read_remote && !command_remote {
            if endpoint.is_some()
                || bearer_token.is_some()
                || tls_domain.is_some()
                || connect_timeout_ms.is_some()
                || allow_insecure_loopback_is_configured
            {
                return Err("remote Product catalog variables require a grpc provider".to_string());
            }
            return Ok(ProductDeploymentConfig {
                read: ProductCatalogDeployment::Embedded,
                command: ProductCatalogDeployment::Embedded,
                attached_values_read_token: None,
                attached_values_write_token: None,
                variant_replay_token: None,
                locale_replay_token: None,
            });
        }
        if bearer_token.is_some() && !read_remote {
            return Err(format!(
                "{GRPC_BEARER_TOKEN_ENV} requires a grpc read provider"
            ));
        }
        let endpoint = endpoint.ok_or_else(|| {
            format!("{GRPC_ENDPOINT_ENV} is required for a grpc Product catalog provider")
        })?;
        if bearer_token.is_some() && bearer_token == command_bearer_token {
            return Err(format!(
                "{COMMAND_GRPC_BEARER_TOKEN_ENV} must differ from {GRPC_BEARER_TOKEN_ENV}"
            ));
        }
        let configure = |remote: bool,
                         token: Option<&str>,
                         token_env: &str|
         -> std::result::Result<ProductCatalogDeployment, String> {
            if !remote {
                return Ok(ProductCatalogDeployment::Embedded);
            }
            let token = token
                .ok_or_else(|| format!("{token_env} is required for the selected grpc provider"))?;
            Ok(ProductCatalogDeployment::Grpc(
                ProductCatalogGrpcDeployment {
                    endpoint: endpoint.clone(),
                    bearer_token: ProductCatalogBearerSecret::new(token),
                    tls_domain: tls_domain.clone(),
                    connect_timeout_ms: timeout,
                    allow_insecure_loopback,
                },
            ))
        };
        Ok(ProductDeploymentConfig {
            read: configure(read_remote, bearer_token, GRPC_BEARER_TOKEN_ENV)?,
            command: configure(
                command_remote,
                command_bearer_token,
                COMMAND_GRPC_BEARER_TOKEN_ENV,
            )?,
            attached_values_read_token: attached_values_read_token
                .map(ProductCatalogBearerSecret::new),
            attached_values_write_token: attached_values_write_token
                .map(ProductCatalogBearerSecret::new),
            variant_replay_token: variant_replay_token.map(ProductCatalogBearerSecret::new),
            locale_replay_token: locale_replay_token.map(ProductCatalogBearerSecret::new),
        })
    }

    fn uses_grpc(value: Option<&str>, variable: &str) -> std::result::Result<Option<bool>, String> {
        match value.map(str::trim).filter(|value| !value.is_empty()) {
            None => Ok(None),
            Some(mode) if mode.eq_ignore_ascii_case("embedded") => Ok(Some(false)),
            Some(mode) if mode.eq_ignore_ascii_case("grpc") => Ok(Some(true)),
            Some(_) => Err(format!("{variable} must be either embedded or grpc")),
        }
    }

    fn parse_timeout(value: Option<&str>) -> std::result::Result<u64, String> {
        let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok(DEFAULT_CONNECT_TIMEOUT_MS);
        };
        value.parse::<u64>().map_err(|_| {
            format!("{CONNECT_TIMEOUT_MS_ENV} must be an integer number of milliseconds")
        })
    }

    fn parse_bool(
        value: Option<&str>,
        name: &str,
        default: bool,
    ) -> std::result::Result<bool, String> {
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
}

#[cfg(test)]
mod tests {
    use super::{
        COMMAND_GRPC_BEARER_TOKEN_ENV, ProductCatalogBearerSecret, ProductCatalogDeployment,
        ProductCatalogGrpcDeployment, ProductGrpcEnvironment, parse_product_deployment_config,
    };

    fn parse_deployment(
        provider: Option<&str>,
        endpoint: Option<&str>,
        bearer_token: Option<&str>,
        tls_domain: Option<&str>,
        timeout: Option<&str>,
        loopback: Option<&str>,
    ) -> Result<ProductCatalogDeployment, String> {
        parse_product_deployment_config(
            None,
            provider,
            None,
            ProductGrpcEnvironment {
                endpoint,
                bearer_token,
                tls_domain,
                connect_timeout_ms: timeout,
                allow_insecure_loopback: loopback,
                ..Default::default()
            },
        )
        .map(|config| config.read)
    }

    #[tokio::test]
    async fn remote_deployment_requires_selected_compiled_owner_before_connecting() {
        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let embedded =
            parse_product_deployment_config(None, None, None, ProductGrpcEnvironment::default())
                .unwrap();
        super::configure_product_catalog_deployment_from_config(&ctx, embedded)
            .await
            .unwrap();

        for (read, command) in [(true, false), (false, true), (true, true)] {
            let config = parse_product_deployment_config(
                None,
                read.then_some("grpc"),
                command.then_some("grpc"),
                ProductGrpcEnvironment {
                    // Invalid transport endpoint ensures the test must fail at
                    // owner admission, not connection validation.
                    endpoint: Some("not-a-url"),
                    bearer_token: read.then_some("read-secret"),
                    command_bearer_token: command.then_some("command-secret"),
                    ..Default::default()
                },
            )
            .unwrap();
            ctx.shared_remove::<rustok_core::ModuleRegistry>();
            let error =
                super::configure_product_catalog_deployment_from_config(&ctx, config.clone())
                    .await
                    .expect_err("remote provider requires a selected owner");
            if cfg!(feature = "mod-product") {
                assert!(error.to_string().contains("module registry is unavailable"));
            } else {
                assert!(
                    error
                        .to_string()
                        .contains("requires a build with mod-product")
                );
            }

            ctx.shared_insert(rustok_core::ModuleRegistry::new());
            let error =
                super::configure_product_catalog_deployment_from_config(&ctx, config.clone())
                    .await
                    .expect_err("unselected Product must never connect");
            if cfg!(feature = "mod-product") {
                assert!(
                    error
                        .to_string()
                        .contains("requires the selected product module")
                );
            } else {
                assert!(
                    error
                        .to_string()
                        .contains("requires a build with mod-product")
                );
            }
            assert!(!error.to_string().contains("read-secret"));
            assert!(!error.to_string().contains("command-secret"));

            #[cfg(feature = "mod-product")]
            {
                assert!(
                    ctx.shared_get::<rustok_product::ProductCatalogReadRuntime>()
                        .is_none()
                );
                assert!(
                    ctx.shared_get::<rustok_product::ProductCatalogCommandRuntime>()
                        .is_none()
                );
                ctx.shared_insert(
                    rustok_core::ModuleRegistry::new().register(rustok_product::ProductModule),
                );
                assert!(
                    super::remote_product_registry(&ctx, &config)
                        .unwrap()
                        .unwrap()
                        .contains("product")
                );
                let error = super::configure_product_catalog_deployment_from_config(&ctx, config)
                    .await
                    .expect_err("selected owner must still validate the transport");
                assert!(error.to_string().contains("provider initialization failed"));
                assert!(
                    ctx.shared_get::<rustok_product::ProductCatalogReadRuntime>()
                        .is_none()
                );
                assert!(
                    ctx.shared_get::<rustok_product::ProductCatalogCommandRuntime>()
                        .is_none()
                );
            }
        }
    }

    #[test]
    fn embedded_is_the_default() {
        assert_eq!(
            parse_deployment(None, None, None, None, None, None).unwrap(),
            ProductCatalogDeployment::Embedded
        );
    }

    #[test]
    fn grpc_requires_an_endpoint() {
        let error = parse_deployment(Some("grpc"), None, Some("catalog-secret"), None, None, None)
            .expect_err("remote Product deployment without endpoint must fail closed");
        assert!(error.contains("RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT"));
    }

    #[test]
    fn grpc_requires_a_bearer_token() {
        let error = parse_deployment(
            Some("grpc"),
            Some("https://product-catalog.internal"),
            None,
            None,
            None,
            None,
        )
        .expect_err("remote Product deployment without credential must fail closed");
        assert!(error.contains("RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN"));
    }

    #[test]
    fn grpc_configuration_preserves_transport_inputs() {
        assert_eq!(
            parse_deployment(
                Some("grpc"),
                Some("https://product-catalog.internal:7443"),
                Some("catalog-secret"),
                Some("product-catalog.internal"),
                Some("2500"),
                Some("false"),
            )
            .unwrap(),
            ProductCatalogDeployment::Grpc(ProductCatalogGrpcDeployment {
                endpoint: "https://product-catalog.internal:7443".to_string(),
                bearer_token: ProductCatalogBearerSecret::new("catalog-secret"),
                tls_domain: Some("product-catalog.internal".to_string()),
                connect_timeout_ms: 2500,
                allow_insecure_loopback: false,
            })
        );
    }

    #[test]
    fn bearer_secret_debug_is_redacted() {
        let deployment = parse_deployment(
            Some("grpc"),
            Some("https://product-catalog.internal:7443"),
            Some("catalog-secret"),
            None,
            None,
            None,
        )
        .unwrap();
        let debug = format!("{deployment:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("catalog-secret"));
    }

    #[test]
    fn remote_variables_are_not_silently_ignored_in_embedded_mode() {
        let error = parse_deployment(
            Some("embedded"),
            Some("https://product-catalog.internal"),
            None,
            None,
            None,
            None,
        )
        .expect_err("remote Product variables in embedded mode must be rejected");
        assert!(error.contains("require a grpc provider"));
    }

    #[test]
    fn bearer_token_is_not_silently_ignored_in_embedded_mode() {
        let error = parse_deployment(
            Some("embedded"),
            None,
            Some("catalog-secret"),
            None,
            None,
            None,
        )
        .expect_err("remote Product credential in embedded mode must be rejected");
        assert!(error.contains("require a grpc provider"));
    }

    #[test]
    fn explicit_loopback_flag_is_not_silently_ignored_in_embedded_mode() {
        let error = parse_deployment(Some("embedded"), None, None, None, None, Some("false"))
            .expect_err("explicit remote loopback configuration must require grpc mode");
        assert!(error.contains("require a grpc provider"));
    }

    #[test]
    fn invalid_boolean_is_rejected() {
        let error = parse_deployment(
            Some("grpc"),
            Some("https://product-catalog.internal"),
            Some("catalog-secret"),
            None,
            None,
            Some("maybe"),
        )
        .expect_err("invalid Product loopback flag must fail closed");
        assert!(error.contains("must be a boolean"));
    }

    #[test]
    fn unified_deployment_flag_configures_both_read_and_command() {
        let config = parse_product_deployment_config(
            Some("grpc"),
            None,
            None,
            ProductGrpcEnvironment {
                endpoint: Some("https://product-catalog.internal:7443"),
                bearer_token: Some("catalog-secret"),
                command_bearer_token: Some("command-secret"),
                attached_values_read_token: None,
                attached_values_write_token: None,
                variant_replay_token: None,
                locale_replay_token: None,
                tls_domain: Some("product-catalog.internal"),
                connect_timeout_ms: Some("3000"),
                allow_insecure_loopback: Some("false"),
            },
        )
        .expect("unified deployment should configure both");

        let expected = ProductCatalogGrpcDeployment {
            endpoint: "https://product-catalog.internal:7443".to_string(),
            bearer_token: ProductCatalogBearerSecret::new("catalog-secret"),
            tls_domain: Some("product-catalog.internal".to_string()),
            connect_timeout_ms: 3000,
            allow_insecure_loopback: false,
        };

        assert_eq!(
            config.read,
            ProductCatalogDeployment::Grpc(expected.clone())
        );
        assert_eq!(
            config.command,
            ProductCatalogDeployment::Grpc(ProductCatalogGrpcDeployment {
                bearer_token: ProductCatalogBearerSecret::new("command-secret"),
                ..expected
            })
        );
        assert!(!format!("{config:?}").contains("command-secret"));
    }

    #[test]
    fn unreadable_deployment_values_never_select_embedded_or_drop_credentials() {
        for variable in [
            super::DEPLOYMENT_ENV,
            super::PROVIDER_ENV,
            super::COMMAND_PROVIDER_ENV,
            super::GRPC_ENDPOINT_ENV,
            super::GRPC_BEARER_TOKEN_ENV,
            super::COMMAND_GRPC_BEARER_TOKEN_ENV,
            super::ATTACHED_VALUES_READ_TOKEN_ENV,
            super::ATTACHED_VALUES_WRITE_TOKEN_ENV,
            super::TLS_DOMAIN_ENV,
            super::CONNECT_TIMEOUT_MS_ENV,
            super::ALLOW_INSECURE_LOOPBACK_ENV,
            super::VARIANT_REPLAY_TOKEN_ENV,
            super::LOCALE_REPLAY_TOKEN_ENV,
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

    #[test]
    fn command_only_deployment_rejects_an_unused_read_token() {
        let error = parse_product_deployment_config(
            Some("embedded"),
            None,
            Some("grpc"),
            ProductGrpcEnvironment {
                endpoint: Some("https://product-catalog.internal:7443"),
                bearer_token: Some("catalog-secret"),
                command_bearer_token: Some("command-secret"),
                ..Default::default()
            },
        )
        .expect_err("read credentials require a remote read provider");
        assert!(error.contains("RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN"));
        assert!(!error.contains("catalog-secret"));
    }

    #[test]
    fn independent_command_provider_flag_configures_only_command() {
        let config = parse_product_deployment_config(
            Some("embedded"),
            None,
            Some("grpc"),
            ProductGrpcEnvironment {
                endpoint: Some("https://product-catalog.internal:7443"),
                command_bearer_token: Some("command-secret"),
                ..Default::default()
            },
        )
        .expect("independent command provider should configure command");

        assert_eq!(config.read, ProductCatalogDeployment::Embedded);
        assert!(matches!(config.command, ProductCatalogDeployment::Grpc(_)));
    }

    #[test]
    fn independent_read_provider_flag_configures_only_read() {
        let config = parse_product_deployment_config(
            Some("grpc"),
            None,
            Some("embedded"),
            ProductGrpcEnvironment {
                endpoint: Some("https://product-catalog.internal:7443"),
                bearer_token: Some("catalog-secret"),
                ..Default::default()
            },
        )
        .expect("independent read provider should configure read");

        assert!(matches!(config.read, ProductCatalogDeployment::Grpc(_)));
        assert_eq!(config.command, ProductCatalogDeployment::Embedded);
    }

    #[test]
    fn legacy_read_provider_keeps_default_commands_embedded() {
        let config = parse_product_deployment_config(
            None,
            Some("grpc"),
            None,
            ProductGrpcEnvironment {
                endpoint: Some("http://127.0.0.1:7443"),
                bearer_token: Some("catalog-secret"),
                connect_timeout_ms: Some("2500"),
                allow_insecure_loopback: Some("true"),
                ..Default::default()
            },
        )
        .expect("remote read settings apply to the selected read provider");

        assert!(matches!(config.read, ProductCatalogDeployment::Grpc(_)));
        assert_eq!(config.command, ProductCatalogDeployment::Embedded);
    }

    #[test]
    fn grpc_commands_require_a_distinct_bearer_token() {
        for (token, expected_error) in [
            (None, "is required"),
            (Some("catalog-secret"), "must differ"),
        ] {
            let error = parse_product_deployment_config(
                Some("grpc"),
                None,
                None,
                ProductGrpcEnvironment {
                    endpoint: Some("https://product-catalog.internal:7443"),
                    bearer_token: Some("catalog-secret"),
                    command_bearer_token: token,
                    ..Default::default()
                },
            )
            .unwrap_err();
            assert!(error.contains(COMMAND_GRPC_BEARER_TOKEN_ENV));
            assert!(error.contains(expected_error));
        }
    }

    #[test]
    fn attached_values_credential_requires_a_remote_read_provider_and_a_distinct_secret() {
        let parse = |provider, token| {
            parse_product_deployment_config(
                None,
                provider,
                Some("grpc"),
                ProductGrpcEnvironment {
                    endpoint: Some("https://product-catalog.internal:7443"),
                    bearer_token: Some("catalog-secret"),
                    command_bearer_token: Some("command-secret"),
                    attached_values_read_token: Some(token),
                    ..Default::default()
                },
            )
        };
        assert!(
            parse(None, "attached-secret")
                .unwrap_err()
                .contains("requires a grpc read provider")
        );
        for token in ["catalog-secret", "command-secret"] {
            assert!(
                parse(Some("grpc"), token)
                    .unwrap_err()
                    .contains("must differ")
            );
        }
        let config = parse(Some("grpc"), "attached-secret").unwrap();
        assert_eq!(
            config.attached_values_read_token,
            Some(ProductCatalogBearerSecret::new("attached-secret"))
        );
    }

    #[test]
    fn attached_values_write_credential_requires_remote_commands_and_a_distinct_secret() {
        let parse = |provider, token| {
            parse_product_deployment_config(
                None,
                Some("grpc"),
                provider,
                ProductGrpcEnvironment {
                    endpoint: Some("https://product-catalog.internal:7443"),
                    bearer_token: Some("catalog-secret"),
                    command_bearer_token: provider.map(|_| "command-secret"),
                    attached_values_read_token: Some("attached-read-secret"),
                    attached_values_write_token: Some(token),
                    ..Default::default()
                },
            )
        };
        assert!(
            parse(None, "attached-write-secret")
                .unwrap_err()
                .contains("requires a grpc command provider")
        );
        for token in ["catalog-secret", "command-secret", "attached-read-secret"] {
            assert!(
                parse(Some("grpc"), token)
                    .unwrap_err()
                    .contains("must differ")
            );
        }
        assert!(
            parse(Some("grpc"), "attached-write-secret")
                .unwrap()
                .attached_values_write_token
                .is_some()
        );
    }
}
