use std::process::{Command, Output};

fn install(args: &[&str], database_variable: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustok-cli"))
        .arg("install")
        .args(args)
        .env_remove("RUSTOK_DATABASE_URL")
        .env_remove("DATABASE_URL")
        .env_remove("RUSTOK_SETTINGS_JSON")
        .env_remove("RUSTOK_INSTANCE_ROOT")
        .env_remove("RUSTOK_INSTALL_UPDATE_ACTIVATION_CONFIG")
        .env(database_variable, "invalid-ambient-dsn")
        .output()
        .expect("run stock CLI")
}

#[test]
fn installer_bootstrap_does_not_open_the_ambient_runtime() {
    for variable in ["RUSTOK_DATABASE_URL", "DATABASE_URL"] {
        for args in [
            &["plan"][..],
            &["preflight"],
            &["apply", "--dry-run"],
            &["apply"],
        ] {
            let output = install(args, variable);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(2), "{args:?}: {stderr}");
            // Stock apply may refuse the unavailable rollout before it parses the plan.
            assert!(
                stderr.contains("install command requires --database_url")
                    || (args == ["apply"]
                        && stderr.contains("distribution_deployment_unavailable")),
                "{args:?}: {stderr}"
            );
            assert!(!stderr.contains("initialize CLI runtime"), "{stderr}");
        }

        let output = install(&["status"], variable);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains("Failed to initialize CLI runtime"),
            "{stderr}"
        );
    }
}

#[test]
fn activation_requires_its_own_configuration_before_opening_any_database() {
    let root = std::env::current_dir().expect("absolute test root");
    let root = root.to_str().expect("test root is UTF-8");
    for variable in ["RUSTOK_DATABASE_URL", "DATABASE_URL"] {
        for name in ["update-activate-plan", "update-activate"] {
            let output = install(
                &[
                    name,
                    "--root",
                    root,
                    "--database-secret-ref",
                    "env:ACTIVATION_FIXTURE_DB",
                ],
                variable,
            );
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(2), "{name}: {stderr}");
            assert!(
                stderr.contains(
                    "no independently provisioned RUSTOK_INSTALL_UPDATE_ACTIVATION_CONFIG"
                ),
                "{name}: {stderr}"
            );
            assert!(!stderr.contains("initialize CLI runtime"), "{stderr}");
        }
    }
}
