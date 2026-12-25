// Integration tests compile as a separate consumer crate. This deliberately
// uses a private schema and request type that no stock module registers.
#[tokio::test]
async fn independent_consumer_supplies_its_own_schema_requests_and_expectations() {
    use rustok_test_utils::{
        calls::ExpectedCalls, db::with_rollback, fixtures::TenantFixture, response::ResponseCheck,
        setup_test_db,
    };
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
    use uuid::Uuid;

    #[derive(PartialEq, Eq)]
    struct ObservationRequest {
        tenant: Uuid,
        instrument: String,
        exposure_seconds: u32,
    }

    let tenant = TenantFixture::new().build();
    let request = ObservationRequest {
        tenant: tenant.id,
        instrument: "telescope-a".into(),
        exposure_seconds: 120,
    };
    let observation = Uuid::new_v4();
    let expected = ExpectedCalls::new("observatory schedule", [(request, observation)]);
    let returned = expected
        .recorder()
        .take(&ObservationRequest {
            tenant: tenant.id,
            instrument: "telescope-a".into(),
            exposure_seconds: 120,
        })
        .unwrap();
    expected.finish().unwrap();
    assert_eq!(observation, returned);

    let db = setup_test_db().await;
    let independent = setup_test_db().await;
    db.execute_unprepared(
        "CREATE TABLE observations (id TEXT PRIMARY KEY, duration INTEGER NOT NULL)",
    )
    .await
    .unwrap();
    with_rollback(&db, async |txn| {
        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO observations (id, duration) VALUES (?, ?)",
            [returned.to_string().into(), 120_i32.into()],
        ))
        .await
        .unwrap();
        let row = txn
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT duration FROM observations".to_owned(),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i32>("", "duration").unwrap(), 120);
    })
    .await;
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            "SELECT COUNT(*) AS total FROM observations".to_owned(),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "total").unwrap(), 0);
    assert!(
        independent
            .execute_unprepared("SELECT * FROM observations")
            .await
            .is_err()
    );

    let payload = serde_json::to_vec(&serde_json::json!({"observation": returned})).unwrap();
    let response = ResponseCheck::new(
        "observatory receipt",
        201,
        201,
        Some("application/json"),
        Ok::<_, ()>(payload.as_slice()),
        1024,
    )
    .unwrap();
    assert_eq!(
        response.json_at::<Uuid>("/observation").unwrap(),
        observation
    );
    assert!(response.json_at::<u32>("/observation").is_err());
}
