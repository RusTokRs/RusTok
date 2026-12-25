use rustok_cli_core::{CliCoreError, CommandRequest};
use rustok_modules_cli::command_provider;
use rustok_runtime::RuntimeComposition;
use uuid::Uuid;

#[tokio::test]
async fn diagnostic_cli_reads_bounded_owner_page_and_exact_request_without_payload() {
    use sea_orm::{ConnectionTrait, Database};
    use sea_orm_migration::prelude::SchemaManager;
    let database = Database::connect("sqlite::memory:").await.unwrap();
    let manager = SchemaManager::new(&database);
    let mut count = 0;
    for migration in rustok_modules::migrations::migrations() {
        if matches!(
            migration.name(),
            "m20260716_000012_module_build_requests"
                | "m20260822_000044_module_build_execution_claims"
                | "m20261224_000352_module_build_execution_fence"
                | "m20261225_000353_module_build_settlement"
        ) {
            migration.up(&manager).await.unwrap();
            count += 1;
        }
    }
    assert_eq!(count, 4);
    let tenant = Uuid::new_v4();
    let first = Uuid::from_u128(10);
    let second = Uuid::from_u128(20);
    for request in [second, first] {
        // Deliberately invalid payload: diagnostic output must expose
        // invalid evidence, not this private request data.
        database.execute_unprepared(&format!(
            r#"INSERT INTO module_build_requests (request_id,tenant_id,project_id,idempotency_key,request_hash,request,attempt,revision,status,created_at)
             VALUES ('{request}','{tenant}','sample','{request}','sha256:{}','{{"secret":"private-payload"}}',1,1,'queued',CURRENT_TIMESTAMP)"#,
            "a".repeat(64),
        )).await.unwrap();
    }
    let runtime = RuntimeComposition::from_database(database.clone(), serde_json::Value::Null);
    let provider = command_provider(&runtime);
    let make = |options| {
        CommandRequest::new(
            "module",
            "build-obligations",
            serde_json::json!({"options":options,"positionals":[]}),
            false,
        )
    };
    let page = provider
        .execute(make(serde_json::json!({"limit":"1"})))
        .await
        .unwrap();
    assert!(page.is_success());
    assert_eq!(page.data["diagnostic_only"], true);
    assert_eq!(
        page.data["page"]["entries"][0]["request_id"],
        first.to_string()
    );
    assert_eq!(page.data["page"]["entries"][0]["state"], "invalid_evidence");
    assert_eq!(
        page.data["page"]["next_after_request_id"],
        first.to_string()
    );
    assert!(!page.data.to_string().contains("private-payload"));
    let next = provider
        .execute(make(
            serde_json::json!({"limit":"1","after_request_id":first}),
        ))
        .await
        .unwrap();
    assert_eq!(
        next.data["page"]["entries"][0]["request_id"],
        second.to_string()
    );
    assert!(next.data["page"]["next_after_request_id"].is_null());
    let found = provider
        .execute(make(
            serde_json::json!({"tenant_id":tenant,"request_id":second}),
        ))
        .await
        .unwrap();
    assert_eq!(found.data["obligation"]["request_id"], second.to_string());
    assert!(found.data["obligation"]["execution_fence_digest"].is_null());
    assert!(!found.data.to_string().contains("private-payload"));
    assert!(
        provider
            .execute(make(
                serde_json::json!({"tenant_id":Uuid::new_v4(),"request_id":second})
            ))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn diagnostic_cli_refuses_ambiguous_selectors_bad_limits_and_missing_database() {
    let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
    let provider = command_provider(&runtime);
    for options in [
        serde_json::json!({"limit":"0"}),
        serde_json::json!({"limit":"4097"}),
        serde_json::json!({"limit":true}),
        serde_json::json!({"after_request_id":Uuid::nil()}),
        serde_json::json!({"request_id":Uuid::new_v4()}),
        serde_json::json!({"tenant_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"limit":"1"}),
        serde_json::json!({"force":"true"}),
    ] {
        let request = CommandRequest::new(
            "module",
            "build-obligations",
            serde_json::json!({"options":options,"positionals":[]}),
            false,
        );
        assert!(matches!(
            provider.execute(request).await,
            Err(CliCoreError::InvalidInput { .. })
        ));
    }
    let valid = CommandRequest::new(
        "module",
        "build-obligations",
        serde_json::json!({"options":{},"positionals":[]}),
        false,
    );
    assert!(matches!(
        provider.execute(valid).await,
        Err(CliCoreError::CommandFailed { .. })
    ));
}
