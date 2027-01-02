#[path = "support/parity.rs"]
pub mod parity;
#[path = "support/postgres.rs"]
mod postgres_support;
mod support;
#[path = "support/transport.rs"]
mod transport;

use async_graphql::{EmptySubscription, Request, Schema};
use axum::http::StatusCode;
use parity::{Api, BOTH, Client, draft};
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
    use rustok_test_utils::{
        postgres_fixture::with_postgres_database, unique_postgres_database_name,
    };

    let admin_url = postgres_support::postgres_database_url().unwrap();
    let name = unique_postgres_database_name("blog_creation_transport");
    with_postgres_database(&admin_url, &name, |database| async move {
        graphql_creation_contract(fixture_on(database.connection()).await).await;
        Ok::<(), std::convert::Infallible>(())
    })
    .await
    .unwrap();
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

#[tokio::test]
async fn create_post_parity() {
    assert_eq!(
        check_replay(Api::Rest, Api::Rest).await,
        check_replay(Api::Graphql, Api::Graphql).await,
        "independent draft effects"
    );
}

#[tokio::test]
async fn create_post_rest_to_graphql() {
    check_replay(Api::Rest, Api::Graphql).await;
}

#[tokio::test]
async fn create_post_graphql_to_rest() {
    check_replay(Api::Graphql, Api::Rest).await;
}

async fn check_replay(writer: Api, reader: Api) -> Vec<(i64, i64, i64)> {
    let mut effects = Vec::new();
    let client = Client::from(fixture().await);
    let command = Uuid::new_v4();
    let input = draft(command);
    // The observer checks the first commit. Recovery receives only the original input.
    let original = client.create(writer, &input).await.unwrap();
    client.assert_effects(original, 1, 1).await;
    let id = client.create(reader, &input).await.unwrap();
    assert_eq!(id, original);
    client.receipt(command, None, "completed", json!(id)).await;
    for locale in ["en", "fr"] {
        client
            .assert_draft(reader, id, locale, 1, "Original", Some("Intro"))
            .await;
    }
    let mut changed = input.clone();
    changed["title"] = json!("Different");
    client
        .create(reader, &changed)
        .await
        .unwrap_err()
        .check(reader, 409, false);
    client.assert_effects(id, 1, 1).await;
    effects.push(client.counts().await);
    effects
}

#[tokio::test]
async fn creation_validation_distinguishes_admission_from_durable_refusal() {
    for writer in BOTH {
        let client = Client::from(fixture().await);
        let mut missing = draft(Uuid::nil());
        client
            .create(writer, &missing)
            .await
            .unwrap_err()
            .check(writer, 400, false);
        missing.as_object_mut().unwrap().remove("command_id");
        client
            .create(writer, &missing)
            .await
            .unwrap_err()
            .check(writer, 422, false);
        missing["command_id"] = json!("invalid");
        client
            .create(writer, &missing)
            .await
            .unwrap_err()
            .check(writer, 422, false);
        assert_eq!(client.counts().await, (0, 0, 0));
        for title in [String::new(), "A".repeat(513)] {
            let key = Uuid::new_v4();
            let mut input = draft(key);
            input["title"] = json!(title);
            let refusal = client.create(writer, &input).await.unwrap_err();
            refusal.check(writer, 400, true);
            let replay = client.create(writer.other(), &input).await.unwrap_err();
            replay.check(writer.other(), 400, true);
            assert_eq!(refusal.code, replay.code);
            client.receipt(key, None, "failed", Value::Null).await;
        }
        assert_eq!(client.counts().await, (0, 0, 2));
        let mut valid = draft(Uuid::new_v4());
        let title = "A".repeat(512);
        valid["title"] = json!(title);
        valid["slug"] = json!("boundary");
        let id = client.create(writer, &valid).await.unwrap();
        client
            .assert_draft(writer.other(), id, "en", 1, &title, Some("Intro"))
            .await;
        client.assert_effects(id, 1, 3).await;
    }
}

#[tokio::test]
async fn rest_metadata_cannot_disappear_on_graphql_replay() {
    let client = Client::from(fixture().await);
    let mut input = draft(Uuid::new_v4());
    let common = input.clone();
    input["metadata"] = json!({"source":"editor"});
    let id = client.create(Api::Rest, &input).await.unwrap();
    client
        .create(Api::Graphql, &common)
        .await
        .unwrap_err()
        .check(Api::Graphql, 409, false);
    let detail = http(
        client.router(),
        "GET",
        &format!("/api/blog/posts/{id}?locale=en"),
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        detail
            .check()
            .json_at::<String>("/metadata/source")
            .unwrap(),
        "editor"
    );
    client.assert_effects(id, 1, 1).await;
}

