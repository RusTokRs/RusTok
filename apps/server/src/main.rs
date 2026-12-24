/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use rustok_runtime::{ManagedCoreStartupFailure, ManagedCoreStartupStage};
use rustok_telemetry::{LogFormat, TelemetryConfig};
use std::ffi::{OsStr, OsString};

const DEFAULT_STACK_SIZE: usize = 8 * 1024 * 1024;
const MIN_STACK_SIZE: usize = 2 * 1024 * 1024;
const MAX_STACK_SIZE: usize = 64 * 1024 * 1024;

#[allow(clippy::print_stderr)]
fn main() -> std::process::ExitCode {
    match run_main() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            if let Some(failure) = error.downcast_ref::<ManagedCoreStartupFailure>() {
                eprintln!("Error: {failure}");
                std::process::ExitCode::from(failure.stage.exit_code())
            } else {
                // Preserve ordinary command failures and their existing diagnostics.
                eprintln!("Error: {error:?}");
                std::process::ExitCode::FAILURE
            }
        }
    }
}

fn run_main() -> eyre::Result<()> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let [command, nonce] = args.as_slice()
        && command == OsStr::new(rustok_runtime::NATIVE_STARTUP_PROBE_COMMAND)
    {
        let nonce = nonce
            .to_str()
            .and_then(|value| uuid::Uuid::parse_str(value).ok())
            .filter(|id| !id.is_nil())
            .ok_or_else(|| eyre::eyre!("Native startup probe requires a non-nil nonce"))?;
        return native_startup_probe(nonce);
    }
    if let [command, port] = args.as_slice()
        && command == OsStr::new("native-candidate")
    {
        let port = port
            .to_str()
            .and_then(|value| value.parse::<std::num::NonZeroU16>().ok())
            .ok_or_else(|| eyre::eyre!("Native candidate requires a nonzero IPv4 loopback port"))?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        runtime.block_on(rustok_server::host::run_candidate(port))?;
        return Ok(());
    }
    if is_validate_jwt_keyring_command(&args) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(rustok_server::host::validate_jwt_keyring_bootstrap())?;
        #[allow(clippy::print_stdout)]
        {
            println!("JWT keyring document validated");
        }
        return Ok(());
    }
    #[cfg(all(feature = "mod-forum", feature = "mod-social_graph"))]
    if let [command, manifest, attestation] = args.as_slice()
        && (command == OsStr::new("verify-journal-rebind")
            || command == OsStr::new("verify-closed-journal-successor")
            || command == OsStr::new("verify-successor-host-settlement")
            || command == OsStr::new("verify-successor-owner-settlement")
            || command == OsStr::new("verify-successor-global-settlement"))
        && attestation == OsStr::new("--attest-offline")
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let evidence = runtime.block_on(async {
            use rustok_server::services::journal_rebind_preflight;
            if command == OsStr::new("verify-successor-global-settlement") {
                journal_rebind_preflight::verify_successor_global_manifest(std::path::Path::new(
                    manifest,
                ))
                .await
            } else if command == OsStr::new("verify-successor-owner-settlement") {
                journal_rebind_preflight::verify_successor_owner_manifest(std::path::Path::new(
                    manifest,
                ))
                .await
            } else if command == OsStr::new("verify-successor-host-settlement") {
                journal_rebind_preflight::verify_successor_host_manifest(std::path::Path::new(
                    manifest,
                ))
                .await
            } else if command == OsStr::new("verify-closed-journal-successor") {
                journal_rebind_preflight::verify_closed_manifest(std::path::Path::new(manifest))
                    .await
            } else {
                journal_rebind_preflight::verify_manifest(std::path::Path::new(manifest)).await
            }
        })?;
        #[allow(clippy::print_stdout)]
        {
            println!("{}", serde_json::to_string_pretty(&evidence)?);
        }
        return Ok(());
    }
    #[cfg(all(feature = "mod-forum", feature = "mod-social_graph"))]
    if let [command, manifest, observation, operator, attestation] = args.as_slice()
        && (command == OsStr::new("record-journal-rebind")
            || command == OsStr::new("commit-closed-journal-rebind")
            || command == OsStr::new("release-closed-journal-successor")
            || command == OsStr::new("retire-journal-successor-to-outbox"))
        && attestation == OsStr::new("--attest-offline")
    {
        let parse_id = |value: &OsStr| -> eyre::Result<uuid::Uuid> {
            value
                .to_str()
                .and_then(|value| uuid::Uuid::parse_str(value).ok())
                .filter(|id| !id.is_nil())
                .ok_or_else(|| eyre::eyre!("Observation and operator IDs must be non-nil UUIDs"))
        };
        let observation_id = parse_id(observation)?;
        let operator_id = parse_id(operator)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let evidence = runtime.block_on(async {
            use rustok_server::services::journal_rebind_preflight;
            if command == OsStr::new("retire-journal-successor-to-outbox") {
                journal_rebind_preflight::retire_successor_manifest(
                    std::path::Path::new(manifest),
                    observation_id,
                    operator_id,
                )
                .await
            } else if command == OsStr::new("release-closed-journal-successor") {
                journal_rebind_preflight::release_closed_manifest(
                    std::path::Path::new(manifest),
                    observation_id,
                    operator_id,
                )
                .await
            } else if command == OsStr::new("commit-closed-journal-rebind") {
                journal_rebind_preflight::commit_closed_manifest(
                    std::path::Path::new(manifest),
                    observation_id,
                    operator_id,
                )
                .await
            } else {
                journal_rebind_preflight::record_manifest(
                    std::path::Path::new(manifest),
                    observation_id,
                    operator_id,
                )
                .await
            }
        })?;
        #[allow(clippy::print_stdout)]
        {
            println!("{}", serde_json::to_string_pretty(&evidence)?);
        }
        return Ok(());
    }
    #[cfg(all(feature = "mod-forum", feature = "mod-social_graph"))]
    if let [command, manifest, operator, attestation] = args.as_slice()
        && command == OsStr::new("adopt-historical-subscriptions")
        && attestation == OsStr::new("--attest-offline")
    {
        let operator = operator
            .to_str()
            .and_then(|value| uuid::Uuid::parse_str(value).ok())
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                eyre::eyre!("Historical subscription adoption requires a non-nil operator UUID")
            })?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let evidence = runtime.block_on(
            rustok_server::services::journal_rebind_preflight::adopt_historical_subscription_manifest(
                std::path::Path::new(manifest), operator,
            ),
        )?;
        #[allow(clippy::print_stdout)]
        {
            println!("{}", serde_json::to_string_pretty(&evidence)?);
        }
        return Ok(());
    }
    #[cfg(all(feature = "mod-forum", feature = "mod-social_graph"))]
    if let [command, observation, max_rows, attestation] = args.as_slice()
        && command == OsStr::new("compact-retired-journal-completions")
        && attestation == OsStr::new("--attest-offline")
    {
        let observation_id = observation
            .to_str()
            .and_then(|value| uuid::Uuid::parse_str(value).ok())
            .filter(|id| !id.is_nil())
            .ok_or_else(|| eyre::eyre!("Compaction requires a non-nil transition UUID"))?;
        let max_rows = max_rows
            .to_str()
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|count| (1..=4096).contains(count))
            .ok_or_else(|| eyre::eyre!("Compaction batch size must be in 1..=4096"))?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let evidence = runtime.block_on(
            rustok_server::services::journal_rebind_preflight::compact_retired_journal(
                observation_id,
                max_rows,
            ),
        )?;
        #[allow(clippy::print_stdout)]
        {
            println!("{}", serde_json::to_string_pretty(&evidence)?);
        }
        return Ok(());
    }
    if matches!(args.as_slice(), [command] if command == OsStr::new(rustok_runtime::MANAGED_CORE_UPDATE_COMMAND))
    {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        runtime.block_on(rustok_server::host::run_managed_update())?;
        return Ok(());
    }
    if matches!(args.as_slice(), [command] if command == OsStr::new(rustok_runtime::MANAGED_CORE_RECOVERY_COMMAND))
    {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        runtime.block_on(rustok_server::host::run_managed_recovery())?;
        return Ok(());
    }
    let managed = matches!(args.as_slice(), [command] if command == OsStr::new("native-managed"));
    if !args.is_empty() && !managed {
        return Err(eyre::eyre!("Unknown rustok-server command"));
    }

    let stack_size =
        parse_thread_stack_size(std::env::var("RUSTOK_THREAD_STACK_SIZE").ok().as_deref());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(stack_size)
        .build()?;
    runtime.block_on(run_server(managed))
}

