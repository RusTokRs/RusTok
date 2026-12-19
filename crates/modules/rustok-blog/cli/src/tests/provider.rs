use rustok_cli_core::{CliCoreError, CommandRequest};
use rustok_runtime::RuntimeComposition;

use crate::command_provider;

#[test]
fn provider_describes_blog_commands() {
    let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
    let provider = command_provider(&runtime);
    let commands = provider.commands();

    assert_eq!(commands.len(), 3);
    assert_eq!(commands[0].namespace, "blog");
    assert_eq!(commands[0].name, "publish-scheduled");
    assert!(commands[0].supports_dry_run);

    assert_eq!(commands[1].namespace, "blog");
    assert_eq!(commands[1].name, "cleanup-tokens");
    assert!(commands[1].supports_dry_run);

    assert_eq!(commands[2].namespace, "blog");
    assert_eq!(commands[2].name, "reconcile-comment-counts");
    assert!(commands[2].supports_dry_run);
}

#[tokio::test]
async fn provider_dispatches_commands_and_preserves_typed_failures() {
    let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
    let provider = command_provider(&runtime);

    for name in [
        "publish-scheduled",
        "cleanup-tokens",
        "reconcile-comment-counts",
    ] {
        let request = CommandRequest {
            namespace: "blog".to_string(),
            name: name.to_string(),
            args: serde_json::json!({}),
            dry_run: true,
        };
        let error = provider.execute(request).await.unwrap_err();
        match error {
            CliCoreError::InvalidInput { message } => {
                assert_eq!(
                    message,
                    format!("blog {name} expects normalized command options")
                );
            }
            other => panic!("expected input error for {name}, got {other:?}"),
        }

        let options = if name == "reconcile-comment-counts" {
            serde_json::json!({
                "tenant_id": "11111111-2222-3333-4444-555555555555"
            })
        } else {
            serde_json::json!({})
        };
        let request = CommandRequest {
            namespace: "blog".to_string(),
            name: name.to_string(),
            args: serde_json::json!({ "options": options }),
            dry_run: true,
        };
        let error = provider.execute(request).await.unwrap_err();
        match error {
            CliCoreError::CommandFailed { message } => {
                assert!(message.starts_with("blog CLI requires a database runtime:"));
            }
            other => panic!("expected runtime error for {name}, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn ambiguous_uuid_options_fail_before_runtime_admission() {
    let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
    let provider = command_provider(&runtime);
    let tenant = "11111111-2222-3333-4444-555555555555";
    let other = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

    for name in [
        "publish-scheduled",
        "cleanup-tokens",
        "reconcile-comment-counts",
    ] {
        for alias in [
            serde_json::json!(other),
            serde_json::json!(null),
            serde_json::json!("invalid"),
            serde_json::json!("00000000-0000-0000-0000-000000000000"),
        ] {
            let request = CommandRequest {
                namespace: "blog".into(),
                name: name.into(),
                args: serde_json::json!({"options": {"tenant_id": tenant, "tenant-id": alias}}),
                dry_run: false,
            };
            assert!(matches!(
                provider.execute(request).await,
                Err(CliCoreError::InvalidInput { .. })
            ));
        }
    }

    let request = CommandRequest {
        namespace: "blog".into(),
        name: "reconcile-comment-counts".into(),
        args: serde_json::json!({"options": {
            "tenant_id": tenant, "after_post_id": tenant, "after-post-id": other
        }}),
        dry_run: false,
    };
    assert!(matches!(
        provider.execute(request).await,
        Err(CliCoreError::InvalidInput { .. })
    ));

    // Identical UUIDs (including case/whitespace differences) are unambiguous.
    let request = CommandRequest {
        namespace: "blog".into(),
        name: "reconcile-comment-counts".into(),
        args: serde_json::json!({"options": {
            "tenant_id": tenant, "tenant-id": format!(" {tenant} "),
            "after_post_id": other, "after-post-id": other.to_uppercase()
        }}),
        dry_run: false,
    };
    assert!(matches!(
        provider.execute(request).await,
        Err(CliCoreError::CommandFailed { .. })
    ));
}
