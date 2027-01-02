use super::registration::TempWorkspace;
use crate::manifest_io::workspace_root;
use crate::migrations::{copied_source_digest, copy_working_source};
use anyhow::{Context, Result, ensure};
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

mod fba_public_collection_api;
mod fba_public_mounted_api;
mod fixtures;
mod local_package_registry;
mod mounted_api;
mod native_control_plane_api;
mod port_api;
mod public_mounted_api;
mod remote_package_api;
mod remote_package_consumer;
mod remote_port_api;
mod remote_release_api;
mod selected_fba_admin_api;
mod selected_fba_broker_api;
mod selected_fba_public_projection_api;
mod selected_next_admin_api;
mod selected_next_storefront_api;
mod selected_public_projection_api;
mod selected_standalone_form_api;

pub(crate) const USAGE: &str = "cargo xtask module verify-scaffold [--offline] [--generated-api-tests-only | --generated-api-postgres-parity-only | --generated-fba-api-tests-only | --generated-mounted-api-tests-only | --generated-public-mounted-api-tests-only | --generated-fba-public-mounted-api-tests-only | --generated-fba-public-collection-api-tests-only | --generated-port-api-tests-only | --generated-remote-port-api-tests-only | --generated-remote-tls-api-tests-only | --generated-remote-release-api-tests-only | --generated-remote-package-api-tests-only | --generated-native-control-plane-api-tests-only | --generated-native-server-publication-tests-only | --generated-selected-public-projection-api-tests-only | --generated-selected-fba-public-projection-api-tests-only | --generated-selected-fba-public-tls-projection-api-tests-only | --generated-selected-fba-broker-api-tests-only | --generated-selected-fba-admin-api-tests-only | --generated-selected-fba-tls-api-tests-only | --generated-selected-standalone-form-api-tests-only | --generated-selected-next-admin-api-tests-only | --generated-selected-next-storefront-api-tests-only | --record-ports-only | --flex-donor-only | --public-index-only | --public-search-only | --public-cache-only | --public-events-only | --standalone-outbox-only | --standalone-projections-only | --composition-only | --admin-clients-only | --storefront-browser-only] [--postgres (generated API tests only)] [--dry-run (generated API tests only)] [--compile-only (selected FBA broker profile only)]";

const GENERATED_FBA_API_OWNER: &str = "rustok-scaffold-matrix-fba-api";
const GENERATED_FBA_API_TEST: &str = "generated_fba_admin_graphql_receipts";
const FBA_AUTHORING_FAILURE: &str =
    "generated FBA independent authoring must not require Channel locale admission";
const FBA_AUTHORING_MARKER: &str = "let permission = operation.permission()?;";
const GENERATED_FBA_POSTGRES_TEST: &str = "postgres_generated_fba_admin_graphql_receipts";
const GENERATED_FBA_API_FIXTURE: &[&str] = &[
    "scaffold_matrix_fba_api",
    "--with-db",
    "--entity",
    "product",
    "--fba-resource",
    "Posts",
    "--admin-resource",
    "Posts",
    "--ui",
    "admin",
];
const DRAFT_CHECK: &[&str] = &[
    "module",
    "test",
    "scaffold_matrix_localized",
    "--operation",
    "draft",
    "--json",
];
const GENERATED_POSTGRES_PARITY_TEST: &str = "graphql::rest::postgres_draft_parity";
const POSTGRES_PARITY_FLAGS: &[&str] = &["--profile", "database", "--parity"];
const GRAPHQL_ONLY_FIXTURE: &[&str] = &[
    "scaffold_matrix_graphql_only",
    "--with-db",
    "--entity",
    "product",
    "--admin-resource",
    "Posts",
    "--no-ui",
];
const IDENTITY_API_FIXTURE: &[&str] = &["scaffold_matrix_identity_api", "--no-ui"];
const GRAPHQL_ONLY_CHECK: &[&str] = &[
    "module",
    "test",
    "scaffold_matrix_graphql_only",
    "--operation",
    "draft",
    "--json",
];
const GENERATED_DRAFT_CASES: [(&str, &str); 5] = [
    ("graphql", GENERATED_API_TEST),
    ("graphql-to-rest", "graphql::rest::graphql_to_rest"),
    ("parity", "graphql::rest::draft_parity"),
    ("rest", "graphql::rest::rest_contract"),
    ("rest-to-graphql", "graphql::rest::rest_to_graphql"),
];
const GENERATED_API_OWNER: &str = "rustok-scaffold-matrix-localized";
const GENERATED_API_TEST: &str =
    "graphql::admin_graphql_uses_the_tenant_settings_and_owner_commands";
const GENERATED_PUBLIC_TEST: &str =
    "graphql::public_graphql_requires_active_channel_and_effective_policy";
const GENERATED_POSTGRES_ADMIN_TEST: &str = "graphql::postgres_admin_graphql_contract";
const GENERATED_POSTGRES_PUBLIC_TEST: &str = "graphql::postgres_public_graphql_contract";
const GENERATED_POSTGRES_URL: &str = "RUSTOK_SCAFFOLD_TEST_POSTGRES_URL";
const GENERATED_API_FIXTURE: &[&str] = &[
    "scaffold_matrix_localized",
    "--with-db",
    "--entity",
    "product",
    "--admin-resource",
    "Posts",
    "--with-rest",
    "--no-ui",
];
const HANDWRITTEN_OWNER_CASE: &str = "graphql::rest::handwritten_owner_case_not_in_parity";

fn owner_rerun_commands() -> Vec<Vec<&'static str>> {
    [&["scaffold"][..], &["module", "new"]]
        .into_iter()
        .flat_map(|alias| {
            [&["--dry-run"][..], &[][..]]
                .into_iter()
                .map(move |mode| [alias, GENERATED_API_FIXTURE, mode].concat())
        })
        .collect()
}

fn owner_unreviewed_commands() -> Vec<Vec<&'static str>> {
    [&["--dry-run"][..], &[][..]]
        .into_iter()
        .map(|mode| [DRAFT_CHECK, &["--case", HANDWRITTEN_OWNER_CASE], mode].concat())
        .collect()
}

fn api_tree_args(owner: &'static str, features: &'static str) -> [&'static str; 11] {
    [
        "-p",
        owner,
        "--no-default-features",
        "--features",
        features,
        "--edges",
        "normal,build,dev",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ]
}

fn api_test_args(
    owner: &'static str,
    features: &'static str,
    target: &'static str,
    case: &'static str,
    postgres: bool,
) -> Vec<&'static str> {
    let mut args = vec![
        "--locked",
        "-p",
        owner,
        "--no-default-features",
        "--features",
        features,
        "--test",
        target,
        case,
        "--",
        "--exact",
    ];
    if postgres {
        args.push("--ignored");
    }
    args
}