fn native_startup_probe(nonce: uuid::Uuid) -> eyre::Result<()> {
    // Never call host::run here: the verifier must not open the application
    // database, run bootstrap/DDL, start workers, or bind a serving listener.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let identity = runtime.block_on(async {
        tokio::spawn(async { rustok_distribution::composition_identity() }).await
    })?;
    let response = rustok_runtime::NativeStartupProbeResponse {
        nonce,
        composition_revision: identity.revision,
        composition_hash: identity.hash,
    };
    serde_json::to_writer(std::io::stdout().lock(), &response)?;
    Ok(())
}

async fn run_server(managed: bool) -> eyre::Result<()> {
    // The OTLP gRPC channel spawns its worker on the current Tokio runtime.
    let telemetry_cfg = telemetry_config();
    let has_otel = telemetry_cfg.otel.is_some();
    let _telemetry = rustok_telemetry::init(telemetry_cfg).map_err(|error| {
        if managed {
            eyre::Report::new(ManagedCoreStartupFailure {
                stage: ManagedCoreStartupStage::Telemetry,
            })
        } else {
            error.into()
        }
    })?;
    let result: eyre::Result<()> = if managed {
        rustok_server::host::run_managed_classified()
            .await
            .map_err(Into::into)
    } else {
        rustok_server::host::run().await.map_err(Into::into)
    };
    if result.is_err() {
        tracing::error!(
            failure_code = "server_host_terminated",
            "RusTok Axum host terminated with fatal error"
        );
    }
    if has_otel {
        rustok_telemetry::otel::shutdown().await;
    }
    result
}

