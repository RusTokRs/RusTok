const ADAPTER: &str = include_str!("../../src/admin_http.rs");
const SNAPSHOT: &str = include_str!("../../src/admin_http/snapshot.rs");

fn section<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
    let (_, rest) = source.split_once(start).expect(start);
    rest.split_once(end).map_or(rest, |(body, _)| body)
}

#[test]
fn native_index_endpoints_use_the_same_request_tenant_boundary() {
    let auth = section(
        ADAPTER,
        "fn validate_request_scope",
        "fn authorize_bootstrap",
    );
    for marker in [
        "auth.tenant_id.is_nil()",
        "tenant.id.is_nil()",
        "auth.user_id.is_nil()",
        "auth.tenant_id != tenant.id",
    ] {
        assert!(auth.contains(marker), "missing tenant guard: {marker}");
    }

    let bootstrap = section(
        ADAPTER,
        "pub async fn fetch_bootstrap",
        "pub async fn trigger_replay",
    );
    let tenant_guard = bootstrap
        .find("validate_request_scope(auth, &tenant)?")
        .unwrap();
    let read_permission = bootstrap.find("authorize_bootstrap(auth)?").unwrap();
    let read_snapshot = bootstrap
        .find("snapshot::read(host, tenant, can_manage)")
        .unwrap();
    assert!(tenant_guard < read_permission && read_permission < read_snapshot);

    let operator = section(ADAPTER, "fn operator_context", "fn operator_error");
    assert!(
        operator
            .find("validate_request_scope(auth, tenant)?")
            .unwrap()
            < operator.find("authorize_operator(auth, tenant)?").unwrap()
    );
    let authority = section(ADAPTER, "fn authorize_operator", "fn replay_runtime");
    assert!(authority.contains(
        "auth.tenant_id,
        auth.user_id,
        &auth.permissions,"
    ));
    for endpoint in ["trigger_replay", "cancel_job", "retry_job"] {
        assert!(
            section(
                ADAPTER,
                &format!("pub async fn {endpoint}"),
                "pub async fn "
            )
            .contains("operator_context(host, auth, &tenant)?")
        );
    }
}

#[test]
fn native_job_commands_and_snapshot_queries_keep_the_tenant_bound() {
    let job_id_parser = section(ADAPTER, "fn exact_job_id", "pub async fn ");
    assert!(job_id_parser.contains("!id.is_nil()"));
    assert_eq!(ADAPTER.matches("exact_job_id(&input.job_id)?").count(), 2);
    assert!(ADAPTER.contains("cancel_operator_replay(authority, job_id)"));
    assert!(ADAPTER.contains("requeue_operator_replay(authority, job_id, reason)"));
    assert!(ADAPTER.contains("requeue_operator_reconciliation(authority, job_id, reason)"));
    for table in [
        "index_schemas",
        "index_inbox",
        "index_jobs",
        "index_job_recovery_audits",
    ] {
        assert!(SNAPSHOT.contains(&format!("FROM {table} WHERE tenant_id = $1")));
    }
}
