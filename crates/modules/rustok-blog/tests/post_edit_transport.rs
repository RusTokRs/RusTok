mod support;
#[path = "support/transport.rs"]
mod transport;

use async_graphql::{EmptySubscription, Request, Schema};
use axum::http::StatusCode;
use rustok_api::{AuthContext, RichTextDocument};
use rustok_blog::{BlogMutation, BlogQuery};
use sea_orm::{ConnectionTrait, Statement};
use serde_json::{Value, json};
use transport::{fixture, http, request_context, router};
use uuid::Uuid;

#[tokio::test]
async fn rest_edit_requires_identity_and_replays_exact_patch() {
    let (db, bus, tenant, auth) = fixture().await;
    let app = router(db.clone(), bus, tenant, Some(auth));
    let (status, created) = http(
        app.clone(),
        "POST",
        "/api/blog/posts",
        json!({
            "command_id": Uuid::new_v4(), "locale": "en", "title": "Original",
            "content": RichTextDocument::single_paragraph("Body"), "publish": false, "tags": [],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let path = format!("/api/blog/posts/{}", created.as_str().unwrap());
    let mut patch = json!({
        "command_id": Uuid::new_v4(), "version": 1, "locale": "en",
        "title": "Edited", "excerpt": null,
    });
    for _ in 0..2 {
        let (status, response) = http(app.clone(), "PUT", &path, patch.clone()).await;
        assert_eq!(status, StatusCode::OK, "{response}");
    }
    patch["title"] = json!("Rebound");
    assert_eq!(
        http(app.clone(), "PUT", &path, patch.clone()).await.0,
        StatusCode::CONFLICT
    );
    patch.as_object_mut().unwrap().remove("command_id");
    assert_eq!(
        http(app, "PUT", &path, patch).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT version, (SELECT COUNT(*) FROM sys_events) AS events FROM blog_posts",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i32>("", "version").unwrap(), 2);
    assert_eq!(row.try_get::<i64>("", "events").unwrap(), 2);
}

#[tokio::test]
async fn graphql_edit_replays_and_distinguishes_durable_rejection_from_unconfirmed_errors() {
    let (db, bus, tenant, auth) = fixture().await;
    let schema = Schema::build(BlogQuery, BlogMutation, EmptySubscription)
        .data(db.clone())
        .data(bus)
        .finish();
    let context = |request: Request, actor: AuthContext| {
        request
            .data(tenant.clone())
            .data(request_context(&tenant, &actor))
            .data(actor)
    };
    let created = schema.execute(context(
        Request::new("mutation($input: CreatePostInput!) { createPost(input: $input) }")
            .variables(async_graphql::Variables::from_json(json!({"input": {
                "commandId": Uuid::new_v4(), "locale": "en", "title": "Original",
                "content": RichTextDocument::single_paragraph("Body"), "publish": false, "tags": [],
            }}))), auth.clone(),
    )).await;
    assert!(created.errors.is_empty(), "{:?}", created.errors);
    let id = created.data.into_json().unwrap()["createPost"].clone();
    let execute = |input: Value, actor: AuthContext| {
        context(Request::new("mutation($id: UUID!, $input: UpdatePostInput!) { updatePost(id: $id, input: $input) }")
            .variables(async_graphql::Variables::from_json(json!({"id": id, "input": input}))), actor)
    };
    let mut writer = auth;
    writer.permissions = vec![rustok_api::Permission::BLOG_POSTS_UPDATE];
    let mut patch =
        json!({"commandId": Uuid::new_v4(), "version": 1, "locale": "en", "title": "Edited"});
    for _ in 0..2 {
        let result = schema.execute(execute(patch.clone(), writer.clone())).await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(result.data.into_json().unwrap()["updatePost"], json!(true));
    }
    let mut denied = writer.clone();
    denied.permissions.clear();
    let result = schema.execute(execute(patch.clone(), denied)).await;
    assert!(!result.errors.is_empty());
    assert!(result.errors.iter().all(|error| {
        error
            .extensions
            .as_ref()
            .and_then(|ext| ext.get("outcome"))
            .is_none()
    }));
    let mut missing = patch.clone();
    missing.as_object_mut().unwrap().remove("commandId");
    assert!(
        !schema
            .execute(execute(missing, writer.clone()))
            .await
            .errors
            .is_empty()
    );
    patch["commandId"] = json!(Uuid::new_v4());
    let first = schema.execute(execute(patch.clone(), writer.clone())).await;
    assert_eq!(first.errors.len(), 1);
    assert_eq!(
        first.errors[0].extensions.as_ref().unwrap().get("outcome"),
        Some(&async_graphql::Value::from("rejected"))
    );
    let again = schema.execute(execute(patch, writer)).await;
    assert_eq!(first.errors, again.errors);
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT version, (SELECT COUNT(*) FROM sys_events) AS events FROM blog_posts",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i32>("", "version").unwrap(), 2);
    assert_eq!(row.try_get::<i64>("", "events").unwrap(), 2);
}