fn is_validate_jwt_keyring_command(args: &[OsString]) -> bool {
    args.len() == 1 && args[0].as_os_str() == OsStr::new("validate-jwt-keyring")
}

fn parse_thread_stack_size(raw: Option<&str>) -> usize {
    raw.and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&size| (MIN_STACK_SIZE..=MAX_STACK_SIZE).contains(&size))
        .unwrap_or(DEFAULT_STACK_SIZE)
}

fn parse_log_format(raw: Option<&str>) -> LogFormat {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("json") => LogFormat::Json,
        _ => LogFormat::Pretty,
    }
}

fn parse_metrics_enabled(raw: Option<&str>) -> bool {
    !matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "false" | "no" | "off")
    )
}

fn resolve_service_name(otel_name: Option<String>, rustok_name: Option<String>) -> String {
    otel_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| {
            rustok_name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
        })
        .unwrap_or("rustok-server")
        .to_string()
}

fn parse_otel_enabled(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("true" | "1" | "yes" | "on")
    )
}

fn resolve_otel_config(
    otel_enabled_raw: Option<&str>,
    service_name: &str,
    build_base: impl FnOnce() -> rustok_telemetry::otel::OtelConfig,
) -> Option<rustok_telemetry::otel::OtelConfig> {
    if !parse_otel_enabled(otel_enabled_raw) {
        return None;
    }

    let mut config = build_base();
    config.enabled = true;
    config.service_name = service_name.to_string();
    Some(config)
}

