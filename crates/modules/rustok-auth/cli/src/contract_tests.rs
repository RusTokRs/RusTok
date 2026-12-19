#[test]
fn crate_api_defines_minimal_contract_sections() {
    let api = include_str!("../CRATE_API.md");
    for marker in [
        "## Platform Capability Bindings",
        "## Domain Collaborations",
        "## Minimum Contract Set",
        "### Input DTOs/Commands",
        "### Domain Invariants",
        "### Events / Outbox Side Effects",
        "### Errors / Failure Codes",
    ] {
        assert!(
            api.contains(marker),
            "CRATE_API.md must contain section: {marker}"
        );
    }
}

#[test]
fn auth_cli_command_provider_descriptors() {
    use crate::AuthCommandProvider;
    use rustok_cli_core::CommandProvider;
    use rustok_runtime::RuntimeComposition;

    let provider = AuthCommandProvider {
        runtime: RuntimeComposition::without_database(serde_json::json!({})),
    };
    let commands = provider.commands();
    assert_eq!(commands.len(), 7);
    assert_eq!(commands[0].namespace, "oauth");
    assert_eq!(commands[0].name, "create-app");
    assert_eq!(commands[1].namespace, "auth");
    assert_eq!(commands[1].name, "sessions-cleanup");
    assert_eq!(commands[2].namespace, "auth");
    assert_eq!(commands[2].name, "jwt-authority-init");
    assert_eq!(commands[3].namespace, "auth");
    assert_eq!(commands[3].name, "jwt-witness-init");
    assert_eq!(commands[4].namespace, "auth");
    assert_eq!(commands[4].name, "jwt-witness-recover");
    assert_eq!(commands[5].namespace, "auth");
    assert_eq!(commands[5].name, "jwt-revoke");
    assert_eq!(commands[6].namespace, "auth");
    assert_eq!(commands[6].name, "recovery-email-reconcile");
}

#[tokio::test]
async fn session_cleanup_dry_run_is_rejected_before_database_access() {
    use crate::AuthCommandProvider;
    use rustok_cli_core::{CliCoreError, CommandProvider, CommandRequest};
    use rustok_runtime::RuntimeComposition;

    let provider = AuthCommandProvider {
        runtime: RuntimeComposition::without_database(serde_json::json!({})),
    };
    let result = provider
        .execute(CommandRequest::new(
            "auth",
            "sessions-cleanup",
            serde_json::json!({}),
            true,
        ))
        .await;
    assert!(matches!(
        result,
        Err(CliCoreError::DryRunNotSupported { .. })
    ));
}

#[test]
fn recovery_reconciliation_requires_exact_evidence_and_explicit_confirmation() {
    let id = uuid::Uuid::new_v4().to_string();
    let good = serde_json::json!({"options":{
        "tenant_id": &id, "intent_id": &id, "ordinal": "1",
        "operator_id": &id, "evidence_id": &id,
        "decision": "smtp-accepted", "confirm": true
    }});
    assert!(crate::recovery_reconciliation_options(&good).is_ok());
    for (key, value) in [
        ("ordinal", serde_json::json!("0")),
        ("decision", serde_json::json!("resend")),
        ("confirm", serde_json::json!(false)),
        ("evidence_id", serde_json::json!("provider transcript")),
        (
            "operator_id",
            serde_json::json!(uuid::Uuid::nil().to_string()),
        ),
    ] {
        let mut bad = good.clone();
        bad["options"][key] = value;
        assert!(crate::recovery_reconciliation_options(&bad).is_err());
    }
    let mut no_accept = good.clone();
    no_accept["options"]["decision"] = serde_json::json!("smtp-not-accepted");
    assert!(crate::recovery_reconciliation_options(&no_accept).is_err());
    no_accept["options"]["sender_quiesced"] = serde_json::json!(true);
    assert!(crate::recovery_reconciliation_options(&no_accept).is_ok());
    no_accept["options"]["recipient"] = serde_json::json!("not-permitted");
    assert!(crate::recovery_reconciliation_options(&no_accept).is_err());
}

#[tokio::test]
async fn recovery_reconciliation_dry_run_is_refused_before_database_access() {
    use crate::AuthCommandProvider;
    use rustok_cli_core::{CliCoreError, CommandProvider, CommandRequest};
    use rustok_runtime::RuntimeComposition;
    let provider = AuthCommandProvider {
        runtime: RuntimeComposition::without_database(serde_json::Value::Null),
    };
    let result = provider
        .execute(CommandRequest::new(
            "auth",
            "recovery-email-reconcile",
            serde_json::json!({}),
            true,
        ))
        .await;
    assert!(matches!(
        result,
        Err(CliCoreError::DryRunNotSupported { .. })
    ));
}