fn generated_api_test_args(case: &'static str, postgres: bool) -> Vec<&'static str> {
    api_test_args(
        GENERATED_API_OWNER,
        "graphql,rest",
        "record",
        case,
        postgres,
    )
}

const FBA_API_PORTS: &str = "rustok-scaffold-matrix-fba-api-ports";
const FBA_API_FEATURE_ARGS: &[&str] = &[
    "-p",
    GENERATED_FBA_API_OWNER,
    "--no-default-features",
    "--features",
    "graphql",
    "--edges",
    "features",
    "--prefix",
    "none",
];

fn fba_remote_features_absent(graph: &str) -> bool {
    // The platform telemetry dependency itself uses tonic. Check the generated
    // owner's actual service/client feature selection rather than forbidding
    // a transport library that is also used outside the owner binding.
    let forbidden = [
        format!("{GENERATED_FBA_API_OWNER} feature \"service\""),
        format!("{GENERATED_FBA_API_OWNER} feature \"grpc-client\""),
        format!("{FBA_API_PORTS} feature \"grpc-client\""),
        format!("{FBA_API_PORTS} feature \"grpc-server\""),
    ];
    !graph.lines().any(|line| {
        forbidden
            .iter()
            .any(|feature| line.trim_start().starts_with(feature))
    })
}

fn fba_api_test_args(case: &'static str, postgres: bool) -> Vec<&'static str> {
    api_test_args(
        GENERATED_FBA_API_OWNER,
        "graphql",
        "fba_graphql",
        case,
        postgres,
    )
}

fn preview_cargo(offline: bool, command: &str, args: &[&str]) -> Vec<String> {
    let mut argv = vec!["cargo".to_owned(), command.to_owned()];
    if offline {
        argv.push("--offline".to_owned());
    }
    argv.extend(args.iter().map(|arg| (*arg).to_owned()));
    argv
}

fn generated_fba_api_preview(offline: bool, postgres: bool) -> serde_json::Value {
    let cargo = |command: &str, args: &[&str]| preview_cargo(offline, command, args);
    let positive = cargo("test", &fba_api_test_args(GENERATED_FBA_API_TEST, false));
    serde_json::json!({
        "profile": "generated-fba-api-tests-only",
        "owner_package": GENERATED_FBA_API_OWNER,
        "integration_target": "fba_graphql",
        "fixture": GENERATED_FBA_API_FIXTURE,
        "database": if postgres { "disposable in-memory SQLite and exclusively created PostgreSQL database" } else { "disposable in-memory SQLite" },
        "providers": ["owner migrations", "actual registered embedded RecordAdminPort", "fixture AdminDelegationAuthority", "fixture static module settings", "durable owner receipts and transactional Outbox"],
        "actor_fixture": "explicit tenant and actor; two independent tenants",
        "owner_authoring": "explicit independent translation locale; fixture Channel display policy does not grant or restrict owner inventory writes",
        "external_services": if postgres {
            vec![format!("explicit disposable PostgreSQL with CREATE DATABASE via {GENERATED_POSTGRES_URL}")]
        } else { Vec::new() },
        "dependency_graph": cargo("tree", &api_tree_args(GENERATED_FBA_API_OWNER, "graphql")),
        "feature_graph": cargo("tree", FBA_API_FEATURE_ARGS),
        "positive": positive,
        "postgres_positive": if postgres {
            vec![cargo("test", &fba_api_test_args(GENERATED_FBA_POSTGRES_TEST, true))]
        } else { Vec::new() },
        "negative": {
            "mutation": "replace generated GraphQL response title mapping in disposable source",
            "command": positive,
            "expected_failure": "generated FBA create response title"
        },
        "authoring_negative": {
            "mutation": "incorrectly bind independent owner write locale to Channel display locale",
            "command": positive,
            "expected_failure": FBA_AUTHORING_FAILURE
        }
    })
}

fn verify_draft_report(
    preview: &serde_json::Value,
    run: &serde_json::Value,
    expected: &[(&str, &str)],
) -> Result<()> {
    let expected_selection = serde_json::to_value(expected)?;
    let results = run["results"]
        .as_array()
        .context("Missing operation results")?;
    ensure!(
        preview["plan"] == run["plan"]
            && preview["fixture"] == run["fixture"]
            && preview["selection_sha256"] == run["selection_sha256"]
            && run["selection_sha256"]
                .as_str()
                .is_some_and(|value| value.len() == 64)
            && run["plan"]["cargo_graphs"]
                .as_array()
                .is_some_and(|graphs| graphs.len() == expected.len())
            && preview["selected"] == expected_selection
            && run["selected"] == expected_selection
            && preview["owner_revision_sha256"] == run["owner_revision_sha256"]
            && run["owner_revision_sha256"]
                .as_str()
                .is_some_and(|value| value.len() == 64)
            && run["totals"]
                == serde_json::json!({
                    "selected": expected.len(), "passed": expected.len(),
                    "failed": 0, "missing": 0, "unverified": 0
                })
            && results.len() == expected.len()
            && results
                .iter()
                .zip(expected)
                .all(|(result, (kind, case))| result["check"] == *kind
                    && result["case"] == *case
                    && result["status"] == "passed"
                    && (preview["directional_expectations"][*case].is_null()
                        || result["directional_status"] == "complete")),
        "Generated draft selection drift: {run}"
    );
    Ok(())
}

fn generated_postgres_parity_preview(offline: bool) -> serde_json::Value {
    let command = [DRAFT_CHECK, POSTGRES_PARITY_FLAGS].concat();
    serde_json::json!({
        "profile": "generated-api-postgres-parity-only",
        "operation": "draft",
        "reviewed_selection": "resolved graph and fixture digest pinned via --expect-selection; stale selection refused",
        "case": GENERATED_POSTGRES_PARITY_TEST,
        "fixture": GENERATED_API_FIXTURE,
        "dependency_graph": preview_cargo(offline, "tree", &api_tree_args(GENERATED_API_OWNER, "graphql,rest")),
        "positive": command,
        "negative": { "command": command, "expected_failure": "response field mismatch" },
        "restored": command,
        "external_services": [crate::validation_runner::DISPOSABLE_POSTGRES_URL_ENV],
        "database": "four exclusively created PostgreSQL databases",
        "omissions": ["SQLite suite", "UI hosts", "other PostgreSQL operations"]
    })
}

fn generated_api_preview(offline: bool, postgres: bool) -> serde_json::Value {
    let cargo = |command: &str, args: &[&str]| preview_cargo(offline, command, args);
    let postgres_commands = if postgres {
        [
            GENERATED_POSTGRES_ADMIN_TEST,
            GENERATED_POSTGRES_PUBLIC_TEST,
        ]
        .into_iter()
        .map(|case| cargo("test", &generated_api_test_args(case, true)))
        .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let parity_command = [DRAFT_CHECK, &["--parity"]].concat();
    let direction_command = [DRAFT_CHECK, &["--cross-transport", "rest-to-graphql"]].concat();
    let refused = [
        &["--contract", "rest", "--dry-run"][..],
        &["--parity", "--dry-run"],
        &["--cross-transport", "rest-to-graphql", "--dry-run"],
        &["--cross-transport", "graphql-to-rest", "--dry-run"],
    ]
    .map(|flags| [GRAPHQL_ONLY_CHECK, flags].concat());
    serde_json::json!({
        "profile": "generated-api-tests-only",
        "owner_package": GENERATED_API_OWNER,
        "integration_target": "record",
        "case": GENERATED_API_TEST,
        "fixture": GENERATED_API_FIXTURE,
        "operation": DRAFT_CHECK,
        "operation_cases": GENERATED_DRAFT_CASES,
        "reviewed_selection": "resolved graph and fixture digest pinned via --expect-selection; stale selection refused",
        "comparison_negative": { "command": parity_command,
            "expected_failure": "response field mismatch" },
        "comparison_restored": parity_command,
        "directional_report_controls": {
            "comparison_only_mismatch": {"command": parity_command, "wire_contracts": "passed", "comparison": "failed"},
            "missing_or_duplicate": {"command": direction_command, "result": "unverified"},
            "restored_direction": direction_command
        },
        "owner_edit_controls": {
            "fixture": GENERATED_API_FIXTURE,
            "reruns_refused": owner_rerun_commands(),
            "unreviewed_refused": owner_unreviewed_commands(),
            "edited_reviewed_case": parity_command
        },
        "omission_controls": {
            "identity_fixture": IDENTITY_API_FIXTURE,
            "graphql_only_fixture": GRAPHQL_ONLY_FIXTURE,
            "graphql_only_positive": GRAPHQL_ONLY_CHECK,
            "graphql_only_refused": refused
        },
        "database": if postgres {
            "disposable in-memory SQLite and two exclusively created PostgreSQL databases"
        } else {
            "disposable in-memory SQLite"
        },
        "providers": ["owner migrations", "native module settings", "transactional Outbox writer",
            "fixture active Channel selection", "fixture effective module policy"],
        "actor_fixture": "explicit tenant and actor; two independent tenants",
        "owner_authoring": "explicit independent translation locale; fixture Channel display policy does not grant or restrict owner inventory writes",
        "external_services": if postgres {
            vec![format!("explicit disposable PostgreSQL with CREATE DATABASE via {GENERATED_POSTGRES_URL}")]
        } else {
            Vec::new()
        },
        "dependency_graph": cargo("tree", &api_tree_args(GENERATED_API_OWNER, "graphql,rest")),
        "positive": cargo("test", &generated_api_test_args(GENERATED_API_TEST, false)),
        "public_positive": cargo("test", &generated_api_test_args(GENERATED_PUBLIC_TEST, false)),
        "postgres_positive": postgres_commands,
        "negative": {
            "mutation": "replace generated GraphQL response title mapping in disposable source",
            "command": cargo("test", &generated_api_test_args(GENERATED_API_TEST, false)),
            "expected_failure": "generated create response title"
        }
    })
}

const MODES: [(&str, &str, &[&str]); 4] = [
    ("headless", "Headless", &["--no-ui"]),
    ("admin", "Admin", &["--ui", "admin"]),
    ("storefront", "Storefront", &["--ui", "storefront"]),
    ("dual", "Dual", &["--ui", "dual"]),
];

pub(crate) fn command(args: &[String]) -> Result<()> {
    if args == ["--help"] {
        println!("{USAGE}");
        return Ok(());
    }
    let mut offline = false;
    let mut dry_run = false;
    let mut generated_postgres = false;
    let mut compile_only = false;
    let mut profile = None;
    for arg in args {
        match arg.as_str() {
            "--offline" if !offline => offline = true,
            "--dry-run" if !dry_run => dry_run = true,
            "--postgres" if !generated_postgres => generated_postgres = true,
            "--compile-only" if !compile_only => compile_only = true,
            "--generated-api-tests-only"
            | "--generated-api-postgres-parity-only"
            | "--generated-fba-api-tests-only"
            | "--generated-mounted-api-tests-only"
            | "--generated-public-mounted-api-tests-only"
            | "--generated-fba-public-mounted-api-tests-only"
            | "--generated-fba-public-collection-api-tests-only"
            | "--generated-port-api-tests-only"
            | "--generated-remote-port-api-tests-only"
            | "--generated-remote-tls-api-tests-only"
            | "--generated-remote-release-api-tests-only"
            | "--generated-remote-package-api-tests-only"
            | "--generated-native-control-plane-api-tests-only"
            | "--generated-native-server-publication-tests-only"
            | "--generated-selected-public-projection-api-tests-only"
            | "--generated-selected-fba-public-projection-api-tests-only"
            | "--generated-selected-fba-public-tls-projection-api-tests-only"
            | "--generated-selected-fba-broker-api-tests-only"
            | "--generated-selected-fba-admin-api-tests-only"
            | "--generated-selected-fba-tls-api-tests-only"
            | "--generated-selected-standalone-form-api-tests-only"
            | "--generated-selected-next-admin-api-tests-only"
            | "--generated-selected-next-storefront-api-tests-only"
            | "--record-ports-only"
            | "--flex-donor-only"
            | "--public-index-only"
            | "--public-search-only"
            | "--public-cache-only"
            | "--public-events-only"
            | "--standalone-outbox-only"
            | "--standalone-projections-only"
            | "--composition-only"
            | "--admin-clients-only"
            | "--storefront-browser-only"
                if profile.is_none() =>
            {
                profile = Some(arg.as_str());
            }
            _ => anyhow::bail!("Usage: {USAGE}"),
        }
    }
    let generated_api = matches!(
        profile,
        Some("--generated-api-tests-only" | "--generated-fba-api-tests-only")
    );
    let postgres_parity = profile == Some("--generated-api-postgres-parity-only");
    ensure!(
        !postgres_parity || generated_postgres || dry_run,
        "Generated PostgreSQL parity requires explicit --postgres"
    );
    let mounted_api = profile == Some("--generated-mounted-api-tests-only");
    let port_api = profile == Some("--generated-port-api-tests-only");
    let public_mounted_api = profile == Some("--generated-public-mounted-api-tests-only");
    let remote_tls_api = profile == Some("--generated-remote-tls-api-tests-only");
    let remote_release_api = profile == Some("--generated-remote-release-api-tests-only");
    let native_server_publication =
        profile == Some("--generated-native-server-publication-tests-only");
    let native_control_plane_api = profile
        == Some("--generated-native-control-plane-api-tests-only")
        || native_server_publication;
    let remote_package_api = profile == Some("--generated-remote-package-api-tests-only");
    ensure!(
        !remote_package_api || !offline || dry_run,
        "Package fixture needs Cargo registry resolution; --offline is not supported for a fresh index"
    );
    let remote_port_api =
        profile == Some("--generated-remote-port-api-tests-only") || remote_tls_api;
    let fba_public_mounted_api = profile == Some("--generated-fba-public-mounted-api-tests-only");
    let fba_public_collection_api =
        profile == Some("--generated-fba-public-collection-api-tests-only");
    let selected_projection_api =
        profile == Some("--generated-selected-public-projection-api-tests-only");
    let selected_fba_broker_api = profile == Some("--generated-selected-fba-broker-api-tests-only");
    ensure!(
        !compile_only || selected_fba_broker_api,
        "--compile-only is limited to the selected FBA broker profile"
    );
    ensure!(
        !compile_only || !generated_postgres,
        "--compile-only and --postgres select separate broker verification modes"
    );
    let selected_fba_broker_runtime = selected_fba_broker_api && !compile_only;
    let selected_fba_projection_tls =
        profile == Some("--generated-selected-fba-public-tls-projection-api-tests-only");
    let selected_fba_projection_api = profile
        == Some("--generated-selected-fba-public-projection-api-tests-only")
        || selected_fba_projection_tls;
    let selected_fba_tls_api = profile == Some("--generated-selected-fba-tls-api-tests-only");
    let selected_fba_admin_api =
        profile == Some("--generated-selected-fba-admin-api-tests-only") || selected_fba_tls_api;
    let selected_standalone_form_api =
        profile == Some("--generated-selected-standalone-form-api-tests-only");
    let selected_next_admin_api = profile == Some("--generated-selected-next-admin-api-tests-only");
    let selected_next_storefront_api =
        profile == Some("--generated-selected-next-storefront-api-tests-only");
    let explicit_api = generated_api
        || postgres_parity
        || mounted_api
        || public_mounted_api
        || port_api
        || remote_port_api
        || remote_release_api
        || remote_package_api
        || native_control_plane_api
        || fba_public_mounted_api
        || fba_public_collection_api
        || selected_projection_api
        || selected_fba_projection_api
        || selected_fba_broker_api
        || selected_fba_admin_api
        || selected_standalone_form_api
        || selected_next_admin_api
        || selected_next_storefront_api;
    ensure!(
        !(remote_port_api || remote_release_api || remote_package_api || native_control_plane_api)
            || generated_postgres
            || dry_run,
        "Remote RecordPort requires explicit --postgres and a disposable PostgreSQL fixture"
    );
    ensure!(
        !(selected_projection_api
            || selected_fba_projection_api
            || selected_fba_broker_runtime
            || selected_fba_admin_api
            || selected_standalone_form_api
            || selected_next_admin_api
            || selected_next_storefront_api)
            || generated_postgres
            || dry_run,
        "Selected remote or public projection API requires explicit --postgres and a disposable PostgreSQL fixture"
    );
    ensure!(
        (!generated_postgres && !dry_run) || explicit_api,
        "Usage: {USAGE}"
    );
    let preview = || {
        if postgres_parity {
            generated_postgres_parity_preview(offline)
        } else if mounted_api {
            mounted_api::preview(offline, generated_postgres)
        } else if selected_next_storefront_api {
            selected_next_storefront_api::preview(offline, generated_postgres)
        } else if selected_next_admin_api {
            selected_next_admin_api::preview(offline, generated_postgres)
        } else if selected_standalone_form_api {
            selected_standalone_form_api::preview(offline, generated_postgres)
        } else if selected_fba_admin_api {
            selected_fba_admin_api::preview(offline, generated_postgres, selected_fba_tls_api)
        } else if selected_fba_broker_api {
            selected_fba_broker_api::preview(offline, generated_postgres, compile_only)
        } else if selected_fba_projection_api {
            selected_fba_public_projection_api::preview(
                offline,
                generated_postgres,
                selected_fba_projection_tls,
            )
        } else if selected_projection_api {
            selected_public_projection_api::preview(offline, generated_postgres)
        } else if fba_public_collection_api {
            fba_public_collection_api::preview(offline, generated_postgres)
        } else if fba_public_mounted_api {
            fba_public_mounted_api::preview(offline, generated_postgres)
        } else if public_mounted_api {
            public_mounted_api::preview(offline, generated_postgres)
        } else if native_control_plane_api {
            native_control_plane_api::preview(
                offline,
                generated_postgres,
                native_server_publication,
            )
        } else if remote_package_api {
            remote_package_api::preview(offline, generated_postgres)
        } else if remote_release_api {
            remote_release_api::preview(offline, generated_postgres)
        } else if remote_port_api {
            remote_port_api::preview(offline, generated_postgres, remote_tls_api)
        } else if port_api {
            port_api::preview(offline, generated_postgres)
        } else if profile == Some("--generated-fba-api-tests-only") {
            generated_fba_api_preview(offline, generated_postgres)
        } else {
            generated_api_preview(offline, generated_postgres)
        }
    };
    if dry_run {
        println!("{}", serde_json::to_string_pretty(&preview())?);
        return Ok(());
    }
    if postgres_parity {
        crate::validation_runner::disposable_postgres_url()?;
    } else if generated_postgres {
        ensure!(
            std::env::var(GENERATED_POSTGRES_URL).is_ok_and(|url| {
                url.starts_with("postgres://") || url.starts_with("postgresql://")
            }),
            "--postgres requires an explicitly disposable {GENERATED_POSTGRES_URL} with CREATE DATABASE"
        );
    }
    if remote_tls_api
        || remote_release_api
        || remote_package_api
        || selected_fba_tls_api
        || selected_fba_projection_tls
        || selected_fba_broker_runtime
    {
        ensure!(
            Command::new("openssl")
                .arg("version")
                .output()
                .is_ok_and(|output| output.status.success()),
            "Remote TLS RecordPort requires an installed OpenSSL executable"
        );
    }
    if selected_fba_broker_runtime {
        selected_fba_broker_api::validate_broker_environment()?;
    }
    if explicit_api {
        println!("{}", serde_json::to_string_pretty(&preview())?);
    }
    ensure!(
        !matches!(
            profile,
            Some("--public-index-only" | "--public-search-only" | "--public-events-only")
        ) || std::env::var("RUSTOK_SCAFFOLD_TEST_POSTGRES_URL")
            .is_ok_and(|value| !value.is_empty()),
        "Public Index/Search/Events profiles require a disposable RUSTOK_SCAFFOLD_TEST_POSTGRES_URL with CREATE DATABASE"
    );
    ensure!(
        profile != Some("--public-events-only")
            || std::env::var("RUSTOK_SCAFFOLD_TEST_IGGY_ADDRESS")
                .is_ok_and(|value| !value.is_empty()),
        "Public Events requires an isolated RUSTOK_SCAFFOLD_TEST_IGGY_ADDRESS"
    );
    let record_postgres = profile == Some("--record-ports-only")
        && (std::env::var_os("RUSTOK_SCAFFOLD_FBA_EMBEDDED_POSTGRES_URL").is_some()
            || std::env::var_os("RUSTOK_SCAFFOLD_FBA_REMOTE_POSTGRES_URL").is_some());
    if record_postgres
        || matches!(
            profile,
            Some("--standalone-outbox-only" | "--standalone-projections-only")
        )
    {
        validate_record_postgres_urls()?;
    }
    let root = workspace_root();
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || root.join("target/scaffold-matrix"),
        |path| root.join(path),
    );
    fs::create_dir_all(&target)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(target.join("matrix.lock"))?;
    lock.try_lock()
        .context("Cannot lock the scaffold matrix build directory")?;
    let scratch = TempWorkspace::new()?;
    let source = scratch.root.join("ws");
    fs::create_dir(&source)?;
    let digest = copy_working_source(&root, &source)?;
    println!("Scaffold matrix source snapshot SHA-256 {digest}");

    let matrix = Matrix {
        source,
        target,
        // xtask embeds CARGO_MANIFEST_DIR. Reusing the shared artifact
        // directory here can execute a binary pointing at an earlier
        // disposable checkout (or overwrite the caller's root binary).
        cli_target: scratch.root.join("cli-target"),
        cargo: std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()),
        offline,
    };
    println!("Building the scaffold CLI from the source snapshot");
    let cli = matrix
        .cli_build_process()
        .status()
        .context("Cannot build the disposable scaffold CLI")?;
    ensure!(
        cli.success(),
        "Disposable scaffold CLI build exited with {cli}"
    );
    if postgres_parity {
        matrix.generated_postgres_parity()?;
        println!(
            "Generated draft PostgreSQL parity and both cross-transport directions passed; negative control rejected and restored."
        );
    } else if profile == Some("--generated-api-tests-only") {
        matrix.generated_api_tests(generated_postgres)?;
        if generated_postgres {
            println!(
                "Generated REST and GraphQL draft checks passed on SQLite. PostgreSQL GraphQL checks passed. SQLite response regression rejected."
            );
        } else {
            println!(
                "Generated REST, GraphQL, parity and bidirectional draft checks passed (SQLite); response regression rejected. PostgreSQL not selected."
            );
        }
    } else if profile == Some("--generated-fba-api-tests-only") {
        matrix.generated_fba_api_tests(generated_postgres)?;
        println!(
            "Generated FBA admin GraphQL receipt contract passed; disposable response regression rejected."
        );
    } else if mounted_api {
        matrix.generated_mounted_api_tests(generated_postgres)?;
    } else if selected_next_storefront_api {
        matrix.generated_selected_next_storefront_api_tests(&scratch.root)?;
    } else if selected_next_admin_api {
        matrix.generated_selected_next_admin_api_tests(&scratch.root)?;
    } else if selected_standalone_form_api {
        matrix.generated_selected_standalone_form_api_tests(&scratch.root)?;
    } else if selected_fba_admin_api {
        matrix.generated_selected_fba_admin_api_tests(&scratch.root, selected_fba_tls_api)?;
    } else if selected_fba_broker_api {
        matrix.generated_selected_fba_broker_api_tests(&scratch.root, compile_only)?;
    } else if selected_fba_projection_api {
        matrix.generated_selected_fba_public_projection_api_tests(
            &scratch.root,
            selected_fba_projection_tls,
        )?;
    } else if selected_projection_api {
        matrix.generated_selected_public_projection_api_tests(&scratch.root)?;
    } else if fba_public_collection_api {
        matrix.generated_fba_public_collection_api_tests(generated_postgres)?;
    } else if fba_public_mounted_api {
        matrix.generated_fba_public_mounted_api_tests(generated_postgres)?;
    } else if public_mounted_api {
        matrix.generated_public_mounted_api_tests(generated_postgres)?;
    } else if native_control_plane_api {
        matrix
            .generated_native_control_plane_api_tests(&scratch.root, native_server_publication)?;
    } else if remote_package_api {
        matrix.generated_remote_package_api_tests(&scratch.root)?;
    } else if remote_release_api {
        matrix.generated_remote_release_api_tests(&scratch.root)?;
    } else if remote_port_api {
        matrix.generated_remote_port_api_tests(&scratch.root, remote_tls_api)?;
    } else if port_api {
        matrix.generated_port_api_tests(&scratch.root, generated_postgres)?;
    } else if profile == Some("--record-ports-only") {
        matrix.record_ports(&scratch.root, record_postgres)?;
        if record_postgres {
            println!(
                "Scaffold record ports matrix passed (3/3 local profiles and separate-process PostgreSQL RPC)."
            );
        } else {
            println!(
                "Scaffold record ports matrix passed (3/3 local profiles). Separate-process PostgreSQL RPC was skipped."
            );
        }
    } else if profile == Some("--flex-donor-only") {
        matrix.flex_donor()?;
        println!(
            "Generated opt-in Flex donor native reference passed; PostgreSQL runs when its disposable URL is supplied."
        );
    } else if profile == Some("--public-index-only") {
        matrix.public_index()?;
        println!("Generated storefront Index browse contract passed (1/1 PostgreSQL profile).");
    } else if profile == Some("--public-search-only") {
        matrix.public_search()?;
        println!("Generated storefront ranked Search passed (1/1 PostgreSQL profile).");
    } else if profile == Some("--public-cache-only") {
        matrix.public_cache()?;
        println!("Generated storefront public Cache passed (2/2 profiles, on and off).");
    } else if profile == Some("--public-events-only") {
        matrix.public_events()?;
        println!("Generated publication passed (1/1 PostgreSQL Iggy profile).");
    } else if profile == Some("--standalone-outbox-only") {
        matrix.standalone_outbox(true)?;
        println!("Generated standalone Outbox passed on SQLite and two PostgreSQL databases.");
    } else if profile == Some("--standalone-projections-only") {
        matrix.standalone_projections()?;
        println!(
            "Generated standalone Outbox reached Index and Search on separate PostgreSQL databases."
        );
    } else if profile == Some("--admin-clients-only") {
        matrix.admin_clients()?;
        println!(
            "Generated admin client checks passed (Leptos SSR and Next browser with fixture API)."
        );
    } else if profile == Some("--storefront-browser-only") {
        matrix.storefront_browser()?;
        println!("Generated Next storefront browser passed with a Web-bound fixture API.");
    } else if profile == Some("--composition-only") {
        matrix.composition()?;
        println!("Generated owner composition passed (compiled in and omitted).");
    } else {
        matrix.run(&scratch.root)?;
        println!(
            "Scaffold matrix passed for all four modes, localized storage, record ports, admin and storefront packages, and the module-local CLI."
        );
    }
    Ok(())
}

fn validate_record_postgres_urls() -> Result<()> {
    let embedded = std::env::var("RUSTOK_SCAFFOLD_FBA_EMBEDDED_POSTGRES_URL")
        .context("Set RUSTOK_SCAFFOLD_FBA_EMBEDDED_POSTGRES_URL")?;
    let remote = std::env::var("RUSTOK_SCAFFOLD_FBA_REMOTE_POSTGRES_URL")
        .context("Set RUSTOK_SCAFFOLD_FBA_REMOTE_POSTGRES_URL")?;
    let is_postgres =
        |url: &str| url.starts_with("postgres://") || url.starts_with("postgresql://");
    ensure!(
        is_postgres(&embedded) && is_postgres(&remote) && embedded != remote,
        "Separate-process RecordPort verification requires two distinct empty PostgreSQL databases"
    );
    Ok(())
}

struct Matrix {
    source: PathBuf,
    target: PathBuf,
    cli_target: PathBuf,
    cargo: OsString,
    offline: bool,
}

impl Matrix {
    fn run(&self, scratch: &Path) -> Result<()> {
        let rejected = ["scaffold", "scaffold_matrix_with_db", "--with-db"];
        self.unchanged(
            &rejected,
            "--with-db requires an actual owner schema",
            false,
        )?;
        self.unchanged(
            &[
                "scaffold",
                "scaffold_matrix_unknown_permission",
                "--with-db",
                "--entity",
                "record",
                "--admin-resource",
                "UnknownScaffoldResource",
            ],
            "Unknown platform Resource variant",
            false,
        )?;

        for (mode, title, flags) in MODES {
            let slug = format!("scaffold_matrix_{mode}");
            let title = format!("Scaffold Matrix {title}");
            let mut args = vec![
                "scaffold",
                &slug,
                "--title",
                &title,
                "--description",
                "Generated fixture for native scaffold verification.",
                "--category",
                "collaboration",
                "--no-db",
            ];
            args.extend_from_slice(flags);
            if mode == "headless" {
                args.push("--dry-run");
                self.unchanged(&args, "[DRY-RUN] Preview includes source files", true)?;
                args.pop();
            }
            self.xtask(&args)?;
        }
        self.unchanged(
            &[
                "scaffold",
                "scaffold_matrix_connector",
                "--connector",
                "auth,tax",
                "--dry-run",
            ],
            "Unknown scaffold argument '--connector'",
            false,
        )?;

        let migrations_before =
            self.migration_inventory(&scratch.join("migrations-before.json"))?;
        self.xtask(&[
            "scaffold",
            "scaffold_matrix_localized",
            "--with-db",
            "--entity",
            // A generated owner can use the same entity name as a catalog
            // source. Search must use both owner and entity to admit facets.
            "product",
            "--admin-resource",
            "Posts",
            "--ui",
            "dual",
            "--with-public-cache",
        ])?;
        // Do this before the CLI and UI builds, so a missing native schema
        // fails independently of the slower checks.
        let migrations_after = self.migration_inventory(&scratch.join("migrations-after.json"))?;
        let (before, after) = (
            &migrations_before["migrations"],
            &migrations_after["migrations"],
        );
        let before = before
            .as_array()
            .context("Invalid baseline migration inventory")?;
        let after = after
            .as_array()
            .context("Invalid candidate migration inventory")?;
        ensure!(
            after.len() == before.len() + 1 && after.starts_with(before)
                && after.last().and_then(serde_json::Value::as_str)
                    .is_some_and(|name| name.ends_with("_create_scaffold_matrix_localized_records")),
            "The generated owner migration must append to the composed inventory"
        );
        let owner = serde_json::json!({"kind": "module", "slug": "scaffold_matrix_localized"});
        ensure!(
            migrations_after["entries"]
                .as_array()
                .is_some_and(|entries| entries.iter().any(|entry| {
                    Some(&entry["migration"]) == after.last() && entry["owner"] == owner
                })),
            "The composed migration must retain its generated module owner"
        );

        self.record_ports(scratch, false)?;
        self.standalone_outbox(false)?;
        self.attach_cli(scratch)?;
        self.unchanged(
            &["scaffold", "scaffold_matrix_headless", "--no-db", "--no-ui"],
            "already exists",
            false,
        )?;

        let owner_packages = [
            "rustok-scaffold-matrix-headless",
            "rustok-scaffold-matrix-admin",
            "rustok-scaffold-matrix-storefront",
            "rustok-scaffold-matrix-dual",
            "rustok-scaffold-matrix-localized",
            "rustok-scaffold-matrix-localized-cli",
        ];
        let ui_packages = [
            "rustok-scaffold-matrix-admin-admin",
            "rustok-scaffold-matrix-storefront-storefront",
            "rustok-scaffold-matrix-dual-admin",
            "rustok-scaffold-matrix-dual-storefront",
            "rustok-scaffold-matrix-localized-admin",
            "rustok-scaffold-matrix-localized-storefront",
            "rustok-scaffold-matrix-publication-service-storefront",
        ];
        let mut packages = Vec::new();
        for package in owner_packages.into_iter().chain(ui_packages) {
            packages.extend(["-p", package]);
        }
        packages.extend(["--features", "rustok-scaffold-matrix-localized/graphql"]);
        println!("Running default-profile tests for generated backend, UI and CLI packages");
        // Cargo adds the newly generated local packages to the copied lockfile.
        // Every feature-specific invocation then uses that exact resolution.
        self.cargo("test", &packages)?;
        if std::env::var_os("RUSTOK_SCAFFOLD_TEST_POSTGRES_URL").is_some() {
            println!("Running the generated PostgreSQL publication and Search contract");
            packages.extend([
                "--locked",
                "--test",
                "record",
                "lifecycle::postgres_localized_publication_reaches_search",
                "--",
                "--ignored",
                "--exact",
            ]);
            self.cargo("test", &packages)?;
        }

        for feature in ["csr", "hydrate", "ssr"] {
            let mut args = vec!["--locked", "--lib", "--features", feature];
            for package in ui_packages {
                args.extend(["-p", package]);
            }
            println!("Running generated UI tests with the {feature} profile");
            self.cargo("test", &args)?;
        }
        for feature in ["csr", "hydrate"] {
            println!(
                "Building the generated admin and storefront with the {feature} profile on WASM"
            );
            self.cargo(
                "build",
                &[
                    "--locked",
                    "-p",
                    "rustok-scaffold-matrix-localized-admin",
                    "-p",
                    "rustok-scaffold-matrix-localized-storefront",
                    "--features",
                    feature,
                    "--target",
                    "wasm32-unknown-unknown",
                ],
            )?;
        }
        self.flex_donor()?;
        self.check_distribution(false)?;
        Ok(())
    }

    fn flex_donor(&self) -> Result<()> {
        const PACKAGE: &str = "rustok-scaffold-matrix-flex-donor";
        let flags = [
            "scaffold_matrix_flex_donor",
            "--with-db",
            "--entity",
            "note",
            "--local-records",
            "--with-flex",
            "Posts",
        ];
        self.generate_with_matching_previews(&flags)?;
        self.cargo("test", &["-p", PACKAGE, "--lib", "--test", "record"])?;
        let manifest = self
            .source
            .join("crates/modules")
            .join(PACKAGE)
            .join("Cargo.toml");
        let cargo: toml::Value = toml::from_str(&fs::read_to_string(manifest)?)?;
        ensure!(
            cargo["dependencies"].get("flex-ports").is_some()
                && cargo["dependencies"].get("flex").is_none(),
            "Generated donor must consume Flex ports without its runtime"
        );
        self.cargo(
            "check",
            &[
                "--locked",
                "-p",
                "rustok-server",
                "--no-default-features",
                "--features",
                "mod-scaffold_matrix_flex_donor",
                "--lib",
            ],
        )?;
        if let Ok(url) = std::env::var("RUSTOK_SCAFFOLD_RECORD_POSTGRES_URL") {
            ensure!(
                url.starts_with("postgres://") || url.starts_with("postgresql://"),
                "Flex donor PostgreSQL verification requires an empty disposable database"
            );
            self.cargo(
                "test",
                &[
                    "--locked",
                    "-p",
                    PACKAGE,
                    "--test",
                    "record",
                    "generated_flex_owner_postgres",
                    "--",
                    "--ignored",
                    "--exact",
                ],
            )?;
        }
        Ok(())
    }

    fn record_ports(&self, scratch: &Path, postgres: bool) -> Result<()> {
        const PRIVATE: &str = "rustok-scaffold-matrix-local-records";
        const EMBEDDED: &str = "rustok-scaffold-matrix-embedded-records";
        const SERVICE: &str = "rustok-scaffold-matrix-fba";
        const PORTS: &str = "rustok-scaffold-matrix-embedded-records-ports";
        let flags = ["--with-db", "--entity", "record", "--local-records"];
        for (slug, options) in [
            ("scaffold_matrix_local_records", [].as_slice()),
            (
                "scaffold_matrix_embedded_records",
                ["--fba-resource", "Posts", "--fba-embedded"].as_slice(),
            ),
            (
                "scaffold_matrix_fba",
                ["--fba-resource", "Posts"].as_slice(),
            ),
        ] {
            let args = [&[slug], flags.as_slice(), options].concat();
            self.generate_with_matching_previews(&args)?;
        }
        let modules = self.source.join("crates/modules");
        let private = modules.join(PRIVATE);
        let embedded = modules.join(EMBEDDED);
        ensure!(
            !private.join("ports").exists(),
            "Private records published a ports package"
        );
        for relative in [
            "src/bin/service.rs",
            "ports/build.rs",
            "ports/proto",
            "ports/src/grpc",
        ] {
            ensure!(
                !embedded.join(relative).exists(),
                "Embedded scaffold emitted {relative}"
            );
        }
        self.cargo("test", &["-p", PRIVATE, "-p", EMBEDDED])?;
        self.test_record_service(SERVICE, "service,grpc-client", postgres)?;

        self.check_generated_port_consumer(scratch, EMBEDDED, PORTS)
    }

    fn attach_cli(&self, scratch: &Path) -> Result<()> {
        let adapter = scratch.join("operation.rs");
        let tests = scratch.join("contract.rs");
        fs::write(&adapter, fixtures::CLI_ADAPTER)?;
        fs::write(&tests, fixtures::CLI_CONTRACT)?;
        self.xtask(&[
            "module",
            "scaffold-cli",
            "scaffold_matrix_localized",
            "--name",
            "public-discovery",
            "--summary",
            "Read the tenant's current public record discovery setting",
            "--adapter",
            adapter.to_str().context("CLI fixture path must be UTF-8")?,
            "--tests",
            tests.to_str().context("CLI fixture path must be UTF-8")?,
            "--dependency",
            "rustok-api",
            "--dependency",
            "rustok-modules",
            "--dependency",
            "serde_json",
            "--dependency",
            "uuid",
            "--dev-dependency",
            "rustok-migrations",
            "--dev-dependency",
            "rustok-test-utils",
            "--dev-dependency",
            "sea-orm",
            "--dev-dependency",
            "sea-orm-migration",
        ])?;
        let status = Command::new("node")
            .current_dir(&self.source)
            .args(["scripts/generate/generate-cli-registry.mjs", "--check"])
            .status()
            .context("Cannot execute the generated CLI registry check")?;
        ensure!(
            status.success(),
            "Generated CLI registry check exited with {status}"
        );
        Ok(())
    }

    fn migration_inventory(&self, output: &Path) -> Result<serde_json::Value> {
        self.cargo(
            "run",
            &[
                "-p",
                "rustok-migrations",
                "--bin",
                "export-migration-plan",
                "--",
                "--output",
                output
                    .to_str()
                    .context("Migration inventory path must be UTF-8")?,
            ],
        )?;
        serde_json::from_slice(&fs::read(output)?).context("Invalid exported migration inventory")
    }

    fn generate_public_fixture(&self, slug: &str, with_cache: bool) -> Result<()> {
        let mut options = vec![
            slug,
            "--with-db",
            "--entity",
            "product",
            "--admin-resource",
            "Posts",
            "--ui",
            "dual",
        ];
        if with_cache {
            options.push("--with-public-cache");
        }
        self.generate_with_matching_previews(&options)
    }

    fn generate_with_matching_previews(&self, options: &[&str]) -> Result<()> {
        let before = copied_source_digest(&self.source)?;
        let first = self
            .xtask_process(&[&["scaffold"], options, &["--dry-run"]].concat())
            .output()?;
        let second = self
            .xtask_process(&[&["module", "new"], options, &["--dry-run"]].concat())
            .output()?;
        ensure!(
            first.status.success() && second.status.success() && first.stdout == second.stdout,
            "Scaffold aliases differ for {}: {} / {}",
            options[0],
            String::from_utf8_lossy(&first.stderr),
            String::from_utf8_lossy(&second.stderr),
        );
        ensure!(
            copied_source_digest(&self.source)? == before,
            "Scaffold dry-run changed files"
        );
        self.xtask(&[&["module", "new"], options].concat())
    }

    fn generated_api_graph(&self, args: &[&str], additional_forbidden: &[&str]) -> Result<()> {
        // Resolve the complete test graph, including development dependencies,
        // before locking it for execution. A generated UI is not a test host.
        let graph = self.cargo_process("tree").args(args).output()?;
        ensure!(
            graph.status.success(),
            "Generated test graph failed: {}",
            String::from_utf8_lossy(&graph.stderr)
        );
        let dependencies = String::from_utf8(graph.stdout)?;
        for forbidden in [
            "rustok-server",
            "rustok-distribution",
            "rustok-admin",
            "rustok-storefront",
            "rustok-blog",
            "rustok-forum",
            "rustok-accounting",
            "rustok-product",
        ]
        .into_iter()
        .chain(additional_forbidden.iter().copied())
        {
            ensure!(
                !dependencies
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some(forbidden)),
                "Generated API test unexpectedly selects {forbidden}"
            );
        }
        Ok(())
    }

    fn generated_api_case(&self, name: &str, args: &[&str]) -> Result<()> {
        let positive = self.cargo_process("test").args(args).output()?;
        let positive_log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&positive.stdout),
            String::from_utf8_lossy(&positive.stderr)
        );
        ensure!(
            positive.status.success()
                && positive_log.contains(format!("test {name} ... ok").as_str())
                && positive_log.contains("test result: ok. 1 passed; 0 failed"),
            "Expected one successful generated API test:\n{positive_log}"
        );
        println!("Generated API contract {name}: 1 passed, 0 failed.");
        Ok(())
    }

    fn generated_api_negative(
        &self,
        owner: &str,
        test: &str,
        args: &[&str],
        expected: &str,
    ) -> Result<()> {
        // Prove the actual generated consumer detects a changed response, not
        // just a failed build or arbitrary nonzero command. The positive case
        // above runs unchanged; this mutation is confined to the disposable
        // scaffold checkout and never changes a handwritten owner.
        let types = self
            .source
            .join("crates/modules")
            .join(owner)
            .join("src/graphql/types.rs");
        let original = fs::read_to_string(&types)?;
        let marker = "title: view.title,";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one generated GraphQL title mapping"
        );
        fs::write(
            &types,
            original.replace(
                marker,
                "title: String::from(\"wrong scaffold response title\"),",
            ),
        )?;
        let broken = self.cargo_process("test").args(args).output();
        fs::write(&types, original)?;
        let broken = broken?;
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&broken.stdout),
            String::from_utf8_lossy(&broken.stderr)
        );
        ensure!(
            !broken.status.success()
                && combined.contains(format!("test {test} ... FAILED").as_str())
                && combined.contains("test result: FAILED. 0 passed; 1 failed")
                && combined.contains(expected)
                && combined.contains("wrong scaffold response title"),
            "Expected the generated title assertion to fail, not another error:\n{combined}"
        );
        println!("Disposable response regression rejected by the {expected} assertion.");
        Ok(())
    }

    fn draft_report(
        &self,
        command: &[&str],
        options: &[&str],
        success: bool,
    ) -> Result<serde_json::Value> {
        let output = self
            .xtask_process(&[command, options].concat())
            .env("CARGO_TARGET_DIR", &self.target)
            .env("SQLX_OFFLINE", "true")
            .env(
                "CARGO_NET_OFFLINE",
                if self.offline { "true" } else { "false" },
            )
            .output()?;
        let report: serde_json::Value = serde_json::from_slice(&output.stdout)
            .context("Expected an API report from the disposable owner")?;
        if !options.contains(&"--dry-run") {
            // JSON consumers get the unchanged selection on stderr before
            // the child test starts, and the final report on stdout. A
            // failed comparison may append a diagnostic after the JSON.
            let initial = serde_json::Deserializer::from_slice(&output.stderr)
                .into_iter::<serde_json::Value>()
                .next()
                .context("Missing pre-execution API selection")??;
            let mut executed = report.clone();
            let object = executed.as_object_mut().context("Malformed API report")?;
            object.remove("results");
            object.remove("totals");
            ensure!(
                initial == executed,
                "Pre-execution API selection differs from final report"
            );
        }
        ensure!(
            output.status.success() == success,
            "Unexpected draft result: {report}"
        );
        Ok(report)
    }

    fn execute_reviewed_draft(
        &self,
        command: &[&str],
        flags: &[&str],
        preview: &serde_json::Value,
        success: bool,
    ) -> Result<serde_json::Value> {
        let selection = preview["selection_sha256"]
            .as_str()
            .context("Missing reviewed selection SHA-256")?;
        self.draft_report(
            command,
            &[flags, &["--expect-selection", selection]].concat(),
            success,
        )
    }

    fn verify_draft_operation(&self) -> Result<()> {
        let preview = self.draft_report(DRAFT_CHECK, &["--dry-run"], true)?;
        let run = self.execute_reviewed_draft(DRAFT_CHECK, &[], &preview, true)?;
        verify_draft_report(&preview, &run, &GENERATED_DRAFT_CASES)?;
        println!("{run}");
        let path = self
            .source
            .join("crates/modules")
            .join(GENERATED_API_OWNER)
            .join("src/graphql/types.rs");
        let original = fs::read_to_string(&path)?;
        let marker = "title: view.title,";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one title mapping"
        );
        fs::write(
            &path,
            original.replace(
                marker,
                "title: String::from(\"wrong scaffold response title\"),",
            ),
        )?;
        let negative = (|| -> Result<serde_json::Value> {
            self.unchanged(
                &[
                    DRAFT_CHECK,
                    &[
                        "--expect-selection",
                        preview["selection_sha256"]
                            .as_str()
                            .context("Missing reviewed digest")?,
                    ],
                ]
                .concat(),
                "Reviewed API selection changed",
                false,
            )?;
            let negative_preview =
                self.draft_report(DRAFT_CHECK, &["--parity", "--dry-run"], true)?;
            self.execute_reviewed_draft(DRAFT_CHECK, &["--parity"], &negative_preview, false)
        })();
        fs::write(path, original)?;
        let negative = negative?;
        ensure!(
            negative["totals"]["selected"] == 1
                && negative["totals"]["failed"] == 1
                && negative["results"]
                    .as_array()
                    .is_some_and(|results| results.len() == 1)
                && negative["results"][0]["check"] == "parity"
                && negative["results"][0]["status"] == "failed"
                && negative["results"][0]["case"] == "graphql::rest::draft_parity"
                && negative["results"][0]["observed"] == "response field mismatch",
            "Negative control must fail at the draft field assertion: {negative}"
        );
        println!("{negative}");
        let restored_preview = self.draft_report(DRAFT_CHECK, &["--parity", "--dry-run"], true)?;
        let restored =
            self.execute_reviewed_draft(DRAFT_CHECK, &["--parity"], &restored_preview, true)?;
        verify_draft_report(&restored_preview, &restored, &[GENERATED_DRAFT_CASES[2]])?;
        ensure!(
            restored["owner_revision_sha256"] == run["owner_revision_sha256"],
            "Disposable mutation did not restore owner source revision"
        );
        println!("{restored}");
        self.verify_directional_report_controls()?;
        Ok(())
    }

    fn verify_directional_report_controls(&self) -> Result<()> {
        let path = self
            .source
            .join("crates/modules")
            .join(GENERATED_API_OWNER)
            .join("tests/record/graphql/rest.rs");
        let original = fs::read_to_string(&path)?;
        let wire_marker = "let expected = Record { id: rest.id, ..graphql };";
        ensure!(
            original.matches(wire_marker).count() == 2,
            "Expected one SQLite and one PostgreSQL wire comparison"
        );
        // Keep both wire scenarios intact, mutate only the independently
        // compared expected projection. Two passing wires cannot hide failure.
        fs::write(&path, original.replacen(wire_marker, "let expected = Record { id: rest.id, title: String::from(\"wrong comparison only\"), ..graphql };", 1))?;
        let bad = (|| -> Result<serde_json::Value> {
            let preview = self.draft_report(DRAFT_CHECK, &["--parity", "--dry-run"], true)?;
            self.execute_reviewed_draft(DRAFT_CHECK, &["--parity"], &preview, false)
        })();
        fs::write(&path, &original)?;
        let bad = bad?;
        let directions = bad["results"][0]["directional_evidence"]
            .as_array()
            .context("Missing directional report")?;
        ensure!(
            bad["totals"]["failed"] == 1
                && bad["results"][0]["directional_status"] == "mismatch"
                && ["rest", "graphql"].into_iter().all(|wire| directions
                    .iter()
                    .any(|d| d["direction"] == wire && d["status"] == "passed"))
                && directions
                    .iter()
                    .any(|d| d["direction"] == "wire-comparison" && d["status"] == "failed"),
            "Two passing wire checks must not satisfy a failed comparison"
        );
        println!("{bad}");

        // Removing or duplicating only an evidence marker must fail the
        // parent selection even if the owner assertions and libtest pass.
        let marker = "projection_evidence(direction, \"read-back\", read == expected_read);";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected exactly one read-back marker"
        );
        for mutation in [String::new(), format!("{marker}\n    {marker}")] {
            fs::write(&path, original.replace(marker, &mutation))?;
            let flags = ["--cross-transport", "rest-to-graphql"];
            let incomplete = (|| -> Result<serde_json::Value> {
                let preview =
                    self.draft_report(DRAFT_CHECK, &[&flags[..], &["--dry-run"]].concat(), true)?;
                self.execute_reviewed_draft(DRAFT_CHECK, &flags, &preview, false)
            })();
            fs::write(&path, &original)?;
            let incomplete = incomplete?;
            ensure!(
                incomplete["totals"]["unverified"] == 1
                    && incomplete["results"][0]["case"] == "graphql::rest::rest_to_graphql"
                    && incomplete["results"][0]["directional_status"] == "incomplete",
                "Missing or duplicate evidence cannot satisfy selected parity direction"
            );
            println!("{incomplete}");
        }
        let flags = ["--cross-transport", "rest-to-graphql"];
        let preview =
            self.draft_report(DRAFT_CHECK, &[&flags[..], &["--dry-run"]].concat(), true)?;
        let restored = self.execute_reviewed_draft(DRAFT_CHECK, &flags, &preview, true)?;
        verify_draft_report(&preview, &restored, &[GENERATED_DRAFT_CASES[4]])?;
        println!("{restored}");
        println!(
            "Directional reports rejected comparison-only mismatch, missing and duplicate evidence; restored exact direction passed."
        );
        Ok(())
    }

    fn generated_postgres_parity(&self) -> Result<()> {
        self.generate_with_matching_previews(GENERATED_API_FIXTURE)?;
        self.generated_api_graph(
            &api_tree_args(GENERATED_API_OWNER, "graphql,rest"),
            &[
                "rustok-scaffold-matrix-localized-admin",
                "rustok-scaffold-matrix-localized-storefront",
            ],
        )?;
        let flags = POSTGRES_PARITY_FLAGS;
        let preview = self.draft_report(DRAFT_CHECK, &[flags, &["--dry-run"]].concat(), true)?;
        let expected = [("parity", GENERATED_POSTGRES_PARITY_TEST)];
        let run = self.execute_reviewed_draft(DRAFT_CHECK, flags, &preview, true)?;
        verify_draft_report(&preview, &run, &expected)?;
        ensure!(
            run["profile"] == "database"
                && run["database"] == "disposable-postgres"
                && run["plan"]["database_case"]["fixture"]["features"]
                    == serde_json::json!(["graphql", "rest"]),
            "PostgreSQL parity did not use the reviewed database profile"
        );
        println!("{run}");
        for selection in [
            &["--contract", "rest", "--dry-run"][..],
            &["--contract", "graphql", "--dry-run"],
            &["--cross-transport", "rest-to-graphql", "--dry-run"],
            &["--case", "graphql::rest::draft_parity", "--dry-run"],
        ] {
            self.unchanged(
                &[DRAFT_CHECK, &["--profile", "database"], selection].concat(),
                "Unsupported database selection",
                false,
            )?;
        }
        let source = self
            .source
            .join("crates/modules")
            .join(GENERATED_API_OWNER)
            .join("src/graphql/types.rs");
        let original = fs::read_to_string(&source)?;
        let marker = "title: view.title,";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one title mapping"
        );
        fs::write(
            &source,
            original.replace(
                marker,
                "title: String::from(\"wrong scaffold response title\"),",
            ),
        )?;
        let negative = (|| -> Result<serde_json::Value> {
            self.unchanged(
                &[
                    DRAFT_CHECK,
                    flags,
                    &[
                        "--expect-selection",
                        preview["selection_sha256"]
                            .as_str()
                            .context("Missing reviewed digest")?,
                    ],
                ]
                .concat(),
                "Reviewed API selection changed",
                false,
            )?;
            let negative_preview =
                self.draft_report(DRAFT_CHECK, &[flags, &["--dry-run"]].concat(), true)?;
            self.execute_reviewed_draft(DRAFT_CHECK, flags, &negative_preview, false)
        })();
        fs::write(source, original)?;
        let negative = negative?;
        ensure!(
            negative["selected"] == serde_json::to_value(expected)?
                && negative["totals"]
                    == serde_json::json!({"selected":1,"passed":0,"failed":1,"missing":0,"unverified":0})
                && negative["results"][0]["case"] == GENERATED_POSTGRES_PARITY_TEST
                && negative["results"][0]["observed"] == "response field mismatch",
            "Expected exact PostgreSQL comparison disagreement, not fixture failure: {negative}"
        );
        println!("{negative}");
        let restored = self.execute_reviewed_draft(DRAFT_CHECK, flags, &preview, true)?;
        verify_draft_report(&preview, &restored, &expected)?;
        println!("{restored}");
        Ok(())
    }

    fn verify_generated_api_owner_edits(&self) -> Result<()> {
        let root = self.source.join("crates/modules").join(GENERATED_API_OWNER);
        let source = root.join("tests/record/graphql/rest.rs");
        let manifest = root.join("Cargo.toml");
        let original_test = fs::read_to_string(&source)?;
        let original_manifest = fs::read_to_string(&manifest)?;
        let original = self.draft_report(DRAFT_CHECK, &["--parity", "--dry-run"], true)?;
        // A real handwritten test remains in the owner package, but is not
        // a reviewed operation case. If selection widens to a suite, it fails.
        fs::write(
            &source,
            format!(
                "{original_test}\n#[test]\nfn handwritten_owner_case_not_in_parity() {{\n    panic!(\"unreviewed owner test must not run\");\n}}\n"
            ),
        )?;
        fs::write(
            &manifest,
            format!("{original_manifest}\n# Maintainer's local API recipe note.\n"),
        )?;
        let evidence = (|| -> Result<()> {
            let edited = self.draft_report(DRAFT_CHECK, &["--parity", "--dry-run"], true)?;
            ensure!(
                edited["owner_revision_sha256"] != original["owner_revision_sha256"],
                "Handwritten owner edit must change the reported source revision"
            );
            for command in owner_rerun_commands() {
                self.unchanged(&command, "already exists", false)?;
            }
            for command in owner_unreviewed_commands() {
                self.unchanged(&command, "Unsupported API selection", false)?;
            }
            let selected =
                self.execute_reviewed_draft(DRAFT_CHECK, &["--parity"], &edited, true)?;
            verify_draft_report(&edited, &selected, &[GENERATED_DRAFT_CASES[2]])?;
            println!("{selected}");
            Ok(())
        })();
        fs::write(source, original_test)?;
        fs::write(manifest, original_manifest)?;
        evidence?;
        let restored = self.draft_report(DRAFT_CHECK, &["--parity", "--dry-run"], true)?;
        ensure!(
            restored == original,
            "Handwritten owner edit cleanup changed the original selected plan"
        );
        println!(
            "Both scaffold aliases refused preview/apply over edited owner; exact reviewed parity passed without running the handwritten case."
        );
        Ok(())
    }

    fn verify_generated_api_omissions(&self) -> Result<()> {
        self.generate_with_matching_previews(IDENTITY_API_FIXTURE)?;
        let identity = self
            .source
            .join("crates/modules/rustok-scaffold-matrix-identity-api");
        let cargo: toml::Value = toml::from_str(&fs::read_to_string(identity.join("Cargo.toml"))?)?;
        ensure!(
            cargo
                .get("package")
                .and_then(|p| p.get("metadata"))
                .and_then(|m| m.get("rustok"))
                .and_then(|m| m.get("api-tests"))
                .is_none()
                && !identity.join("src/controllers/mod.rs").exists()
                && !identity.join("tests/record/graphql.rs").exists(),
            "Identity-only scaffold unexpectedly publishes an API test"
        );

        self.generate_with_matching_previews(GRAPHQL_ONLY_FIXTURE)?;
        let root = self
            .source
            .join("crates/modules/rustok-scaffold-matrix-graphql-only");
        let cargo: toml::Value = toml::from_str(&fs::read_to_string(root.join("Cargo.toml"))?)?;
        let manifest: toml::Value =
            toml::from_str(&fs::read_to_string(root.join("rustok-module.toml"))?)?;
        ensure!(
            !root.join("src/controllers/mod.rs").exists()
                && !root.join("tests/record/graphql/rest.rs").exists()
                && cargo["dependencies"].get("axum").is_none()
                && cargo["features"].get("rest").is_none()
                && manifest["provides"].get("http").is_none(),
            "GraphQL-only emitted an unselected REST adapter"
        );
        let tree = api_tree_args("rustok-scaffold-matrix-graphql-only", "graphql");
        self.generated_api_graph(
            &tree,
            &[
                "rustok-scaffold-matrix-graphql-only-admin",
                "rustok-scaffold-matrix-graphql-only-storefront",
            ],
        )?;
        let preview = self.draft_report(GRAPHQL_ONLY_CHECK, &["--dry-run"], true)?;
        let run = self.execute_reviewed_draft(GRAPHQL_ONLY_CHECK, &[], &preview, true)?;
        verify_draft_report(&preview, &run, &[GENERATED_DRAFT_CASES[0]])?;
        println!("{run}");
        for flags in [
            &["--contract", "rest", "--dry-run"][..],
            &["--parity", "--dry-run"],
            &["--cross-transport", "rest-to-graphql", "--dry-run"],
            &["--cross-transport", "graphql-to-rest", "--dry-run"],
        ] {
            self.unchanged(
                &[GRAPHQL_ONLY_CHECK, flags].concat(),
                "Unsupported API selection",
                false,
            )?;
        }
        println!(
            "Identity and GraphQL-only omissions verified; all four unselected operation checks refused."
        );
        Ok(())
    }

    fn generated_api_tests(&self, postgres: bool) -> Result<()> {
        self.generate_with_matching_previews(GENERATED_API_FIXTURE)?;
        self.generated_api_graph(
            &api_tree_args(GENERATED_API_OWNER, "graphql,rest"),
            &[
                "rustok-scaffold-matrix-localized-admin",
                "rustok-scaffold-matrix-localized-storefront",
            ],
        )?;
        self.verify_draft_operation()?;
        self.verify_generated_api_owner_edits()?;
        self.verify_generated_api_omissions()?;
        let mut cases = vec![(GENERATED_PUBLIC_TEST, false)];
        if postgres {
            cases.extend([
                (GENERATED_POSTGRES_ADMIN_TEST, true),
                (GENERATED_POSTGRES_PUBLIC_TEST, true),
            ]);
        }
        for (name, postgres_case) in cases {
            self.generated_api_case(name, &generated_api_test_args(name, postgres_case))?;
        }
        self.generated_api_negative(
            GENERATED_API_OWNER,
            GENERATED_API_TEST,
            &generated_api_test_args(GENERATED_API_TEST, false),
            "generated create response title",
        )
    }

    fn generated_fba_api_tests(&self, postgres: bool) -> Result<()> {
        self.generate_with_matching_previews(GENERATED_FBA_API_FIXTURE)?;
        self.generated_api_graph(
            &api_tree_args(GENERATED_FBA_API_OWNER, "graphql"),
            &[
                "rustok-scaffold-matrix-fba-api-admin",
                "rustok-scaffold-matrix-fba-api-storefront",
            ],
        )?;
        let features = self
            .cargo_process("tree")
            .args(FBA_API_FEATURE_ARGS)
            .output()?;
        ensure!(
            features.status.success(),
            "Generated FBA feature graph failed: {}",
            String::from_utf8_lossy(&features.stderr)
        );
        let graph = String::from_utf8(features.stdout)?;
        ensure!(
            graph
                .lines()
                .any(|line| line.split_whitespace().next() == Some(FBA_API_PORTS)),
            "Generated FBA feature graph omitted the generated ports package"
        );
        ensure!(
            fba_remote_features_absent(&graph),
            "Generated embedded FBA API test unexpectedly selected remote service or client feature"
        );
        let args = fba_api_test_args(GENERATED_FBA_API_TEST, false);
        self.generated_api_case(GENERATED_FBA_API_TEST, &args)?;
        if postgres {
            self.generated_api_case(
                GENERATED_FBA_POSTGRES_TEST,
                &fba_api_test_args(GENERATED_FBA_POSTGRES_TEST, true),
            )?;
        }
        self.generated_api_negative(
            GENERATED_FBA_API_OWNER,
            GENERATED_FBA_API_TEST,
            &args,
            "generated FBA create response title",
        )?;

        let path = self
            .source
            .join("crates/modules")
            .join(GENERATED_FBA_API_OWNER)
            .join("src/services/record/admin_gateway.rs");
        let original = fs::read_to_string(&path)?;
        ensure!(
            original.matches(FBA_AUTHORING_MARKER).count() == 1,
            "Expected unique generated admin gateway permission marker"
        );
        let mistaken = concat!(
            "if request.channel_id.is_some() && locale != request.locale { ",
            r#"return Err(PortError::forbidden("record.wrong_channel_locale", "Wrong Channel locale")); }"#,
            "\n        ",
            "let permission = operation.permission()?;"
        );
        fs::write(&path, original.replace(FBA_AUTHORING_MARKER, mistaken))?;
        let result = self.cargo_process("test").args(&args).output();
        fs::write(path, original)?;
        let result = result?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        ensure!(
            !result.status.success()
                && log.contains(&format!("test {GENERATED_FBA_API_TEST} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains(FBA_AUTHORING_FAILURE),
            "Expected independent owner authoring assertion:\n{log}"
        );
        println!(
            "Disposable FBA Channel-authoring coupling rejected at the independent owner assertion."
        );
        Ok(())
    }

    fn public_index(&self) -> Result<()> {
        self.generate_public_fixture("scaffold_matrix_localized", true)?;
        let normal = self.normal_dependencies("rustok-scaffold-matrix-localized", "graphql")?;
        ensure!(
            normal
                .lines()
                .any(|line| line.starts_with("rustok-index-ports "))
                && !normal.lines().any(|line| line.starts_with("rustok-index ")),
            "Generated storefront must depend on the Index ports, not the Index runtime:
{normal}",
        );
        self.check_distribution(true)
    }

    fn public_search(&self) -> Result<()> {
        const OWNER: &str = "rustok-scaffold-matrix-localized";
        const STOREFRONT: &str = "rustok-scaffold-matrix-localized-storefront";
        self.generate_public_fixture("scaffold_matrix_localized", true)?;
        let owner = self.normal_dependencies(OWNER, "graphql")?;
        let storefront = self.normal_dependencies(STOREFRONT, "ssr")?;
        ensure!(
            owner
                .lines()
                .any(|line| line.starts_with("rustok-search-ports "))
                && owner
                    .lines()
                    .any(|line| line.starts_with("rustok-search-embedded "))
                && !owner
                    .lines()
                    .chain(storefront.lines())
                    .any(|line| line.starts_with("rustok-search ")),
            "The generated owner and SSR adapter must not link Search directly as a normal dependency",
        );
        self.cargo(
            "test",
            &[
                "--locked",
                "-p",
                OWNER,
                "--features",
                "graphql",
                "--test",
                "record",
                "lifecycle::postgres_localized_publication_reaches_search",
                "--",
                "--ignored",
                "--exact",
            ],
        )?;
        self.cargo(
            "check",
            &["--locked", "-p", STOREFRONT, "--features", "ssr"],
        )
    }

    fn public_cache(&self) -> Result<()> {
        const ON: &str = "rustok-scaffold-matrix-localized";
        const OFF: &str = "rustok-scaffold-matrix-uncached";
        self.generate_public_fixture("scaffold_matrix_localized", true)?;
        self.generate_public_fixture("scaffold_matrix_uncached", false)?;
        for package in [ON, OFF] {
            let normal = self.normal_dependencies(package, "graphql")?;
            ensure!(
                normal
                    .lines()
                    .any(|line| line.starts_with("rustok-cache-ports "))
                    && !normal.lines().any(|line| line.starts_with("rustok-cache ")),
                "{package} must depend on the Cache ports, not the Cache runtime"
            );
        }
        let features = format!("{ON}/graphql,{OFF}/graphql");
        let mut args = vec![
            "--locked",
            "-p",
            ON,
            "-p",
            OFF,
            "--features",
            &features,
            "--test",
            "record",
        ];
        if std::env::var("RUSTOK_SCAFFOLD_TEST_POSTGRES_URL").is_ok_and(|value| !value.is_empty()) {
            args.extend(["--", "--include-ignored", "--test-threads=1"]);
        }
        self.cargo("test", &args)
    }

    fn admin_clients(&self) -> Result<()> {
        self.generate_public_fixture("scaffold_matrix_localized", true)?;
        self.generate_with_matching_previews(&[
            "scaffold_matrix_delegated",
            "--with-db",
            "--entity",
            "product",
            "--fba-resource",
            "Posts",
            "--admin-resource",
            "Posts",
            "--ui",
            "admin",
        ])?;
        self.next_browser(
            "next-admin",
            "RUSTOK_SCAFFOLD_NEXT_ADMIN_NODE_MODULES",
            "admin",
            include_str!("matrix/admin_browser.spec.ts.in"),
            include_str!("matrix/admin_browser.config.ts.in"),
        )?;
        let packages = [
            "-p",
            "rustok-scaffold-matrix-localized-admin",
            "-p",
            "rustok-scaffold-matrix-delegated-admin",
            "--features",
            "ssr",
            "--lib",
        ];
        self.cargo("test", &packages)?;
        if std::env::var("RUSTOK_SCAFFOLD_TEST_POSTGRES_URL").is_ok_and(|value| !value.is_empty()) {
            let mut postgres = packages.to_vec();
            postgres.extend(["postgres_document_projection_contracts", "--", "--ignored"]);
            self.cargo("test", &postgres)?;
            println!(
                "Generated native document projection contracts passed on PostgreSQL (2/2 Admin profiles)."
            );
        }
        Ok(())
    }

    fn storefront_browser(&self) -> Result<()> {
        self.generate_public_fixture("scaffold_matrix_localized", true)?;
        self.next_browser(
            "next-frontend",
            "RUSTOK_SCAFFOLD_NEXT_STOREFRONT_NODE_MODULES",
            "storefront",
            include_str!("matrix/storefront_browser.spec.ts.in"),
            include_str!("matrix/storefront_browser.config.ts.in"),
        )
    }

    fn next_browser(
        &self,
        app: &str,
        dependencies_env: &str,
        scenario: &str,
        spec: &str,
        config: &str,
    ) -> Result<()> {
        let modules = PathBuf::from(std::env::var_os(dependencies_env).with_context(|| {
            format!("Set {dependencies_env} to the installed {app} dependencies")
        })?)
        .canonicalize()?;
        ensure!(
            modules.join("next/dist/bin/next").is_file(),
            "Missing installed {app} dependencies"
        );
        let app = self.source.join("apps").join(app);
        // Keep relative local package links pointing into the generated workspace.
        let status = Command::new("node")
            .current_dir(&app)
            .args([
                "-e",
                "require('node:fs').cpSync(process.argv[1], 'node_modules', {recursive:true, verbatimSymlinks:true})",
            ])
            .arg(&modules)
            .status()?;
        ensure!(status.success(), "Cannot copy installed Next dependencies");
        let fixture = app.join("tests/scaffold-matrix");
        fs::create_dir(&fixture)?;
        fs::write(fixture.join(format!("{scenario}.spec.ts")), spec)?;
        let config_name = format!("playwright.scaffold-{scenario}.config.ts");
        fs::write(app.join(&config_name), config)?;
        let status = Command::new("node")
            .current_dir(&app)
            .arg(app.join("node_modules/@playwright/test/cli.js"))
            .args(["test", &format!("--config={config_name}")])
            .status()?;
        ensure!(
            status.success(),
            "Generated Next {scenario} browser fixture exited with {status}"
        );
        Ok(())
    }

    fn public_events(&self) -> Result<()> {
        const OWNER: &str = "rustok-scaffold-matrix-localized";
        self.generate_public_fixture("scaffold_matrix_localized", true)?;
        let normal = self.normal_dependencies(OWNER, "graphql")?;
        ensure!(
            normal
                .lines()
                .any(|line| line.starts_with("rustok-events "))
                && !normal.lines().any(|line| {
                    line.starts_with("rustok-outbox") || line.starts_with("rustok-iggy")
                }),
            "The generated owner must use Events contracts, not delivery backends:\n{normal}",
        );
        // Only the disposable host fixture links concrete delivery backends.
        let host = self
            .source
            .join("crates/utils/rustok-scaffold-matrix-events-host");
        fs::create_dir(&host)?;
        fs::write(
            host.join("Cargo.toml"),
            include_str!("matrix/events_fixture.toml.in"),
        )?;
        fs::write(
            host.join("publication.rs"),
            include_str!("matrix/events_fixture.rs.in"),
        )?;
        self.cargo(
            "test",
            &[
                "-p",
                "rustok-scaffold-matrix-events-host",
                "--test",
                "publication",
            ],
        )
    }

    fn generate_standalone_publication(&self) -> Result<()> {
        self.generate_with_matching_previews(&[
            "scaffold_matrix_publication_service",
            "--with-db",
            "--entity",
            "record",
            "--fba-resource",
            "Posts",
            "--ui",
            "storefront",
        ])
    }

    fn standalone_outbox(&self, postgres: bool) -> Result<()> {
        self.generate_standalone_publication()?;
        self.test_record_service(
            "rustok-scaffold-matrix-publication-service",
            "service,grpc-client,graphql",
            postgres,
        )
    }

    fn standalone_projections(&self) -> Result<()> {
        const OWNER: &str = "rustok-scaffold-matrix-publication-service";
        const SERVICE: &str = "rustok-scaffold-matrix-publication-service-service";
        self.generate_standalone_publication()?;
        self.cargo(
            "build",
            &["-p", OWNER, "--features", "service", "--bin", SERVICE],
        )?;

        let test = self
            .source
            .join("crates/modules/rustok-distribution/tests/scaffold_standalone_projections.rs");
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(test)?
            .write_all(include_bytes!("matrix/standalone_projections.rs.in"))?;
        let service = self
            .target
            .join("debug")
            .join(format!("{SERVICE}{}", std::env::consts::EXE_SUFFIX));
        let address = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
        let status = self.cargo_process("test")
            .env("RUSTOK_SCAFFOLD_MATRIX_SERVICE_BIN", service)
            .env("SCAFFOLD_MATRIX_PUBLICATION_SERVICE_INDEX_PROVIDER", "grpc")
            .env("SCAFFOLD_MATRIX_PUBLICATION_SERVICE_INDEX_ENDPOINT", format!("http://{address}"))
            .env("SCAFFOLD_MATRIX_PUBLICATION_SERVICE_INDEX_ALLOW_INSECURE_LOOPBACK", "true")
            .env("SCAFFOLD_MATRIX_PUBLICATION_SERVICE_GRPC_BIND", address.to_string())
            .env("SCAFFOLD_MATRIX_PUBLICATION_SERVICE_GRPC_ACTOR", "00000000-0000-0000-0000-000000000123")
            .env("SCAFFOLD_MATRIX_PUBLICATION_SERVICE_INDEX_TOKEN", "scaffold-fixture-index-credential-0123456789")
            .args([
                "--locked", "-p", "rustok-distribution", "--no-default-features",
                "--features", "mod-scaffold_matrix_publication_service,rustok-scaffold-matrix-publication-service/grpc-client",
                "--test", "scaffold_standalone_projections",
            ])
            .status()?;
        ensure!(
            status.success(),
            "Generated standalone projection fixture exited with {status}"
        );
        Ok(())
    }

    fn test_record_service(&self, package: &str, features: &str, postgres: bool) -> Result<()> {
        let args = ["-p", package, "--features", features, "--test", "fba"];
        self.cargo("test", &args)?;
        if postgres {
            self.cargo(
                "test",
                &[
                    args.as_slice(),
                    &[
                        "--locked",
                        "separate_process_and_embedded_share_the_record_contract",
                        "--",
                        "--ignored",
                        "--exact",
                    ],
                ]
                .concat(),
            )?;
        }
        Ok(())
    }

    fn composition(&self) -> Result<()> {
        const SLUG: &str = "scaffold_matrix_localized";
        const OWNER: &str = "rustok-scaffold-matrix-localized";
        self.generate_public_fixture(SLUG, true)?;
        let owner_plan = format!("../../crates/modules/{OWNER}/docs/implementation-plan.md");
        for (path, key, required) in [
            ("docs/modules/registry.md", SLUG, OWNER),
            ("docs/modules/_index.md", OWNER, owner_plan.as_str()),
            (
                "docs/modules/implementation-plans-registry.md",
                SLUG,
                owner_plan.as_str(),
            ),
        ] {
            let text = fs::read_to_string(self.source.join(path))?;
            let row = format!("| `{key}` |");
            ensure!(
                text.lines()
                    .any(|line| line.starts_with(&row) && line.contains(required)),
                "Generated owner inventory row missing from {path}"
            );
        }
        let tests = self.source.join("crates/modules/rustok-distribution/tests");
        fs::write(
            tests.join("scaffold_matrix_composition.rs"),
            include_str!("matrix/composition_fixture.rs.in"),
        )?;
        let feature = format!("mod-{SLUG}");
        let package = ["-p", "rustok-distribution", "--no-default-features"];
        for selected in [false, true] {
            let selection = if selected {
                &["--features", feature.as_str()][..]
            } else {
                &[][..]
            };
            let tree = self
                .cargo_process("tree")
                .args(package)
                .args(selection)
                .args(["--edges", "normal", "--prefix", "none", "--format", "{p}"])
                .output()?;
            ensure!(
                tree.status.success(),
                "Cargo tree failed: {}",
                String::from_utf8_lossy(&tree.stderr)
            );
            let normal = String::from_utf8(tree.stdout)?;
            ensure!(
                normal
                    .lines()
                    .any(|line| line.starts_with(&format!("{OWNER} ")))
                    == selected,
                "Unexpected generated owner in Distribution dependency tree (selected={selected})"
            );
            self.cargo(
                "test",
                &[
                    package.as_slice(),
                    selection,
                    &["--locked", "--test", "scaffold_matrix_composition"],
                ]
                .concat(),
            )?;
        }
        Ok(())
    }

    fn normal_dependencies(&self, package: &str, feature: &str) -> Result<String> {
        // Cargo records the newly generated local packages in the disposable
        // lockfile. The scenario below then uses that exact resolution.
        let tree = self
            .cargo_process("tree")
            .args([
                "-p",
                package,
                "--features",
                feature,
                "--edges",
                "normal",
                "--depth",
                "1",
                "--prefix",
                "none",
                "--format",
                "{p}",
            ])
            .output()?;
        let normal = String::from_utf8(tree.stdout)?;
        ensure!(
            tree.status.success(),
            "Cargo graph failed: {}",
            String::from_utf8_lossy(&tree.stderr)
        );
        Ok(normal)
    }

    fn check_distribution(&self, index_only: bool) -> Result<()> {
        let tests = self.source.join("crates/modules/rustok-distribution/tests");
        fs::create_dir_all(&tests)?;
        let mut test = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(tests.join("scaffold_matrix_registry.rs"))?;
        if !index_only {
            test.write_all(fixtures::DISTRIBUTION_REGISTRATION.as_bytes())?;
        }
        test.write_all(fixtures::DISTRIBUTION_INDEX_CONTRACT.as_bytes())?;
        let mut features =
            String::from("mod-scaffold_matrix_localized,rustok-scaffold-matrix-localized/graphql");
        if !index_only {
            for (mode, _, _) in MODES {
                features.push_str(&format!(",mod-scaffold_matrix_{mode}"));
            }
        }
        println!("Running selected distribution registry with defaults disabled");
        let mut args = vec![
            "--locked",
            "-p",
            "rustok-distribution",
            "--no-default-features",
            "--features",
            &features,
            "--test",
            "scaffold_matrix_registry",
        ];
        self.cargo("test", &args)?;
        if std::env::var_os("RUSTOK_SCAFFOLD_TEST_POSTGRES_URL").is_some() {
            args.extend([
                "postgres_localized_owner_replays_into_index",
                "--",
                "--ignored",
                "--exact",
            ]);
            self.cargo("test", &args)?;
        }
        Ok(())
    }

    fn cargo_process(&self, command: &str) -> Command {
        let mut process = Command::new(&self.cargo);
        process
            .current_dir(&self.source)
            .env("SQLX_OFFLINE", "true")
            .env("CARGO_TARGET_DIR", &self.target)
            .arg(command);
        if self.offline {
            process.arg("--offline");
        }
        process
    }

    fn cargo(&self, command: &str, args: &[&str]) -> Result<()> {
        let status = self
            .cargo_process(command)
            .args(args)
            .status()
            .context("Cannot invoke Cargo for the scaffold matrix")?;
        ensure!(
            status.success(),
            "Cargo {command} {} exited with {status}",
            args.join(" ")
        );
        Ok(())
    }

    fn cli_build_process(&self) -> Command {
        let mut process = self.cargo_process("build");
        process
            .env("CARGO_TARGET_DIR", &self.cli_target)
            .args(["-p", "xtask", "--locked"]);
        process
    }

    fn xtask_process(&self, args: &[&str]) -> Command {
        let executable = format!("xtask{}", std::env::consts::EXE_SUFFIX);
        let mut process = Command::new(self.cli_target.join("debug").join(executable));
        process.current_dir(&self.source).args(args);
        process
    }

    fn xtask(&self, args: &[&str]) -> Result<()> {
        let status = self.xtask_process(args).status()?;
        ensure!(
            status.success(),
            "xtask {} exited with {status}",
            args.join(" ")
        );
        Ok(())
    }

    fn unchanged(&self, args: &[&str], marker: &str, success: bool) -> Result<()> {
        let before = copied_source_digest(&self.source)?;
        let output = self.xtask_process(args).output()?;
        let Output {
            status,
            stdout,
            stderr,
        } = output;
        let stdout = String::from_utf8_lossy(&stdout);
        let stderr = String::from_utf8_lossy(&stderr);
        ensure!(
            status.success() == success && (stdout.contains(marker) || stderr.contains(marker)),
            "Unexpected result from xtask {} ({status}): {stderr}",
            args.join(" ")
        );
        ensure!(
            copied_source_digest(&self.source)? == before,
            "xtask {} changed the disposable workspace",
            args.join(" ")
        );
        println!(
            "Verified unchanged workspace after xtask {}",
            args.join(" ")
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposable_cli_build_and_execution_do_not_reuse_shared_target() {
        let matrix = Matrix {
            source: PathBuf::from("disposable/ws"),
            target: PathBuf::from("shared-target"),
            cli_target: PathBuf::from("disposable/cli-target"),
            cargo: OsString::from("cargo"),
            offline: true,
        };
        let build = matrix.cli_build_process();
        let checked_target = |command: &Command| {
            command
                .get_envs()
                .find(|(key, _)| *key == "CARGO_TARGET_DIR")
                .and_then(|(_, value)| value)
                .map(PathBuf::from)
        };
        assert_eq!(checked_target(&build), Some(matrix.cli_target.clone()));
        assert_eq!(
            checked_target(&matrix.cargo_process("test")),
            Some(matrix.target.clone())
        );
        let executable = matrix
            .cli_target
            .join("debug")
            .join(format!("xtask{}", std::env::consts::EXE_SUFFIX));
        assert_eq!(
            matrix
                .xtask_process(&["scaffold", "probe", "--dry-run"])
                .get_program(),
            executable.as_os_str()
        );
    }
}

#[cfg(test)]
mod generated_api_tests {
    use super::*;

    #[test]
    fn generated_postgres_parity_preview_is_one_reviewed_operation() {
        let plan = generated_postgres_parity_preview(false);
        assert_eq!(plan["case"], GENERATED_POSTGRES_PARITY_TEST);
        assert_eq!(plan["positive"], plan["negative"]["command"]);
        assert_eq!(plan["positive"], plan["restored"]);
        assert_eq!(
            plan["positive"],
            serde_json::to_value([DRAFT_CHECK, POSTGRES_PARITY_FLAGS].concat()).unwrap()
        );
        assert!(command(&["--generated-api-postgres-parity-only".into()]).is_err());
    }

    #[test]
    fn generated_draft_report_requires_every_reviewed_case_once() {
        let selected = serde_json::to_value(GENERATED_DRAFT_CASES).unwrap();
        let preview = serde_json::json!({
            "plan": {"commands": ["exact"], "cargo_graphs": [1,2,3,4,5]},
            "selected": selected,
            "fixture": {"features":["graphql","rest"]},
            "selection_sha256": "b".repeat(64),
            "owner_revision_sha256": "a".repeat(64)
        });
        let mut run = preview.clone();
        run["results"] =
            serde_json::json!(GENERATED_DRAFT_CASES.map(
                |(kind, case)| serde_json::json!({"check":kind, "case":case, "status":"passed"})
            ));
        run["totals"] = serde_json::json!({
            "selected":5, "passed":5, "failed":0, "missing":0, "unverified":0
        });
        verify_draft_report(&preview, &run, &GENERATED_DRAFT_CASES).unwrap();
        for change in [
            ("case", serde_json::json!("unreviewed")),
            ("check", serde_json::json!("rest")),
            ("status", serde_json::json!("missing")),
        ] {
            let mut drift = run.clone();
            drift["results"][0][change.0] = change.1;
            assert!(verify_draft_report(&preview, &drift, &GENERATED_DRAFT_CASES).is_err());
        }
        let mut duplicate = run.clone();
        duplicate["results"][1] = duplicate["results"][0].clone();
        assert!(verify_draft_report(&preview, &duplicate, &GENERATED_DRAFT_CASES).is_err());
        run["totals"]["unverified"] = serde_json::json!(1);
        assert!(verify_draft_report(&preview, &run, &GENERATED_DRAFT_CASES).is_err());
    }

    #[test]
    fn generated_api_preview_selects_only_named_target_and_same_negative_command() {
        let online = generated_api_preview(false, false);
        let offline = generated_api_preview(true, false);
        assert_eq!(
            online["operation_cases"],
            serde_json::to_value(GENERATED_DRAFT_CASES).unwrap()
        );
        assert_eq!(
            online["comparison_restored"],
            online["comparison_negative"]["command"]
        );
        assert_eq!(
            online["owner_edit_controls"]["reruns_refused"],
            serde_json::to_value(owner_rerun_commands()).unwrap()
        );
        assert_eq!(
            online["owner_edit_controls"]["unreviewed_refused"],
            serde_json::to_value(owner_unreviewed_commands()).unwrap()
        );
        assert_eq!(owner_rerun_commands().len(), 4);
        assert_eq!(owner_unreviewed_commands().len(), 2);
        assert_eq!(
            online["omission_controls"]["graphql_only_refused"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        assert_eq!(online["positive"], online["negative"]["command"]);
        assert_eq!(offline["positive"], offline["negative"]["command"]);
        assert_eq!(online["external_services"], serde_json::json!([]));
        assert_eq!(
            online["public_positive"],
            serde_json::json!([
                "cargo",
                "test",
                "--locked",
                "-p",
                GENERATED_API_OWNER,
                "--no-default-features",
                "--features",
                "graphql,rest",
                "--test",
                "record",
                GENERATED_PUBLIC_TEST,
                "--",
                "--exact"
            ])
        );
        assert_eq!(
            online["positive"],
            serde_json::json!([
                "cargo",
                "test",
                "--locked",
                "-p",
                GENERATED_API_OWNER,
                "--no-default-features",
                "--features",
                "graphql,rest",
                "--test",
                "record",
                GENERATED_API_TEST,
                "--",
                "--exact"
            ])
        );
        assert_eq!(offline["positive"][2], "--offline");
        assert_eq!(offline["dependency_graph"][2], "--offline");
        assert_eq!(online["postgres_positive"], serde_json::json!([]));
    }

    #[test]
    fn generated_fba_graph_checks_owner_features_not_telemetry_transport() {
        assert!(fba_remote_features_absent(
            "tonic feature \"default\"\nrustok-telemetry feature \"default\""
        ));
        assert!(!fba_remote_features_absent(&format!(
            "{FBA_API_PORTS} feature \"grpc-client\" (*)"
        )));
        assert!(!fba_remote_features_absent(&format!(
            "{FBA_API_PORTS} feature \"grpc-server\""
        )));
        assert!(!fba_remote_features_absent(&format!(
            "{GENERATED_FBA_API_OWNER} feature \"service\""
        )));
    }

    #[test]
    fn generated_fba_api_preview_selects_named_embedded_graphql_cases() {
        let plan = generated_fba_api_preview(false, true);
        assert_eq!(plan["positive"], plan["negative"]["command"]);
        assert_eq!(plan["positive"], plan["authoring_negative"]["command"]);
        assert_eq!(
            plan["dependency_graph"],
            serde_json::json!(preview_cargo(
                false,
                "tree",
                &api_tree_args(GENERATED_FBA_API_OWNER, "graphql")
            ))
        );
        assert_eq!(
            plan["authoring_negative"]["expected_failure"],
            FBA_AUTHORING_FAILURE
        );
        assert!(include_str!("fba/admin_gateway.rs.in").contains(FBA_AUTHORING_MARKER));
        assert!(include_str!("fba/admin_api_tests.rs.in").contains(FBA_AUTHORING_FAILURE));
        assert_eq!(
            plan["feature_graph"],
            serde_json::json!(preview_cargo(false, "tree", FBA_API_FEATURE_ARGS))
        );
        assert_eq!(
            plan["positive"],
            serde_json::json!([
                "cargo",
                "test",
                "--locked",
                "-p",
                GENERATED_FBA_API_OWNER,
                "--no-default-features",
                "--features",
                "graphql",
                "--test",
                "fba_graphql",
                GENERATED_FBA_API_TEST,
                "--",
                "--exact"
            ])
        );
        assert_eq!(
            plan["postgres_positive"],
            serde_json::json!([[
                "cargo",
                "test",
                "--locked",
                "-p",
                GENERATED_FBA_API_OWNER,
                "--no-default-features",
                "--features",
                "graphql",
                "--test",
                "fba_graphql",
                GENERATED_FBA_POSTGRES_TEST,
                "--",
                "--exact",
                "--ignored"
            ]])
        );
        assert_eq!(
            generated_fba_api_preview(true, false)["postgres_positive"],
            serde_json::json!([])
        );
        assert_eq!(
            generated_fba_api_preview(true, false)["external_services"],
            serde_json::json!([])
        );
    }

    #[test]
    fn generated_api_postgres_preview_selects_only_explicit_ignored_cases() {
        let plan = generated_api_preview(true, true);
        assert_eq!(plan["positive"], plan["negative"]["command"]);
        let commands = plan["postgres_positive"].as_array().unwrap();
        assert_eq!(commands.len(), 2);
        for (command, case) in commands.iter().zip([
            GENERATED_POSTGRES_ADMIN_TEST,
            GENERATED_POSTGRES_PUBLIC_TEST,
        ]) {
            assert_eq!(
                command,
                &serde_json::json!([
                    "cargo",
                    "test",
                    "--offline",
                    "--locked",
                    "-p",
                    GENERATED_API_OWNER,
                    "--no-default-features",
                    "--features",
                    "graphql,rest",
                    "--test",
                    "record",
                    case,
                    "--",
                    "--exact",
                    "--ignored"
                ])
            );
        }
        assert_eq!(plan["external_services"].as_array().unwrap().len(), 1);
        assert!(
            plan["external_services"][0]
                .as_str()
                .unwrap()
                .contains(GENERATED_POSTGRES_URL)
        );
        assert_eq!(plan["providers"].as_array().unwrap().len(), 5);
    }
}