fn telemetry_config() -> TelemetryConfig {
    let log_format = parse_log_format(std::env::var("RUSTOK_LOG_FORMAT").ok().as_deref());
    let metrics = parse_metrics_enabled(std::env::var("RUSTOK_METRICS").ok().as_deref());
    let service_name = resolve_service_name(
        std::env::var("OTEL_SERVICE_NAME").ok(),
        std::env::var("RUSTOK_SERVICE_NAME").ok(),
    );
    let otel_enabled_raw = std::env::var("OTEL_ENABLED").ok();
    let otel = resolve_otel_config(
        otel_enabled_raw.as_deref(),
        &service_name,
        rustok_telemetry::otel::OtelConfig::from_env,
    );

    TelemetryConfig {
        service_name,
        log_format,
        metrics,
        otel,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyring_validation_command_requires_exact_invocation() {
        assert!(is_validate_jwt_keyring_command(&[OsString::from(
            "validate-jwt-keyring"
        )]));
        assert!(!is_validate_jwt_keyring_command(&[]));
        assert!(!is_validate_jwt_keyring_command(&[
            OsString::from("validate-jwt-keyring"),
            OsString::from("extra"),
        ]));
        assert!(!is_validate_jwt_keyring_command(&[OsString::from(
            "validate"
        )]));
    }

    #[cfg(unix)]
    #[test]
    fn keyring_command_rejects_non_unicode_arguments_without_panicking() {
        use std::os::unix::ffi::OsStringExt;

        let argument = OsString::from_vec(vec![0xff]);
        assert!(!is_validate_jwt_keyring_command(&[argument]));
    }

    #[test]
    fn thread_stack_size_defaults_to_8mb() {
        assert_eq!(parse_thread_stack_size(None), DEFAULT_STACK_SIZE);
        assert_eq!(parse_thread_stack_size(Some("")), DEFAULT_STACK_SIZE);
        assert_eq!(parse_thread_stack_size(Some("invalid")), DEFAULT_STACK_SIZE);
    }

    #[test]
    fn thread_stack_size_enforces_bounds() {
        // Less than 2MB falls back to default
        assert_eq!(parse_thread_stack_size(Some("1048576")), DEFAULT_STACK_SIZE);
        // Exact lower and upper inclusive bounds are accepted
        assert_eq!(parse_thread_stack_size(Some("2097152")), MIN_STACK_SIZE);
        assert_eq!(parse_thread_stack_size(Some("67108864")), MAX_STACK_SIZE);
        // Between 2MB and 64MB is accepted
        assert_eq!(parse_thread_stack_size(Some("4194304")), 4 * 1024 * 1024);
        assert_eq!(
            parse_thread_stack_size(Some("  16777216  ")),
            16 * 1024 * 1024
        );
        // Exceeding 64MB ceiling falls back to default
        assert_eq!(
            parse_thread_stack_size(Some("134217728")),
            DEFAULT_STACK_SIZE
        );
    }

    #[test]
    fn log_format_parsing_normalizes_input() {
        assert!(matches!(parse_log_format(Some("json")), LogFormat::Json));
        assert!(matches!(
            parse_log_format(Some("  JSON  ")),
            LogFormat::Json
        ));
        assert!(matches!(
            parse_log_format(Some("pretty")),
            LogFormat::Pretty
        ));
        assert!(matches!(parse_log_format(None), LogFormat::Pretty));
        assert!(matches!(parse_log_format(Some("other")), LogFormat::Pretty));
    }

    #[test]
    fn metrics_enabled_parsing_normalizes_falsy_values() {
        assert!(!parse_metrics_enabled(Some("0")));
        assert!(!parse_metrics_enabled(Some("false")));
        assert!(!parse_metrics_enabled(Some("FALSE")));
        assert!(!parse_metrics_enabled(Some("no")));
        assert!(!parse_metrics_enabled(Some("off")));

        assert!(parse_metrics_enabled(Some("1")));
        assert!(parse_metrics_enabled(Some("true")));
        assert!(parse_metrics_enabled(None));
    }

    #[test]
    fn service_name_precedence_and_trimming() {
        assert_eq!(
            resolve_service_name(
                Some("  otel-svc  ".to_string()),
                Some("rustok-svc".to_string())
            ),
            "otel-svc"
        );
        assert_eq!(
            resolve_service_name(None, Some("  rustok-svc  ".to_string())),
            "rustok-svc"
        );
        assert_eq!(
            resolve_service_name(Some("   ".to_string()), None),
            "rustok-server"
        );
        assert_eq!(
            resolve_service_name(
                Some("   ".to_string()),
                Some("  valid-fallback  ".to_string())
            ),
            "valid-fallback"
        );
        assert_eq!(
            resolve_service_name(Some("   ".to_string()), Some("   ".to_string())),
            "rustok-server"
        );
        assert_eq!(resolve_service_name(None, None), "rustok-server");
    }

    #[test]
    fn otel_enabled_parsing_normalizes_truthy_values() {
        assert!(parse_otel_enabled(Some("true")));
        assert!(parse_otel_enabled(Some("  TRUE  ")));
        assert!(parse_otel_enabled(Some("1")));
        assert!(parse_otel_enabled(Some("yes")));
        assert!(parse_otel_enabled(Some("on")));

        assert!(!parse_otel_enabled(None));
        assert!(!parse_otel_enabled(Some("")));
        assert!(!parse_otel_enabled(Some("false")));
        assert!(!parse_otel_enabled(Some("0")));
        assert!(!parse_otel_enabled(Some("no")));
    }

    #[test]
    fn resolve_otel_config_propagates_enabled_and_resolved_service_name() {
        assert!(
            resolve_otel_config(None, "custom-svc", || {
                panic!("base builder must not run when OTEL is disabled");
            })
            .is_none()
        );

        let resolved = resolve_otel_config(Some("yes"), "custom-svc", || {
            rustok_telemetry::otel::OtelConfig {
                service_name: "stale-default".to_string(),
                enabled: false,
                ..Default::default()
            }
        })
        .expect("OTEL should be enabled for 'yes'");

        assert!(resolved.enabled);
        assert_eq!(resolved.service_name, "custom-svc");
    }
}
