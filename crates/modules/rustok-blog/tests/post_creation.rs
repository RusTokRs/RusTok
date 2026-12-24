#[path = "support/postgres.rs"]
mod postgres_support;
mod support;
#[path = "support/transport.rs"]
mod transport;

use async_graphql::{EmptySubscription, Request, Schema};
use axum::http::StatusCode;
use rustok_api::{AuthContext, RichTextDocument};
use rustok_blog::{BlogMutation, BlogQuery};
use sea_orm::{ConnectionTrait, Statement};
use serde_json::{Value, json};
use transport::{Fixture, fixture, fixture_on, http, request_context, router};
use uuid::Uuid;

#[tokio::test]
async fn rest_creation_replays_the_original_id_and_refuses_changed_input() {
    let (db, bus, tenant, mut auth) = fixture().await;
    auth.permissions = vec![rustok_api::Permission::BLOG_POSTS_CREATE];
    let app = router(db.clone(), bus, tenant, Some(auth));
    let mut input = json!({
        "command_id": Uuid::new_v4(), "locale": "en", "title": "REST creation",
        "content": RichTextDocument::single_paragraph("Body"), "publish": false, "tags": []
    });
    let first = http(
        app.clone(),
        "POST",
        "/api/blog/posts",
        input.clone(),
        StatusCode::CREATED,
    )
    .await
    .check()
    .json::<Uuid>()
    .unwrap();
    assert!(!first.is_nil());
    let replay = http(
        app.clone(),
        "POST",
        "/api/blog/posts",
        input.clone(),
        StatusCode::CREATED,
    )
    .await
    .check()
    .json::<Uuid>()
    .unwrap();
    assert_eq!(replay, first);
    input["title"] = json!("Different input");
    http(
        app.clone(),
        "POST",
        "/api/blog/posts",
        input.clone(),
        StatusCode::CONFLICT,
    )
    .await
    .check()
    .json::<rustok_web::ErrorBody>()
    .unwrap();
    input.as_object_mut().unwrap().remove("command_id");
    let invalid = http(
        app,
        "POST",
        "/api/blog/posts",
        input,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    assert!(!invalid.check().text("text/plain").unwrap().is_empty());
    let counts = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT (SELECT COUNT(*) FROM blog_posts) AS posts, \
         (SELECT COUNT(*) FROM sys_events) AS events",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(counts.try_get::<i64>("", "posts").unwrap(), 1);
    assert_eq!(counts.try_get::<i64>("", "events").unwrap(), 1);
}

#[tokio::test]
async fn graphql_creation_replays_acknowledgement_and_marks_durable_rejections() {
    graphql_creation_contract(fixture().await).await;
}

async fn graphql_creation_contract((db, bus, tenant, auth): Fixture) {
    let schema = Schema::build(BlogQuery, BlogMutation, EmptySubscription)
        .data(db.clone())
        .data(bus)
        .finish();
    let mut input = json!({
        "commandId": Uuid::new_v4(), "locale": "en", "title": "Replayable creation",
        "content": RichTextDocument::single_paragraph("Body"), "publish": false, "tags": []
    });
    let request = |input: Value, auth: AuthContext| {
        Request::new("mutation($input: CreatePostInput!) { createPost(input: $input) }")
            .variables(async_graphql::Variables::from_json(json!({"input": input})))
            .data(tenant.clone())
            .data(request_context(&tenant, &auth))
            .data(auth)
    };
    let mut creator = auth;
    creator.permissions = vec![rustok_api::Permission::BLOG_POSTS_CREATE];
    let first = schema
        .execute(request(input.clone(), creator.clone()))
        .await;
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    let replay = schema
        .execute(request(input.clone(), creator.clone()))
        .await;
    assert!(replay.errors.is_empty(), "{:?}", replay.errors);
    assert_eq!(replay.data, first.data);
    let count = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT COUNT(*) AS count FROM blog_posts",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "count")
        .unwrap();
    assert_eq!(count, 1);
    let mut denied = creator.clone();
    denied.permissions.clear();
    let denied = schema.execute(request(input.clone(), denied)).await;
    assert!(!denied.errors.is_empty());
    assert!(denied.errors.iter().all(|error| {
        error
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get("outcome"))
            .is_none()
    }));
    let mut missing_command = input.clone();
    missing_command.as_object_mut().unwrap().remove("commandId");
    let missing = schema
        .execute(request(missing_command, creator.clone()))
        .await;
    assert!(!missing.errors.is_empty());
    assert!(missing.errors.iter().all(|error| {
        error
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get("outcome"))
            .is_none()
    }));
    input["commandId"] = json!(Uuid::new_v4());
    input["title"] = json!("");
    let rejected = schema
        .execute(request(input.clone(), creator.clone()))
        .await;
    assert_eq!(rejected.errors.len(), 1, "{:?}", rejected.errors);
    assert_eq!(
        rejected.errors[0]
            .extensions
            .as_ref()
            .unwrap()
            .get("outcome"),
        Some(&async_graphql::Value::from("rejected"))
    );
    let replay = schema.execute(request(input, creator)).await;
    assert_eq!(replay.errors, rejected.errors);
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn postgres_graphql_creation_contract() {
    use rustok_test_utils::db::{
        connect_postgres, create_postgres_database, drop_postgres_database_if_exists,
        postgres_database_url, unique_postgres_database_name,
    };
    let control_url = postgres_support::postgres_database_url().unwrap();
    let control = connect_postgres(&control_url).await.unwrap();
    let name = unique_postgres_database_name("blog_creation_transport");
    create_postgres_database(&control, &name).await.unwrap();
    let url = postgres_database_url(&control_url, &name);
    let result = tokio::spawn(async move {
        graphql_creation_contract(fixture_on(connect_postgres(&url).await.unwrap()).await).await;
    })
    .await;
    drop_postgres_database_if_exists(&control, &name)
        .await
        .unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error.into_panic());
    }
}

