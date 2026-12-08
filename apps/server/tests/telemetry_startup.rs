use std::process::Command;

#[test]
fn otlp_initializes_before_host_configuration_is_read() {
    // An empty configuration directory fails before DB startup and avoids
    // starting listeners or depending on any state from the test environment.
    let config_dir = tempfile::tempdir().expect("create isolated configuration directory");
    let output = Command::new(env!("CARGO_BIN_EXE_rustok-server"))
        .env_clear()
        .env("RUSTOK_CONFIG_DIR", config_dir.path())
        .env("RUSTOK_LOG_FORMAT", "json")
        .env("RUST_LOG", "info")
        .env("OTEL_ENABLED", "true")
        .env("OTEL_SAMPLING_RATE", "0")
        .output()
        .expect("run server binary");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stdout.contains("Telemetry initialized with OpenTelemetry support"),
        "OTLP did not initialize before startup: {stdout}\n{stderr}"
    );
    assert!(
        stderr.contains("failed to read configuration file"),
        "expected the host configuration error: {stderr}"
    );
}