#[tokio::test]
async fn channel_provider_recovery_preserves_the_original_visibility() {
    for writer in BOTH {
        let mut client = Client::from(fixture().await);
        let channels = rustok_channel::ChannelService::new(client.db.clone());
        let mut selected = Vec::new();
        for slug in ["web", "mobile"] {
            let channel = channels
                .create_channel(rustok_channel::CreateChannelInput {
                    tenant_id: client.tenant.id,
                    slug: slug.into(),
                    name: slug.into(),
                    settings: None,
                })
                .await
                .unwrap();
            selected.push((channel.id, slug));
        }
        let key = Uuid::new_v4();
        let mut input = draft(key);
        input["channel_slugs"] = json!(["web"]);
        input["publish"] = json!(true);
        let failure = client.create(writer, &input).await.unwrap_err();
        failure.check(writer, 503, false);
        assert_eq!(failure.code, "blog.channel_write_provider_unavailable");
        assert_eq!(client.counts().await, (0, 0, 1));
        client.receipt(key, None, "released", Value::Null).await;
        client.channels = true;
        let id = client.create(writer.other(), &input).await.unwrap();
        assert_eq!(client.create(writer, &input).await.unwrap(), id);
        client.receipt(key, None, "completed", json!(id)).await;
        let detail = http(
            client.router(),
            "GET",
            &format!("/api/blog/posts/{id}?locale=en"),
            Value::Null,
            StatusCode::OK,
        )
        .await;
        assert_eq!(
            detail.check().json_at::<Value>("/channel_slugs").unwrap(),
            json!(["web"])
        );
        client.auth = None;
        for (channel, expected) in [
            (selected[0], json!({"id":id,"title":"Original"})),
            (selected[1], Value::Null),
        ] {
            let result = client
                .graphql(
                    "query($id:UUID!){ post(id:$id,locale:\"en\"){id title} }",
                    json!({"id":id}),
                    Some(channel),
                )
                .await;
            assert_eq!(result, json!({"data":{"post":expected}}));
        }
        assert_eq!(client.counts().await, (1, 2, 1));
    }
}

async fn draft_page(
    client: &Client,
    api: Api,
    title: &str,
    after: Option<&str>,
) -> (Vec<Uuid>, Option<String>) {
    let page = match api {
        Api::Rest => {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query
                .append_pair("locale", "en")
                .append_pair("status", "draft")
                .append_pair("title", title)
                .append_pair("sort_by", "published_at")
                .append_pair("sort_order", "asc")
                .append_pair("per_page", "1");
            if let Some(cursor) = after {
                query.append_pair("after", cursor);
            }
            let path = format!("/api/blog/posts?{}", query.finish());
            let page: Value = http(client.router(), "GET", &path, Value::Null, StatusCode::OK)
                .await
                .check()
                .json()
                .unwrap();
            assert_eq!(page["per_page"], 1);
            page
        }
        Api::Graphql => {
            let result=client.graphql("query($title:String!, $after:String) {
              posts(filter:{locale:\"en\",status:DRAFT,title:$title,sortBy:PUBLISHED_AT,sortOrder:ASC,perPage:1,after:$after}){
                items{id} next_cursor:nextCursor }}",json!({"title":title,"after":after}),None).await;
            rustok_test_utils::response::GraphqlCheck::new("posts", &result)
                .unwrap()
                .assert_no_errors()
                .unwrap()
                .data_at::<Value>("/posts")
                .unwrap()
        }
    };
    let ids = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| serde_json::from_value(item["id"].clone()).unwrap())
        .collect();
    (
        ids,
        serde_json::from_value(page.get("next_cursor").unwrap().clone()).unwrap(),
    )
}

#[tokio::test]
async fn admin_cursor_continues_across_transports_with_tied_sort_values() {
    let client = Client::from(fixture().await);
    let mut expected = Vec::new();
    for (api, title) in [
        (Api::Rest, "Match A"),
        (Api::Graphql, "Other"),
        (Api::Graphql, "Match B"),
    ] {
        let mut input = draft(Uuid::new_v4());
        input["title"] = json!(title);
        let id = client.create(api, &input).await.unwrap();
        if title != "Other" {
            expected.push(id);
        }
    }
    // All drafts have a null publication time. The UUID breaks the tie.
    expected.sort();
    for api in BOTH {
        let (first, after) = draft_page(&client, api, "match", None).await;
        assert_eq!(first, expected[..1]);
        let cursor = after.expect("second matching draft");
        let second = draft_page(&client, api.other(), "match", Some(&cursor)).await;
        assert_eq!(second, (expected[1..].to_vec(), None));
        assert_eq!(
            draft_page(&client, api, "missing", None).await,
            (vec![], None)
        );
    }
    assert_eq!(client.counts().await, (3, 3, 3));
}