#[tokio::test]
async fn selected_channel_writer_reaches_rest_and_graphql_creation() {
    let (db, bus, tenant, auth) = fixture().await;
    rustok_channel::ChannelService::new(db.clone())
        .create_channel(rustok_channel::CreateChannelInput {
            tenant_id: tenant.id,
            slug: "web".into(),
            name: "Web".into(),
            settings: None,
        })
        .await
        .unwrap();

    let rest_input = json!({
        "command_id": Uuid::new_v4(), "locale": "en", "title":"Scoped REST",
        "content": RichTextDocument::single_paragraph("Body"), "publish": false,
        "tags": [], "channel_slugs": ["web"]
    });
    let absent = router(db.clone(), bus.clone(), tenant.clone(), Some(auth.clone()));
    let unavailable = http(
        absent,
        "POST",
        "/api/blog/posts",
        rest_input.clone(),
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await
    .check()
    .json::<rustok_web::ErrorBody>()
    .unwrap();
    assert_eq!(unavailable.code, "blog.channel_write_provider_unavailable");
    let selected = transport::router_with_channel(
        db.clone(),
        bus.clone(),
        tenant.clone(),
        Some(auth.clone()),
        true,
    );
    let created = http(
        selected,
        "POST",
        "/api/blog/posts",
        rest_input,
        StatusCode::CREATED,
    )
    .await
    .check()
    .json::<Uuid>()
    .unwrap();
    assert!(!created.is_nil());

    let input = json!({
        "commandId": Uuid::new_v4(), "locale": "en", "title":"Scoped GraphQL",
        "content": RichTextDocument::single_paragraph("Body"), "publish": false,
        "tags": [], "channelSlugs": ["web"]
    });
    let query = || {
        Request::new("mutation($input: CreatePostInput!) { createPost(input: $input) }")
            .variables(async_graphql::Variables::from_json(
                json!({"input": input.clone()}),
            ))
            .data(tenant.clone())
            .data(request_context(&tenant, &auth))
            .data(auth.clone())
    };
    let unattached = Schema::build(BlogQuery, BlogMutation, EmptySubscription)
        .data(db.clone())
        .data(bus.clone())
        .finish();
    let error = unattached.execute(query()).await;
    assert_eq!(error.errors.len(), 1);
    assert_eq!(
        error.errors[0].extensions.as_ref().unwrap().get("code"),
        Some(&async_graphql::Value::from(
            "blog.channel_write_provider_unavailable"
        ))
    );
    assert!(
        error.errors[0]
            .extensions
            .as_ref()
            .unwrap()
            .get("outcome")
            .is_none()
    );

    let host = rustok_api::HostRuntimeContext::new(db.clone())
        .with_shared_value(rustok_channel::ports::in_process_active_selection_port(
            db.clone(),
        ))
        .with_shared_value(rustok_channel::ports::in_process_channel_write_reference_port());
    let data = rustok_blog::graphql::attach_schema_data(
        &rustok_api::graphql::GraphqlRuntimeInputs::new(host),
    )
    .unwrap();
    let attached = Schema::build(BlogQuery, BlogMutation, EmptySubscription)
        .data(db.clone())
        .data(bus)
        .data(data)
        .finish();
    let success = attached.execute(query()).await;
    assert!(success.errors.is_empty(), "{:?}", success.errors);
    let count = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT COUNT(*) AS count FROM blog_post_channel_visibility WHERE channel_slug = 'web'",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "count")
        .unwrap();
    assert_eq!(count, 2);
}
