#[path = "support/parity.rs"]
pub mod parity;
mod support;
#[path = "support/transport.rs"]
mod transport;

use async_graphql::{EmptySubscription, Request, Schema};
use axum::http::StatusCode;
use parity::{Api, BOTH, Client, draft, patch};
use rustok_api::{AuthContext, RichTextDocument};
use rustok_blog::{BlogMutation, BlogQuery};
use rustok_test_utils::response::GraphqlCheck;
use sea_orm::{ConnectionTrait, Statement};
use serde_json::{Value, json};
use transport::{fixture, http, request_context, router, seed_transport_actor};
use uuid::Uuid;

#[tokio::test]
async fn rest_edit_requires_identity_and_replays_exact_patch() {
    let (db, bus, tenant, auth) = fixture().await;
    let app = router(db.clone(), bus.clone(), tenant.clone(), Some(auth.clone()));
    let created = http(
        app.clone(),
        "POST",
        "/api/blog/posts",
        json!({
            "command_id": Uuid::new_v4(), "locale": "en", "title": "Original",
            "content": RichTextDocument::single_paragraph("Body"), "publish": false, "tags": [],
        }),
        StatusCode::CREATED,
    )
    .await
    .check()
    .json::<Uuid>()
    .unwrap();
    let path = format!("/api/blog/posts/{created}");
    let original = http(app.clone(), "GET", &path, Value::Null, StatusCode::OK).await;
    assert_eq!(
        original.check().json_at::<String>("/status").unwrap(),
        "draft"
    );
    assert_eq!(
        original.check().json_at::<String>("/title").unwrap(),
        "Original"
    );
    // Tenant identity is bound by the host, not exposed in the owner DTO.
    original.check().json_missing("/tenant_id").unwrap();
    assert_eq!(original.check().json_at::<Uuid>("/id").unwrap(), created);
    assert_eq!(
        original.check().json_at::<Uuid>("/author_id").unwrap(),
        auth.user_id
    );
    assert_eq!(original.check().json_at::<i32>("/version").unwrap(), 1);
    let mut patch = json!({
        "command_id": Uuid::new_v4(), "version": 1, "locale": "en",
        "title": "Edited", "excerpt": null,
    });
    for _ in 0..2 {
        http(app.clone(), "PUT", &path, patch.clone(), StatusCode::OK)
            .await
            .check()
            .empty()
            .unwrap();
    }
    let mut denied = auth.clone();
    denied.permissions.clear();
    let denied_app = router(db.clone(), bus.clone(), tenant.clone(), Some(denied));
    http(
        denied_app,
        "PUT",
        &path,
        patch.clone(),
        StatusCode::FORBIDDEN,
    )
    .await
    .check()
    .json::<rustok_web::ErrorBody>()
    .unwrap();
    // Second authorized tenant, same database and same post ID; no fixture
    // authority is ambient between mounted requests.
    let (other_tenant, other_actor) = seed_transport_actor(&db).await;
    let isolated = router(db.clone(), bus.clone(), other_tenant, Some(other_actor));
    for (method, body) in [("GET", Value::Null), ("PUT", patch.clone())] {
        let denied = http(isolated.clone(), method, &path, body, StatusCode::NOT_FOUND).await;
        denied.check().json::<rustok_web::ErrorBody>().unwrap();
        denied.check().json_missing("/title").unwrap();
    }
    let public = router(db.clone(), bus, tenant, None);
    let anonymous = http(public, "GET", &path, Value::Null, StatusCode::UNAUTHORIZED).await;
    assert!(!anonymous.check().text("text/plain").unwrap().is_empty());

    patch["title"] = json!("Rebound");
    http(
        app.clone(),
        "PUT",
        &path,
        patch.clone(),
        StatusCode::CONFLICT,
    )
    .await
    .check()
    .json::<rustok_web::ErrorBody>()
    .unwrap();
    patch.as_object_mut().unwrap().remove("command_id");
    let malformed = http(
        app.clone(),
        "PUT",
        &path,
        patch,
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    assert!(!malformed.check().text("text/plain").unwrap().is_empty());
    let current = http(app, "GET", &path, Value::Null, StatusCode::OK).await;
    assert_eq!(
        current.check().json_at::<String>("/title").unwrap(),
        "Edited"
    );
    assert_eq!(current.check().json_at::<i32>("/version").unwrap(), 2);
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT tenant_id, version, (SELECT COUNT(*) FROM sys_events) AS events FROM blog_posts",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        row.try_get::<Uuid>("", "tenant_id").unwrap(),
        auth.tenant_id
    );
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
    let created = serde_json::to_value(created).unwrap();
    let id = GraphqlCheck::new("createPost", &created)
        .unwrap()
        .assert_no_errors()
        .unwrap()
        .data_at::<Uuid>("/createPost")
        .unwrap();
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
        let response = serde_json::to_value(result).unwrap();
        assert!(
            GraphqlCheck::new("updatePost", &response)
                .unwrap()
                .assert_no_errors()
                .unwrap()
                .data_at::<bool>("/updatePost")
                .unwrap()
        );
    }
    let mut denied = writer.clone();
    denied.permissions.clear();
    let result = schema.execute(execute(patch.clone(), denied)).await;
    let denied_response = serde_json::to_value(&result).unwrap();
    let denied_check = GraphqlCheck::new("denied updatePost", &denied_response).unwrap();
    denied_check.assert_error_count(1).unwrap();
    denied_check.data_missing("/updatePost").unwrap();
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
    let rejected = serde_json::to_value(&first).unwrap();
    let rejected_check = GraphqlCheck::new("rejected updatePost", &rejected).unwrap();
    rejected_check.assert_error_count(1).unwrap();
    rejected_check
        .error_extension(0, "/extensions/outcome", "rejected")
        .unwrap();
    rejected_check
        .error_path(0, &[json!("updatePost")])
        .unwrap();
    rejected_check.data_missing("/updatePost").unwrap();
    let again = schema.execute(execute(patch, writer)).await;
    assert_eq!(first.errors, again.errors);
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT tenant_id, version, (SELECT COUNT(*) FROM sys_events) AS events FROM blog_posts",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<Uuid>("", "tenant_id").unwrap(), tenant.id);
    assert_eq!(row.try_get::<i32>("", "version").unwrap(), 2);
    assert_eq!(row.try_get::<i64>("", "events").unwrap(), 2);
}

#[tokio::test]
async fn edit_post_parity() {
    assert_eq!(
        check_replay(Api::Rest, Api::Rest).await,
        check_replay(Api::Graphql, Api::Graphql).await,
        "independent draft effects"
    );
}

#[tokio::test]
async fn edit_post_rest_to_graphql() {
    check_replay(Api::Rest, Api::Graphql).await;
}

#[tokio::test]
async fn edit_post_graphql_to_rest() {
    check_replay(Api::Graphql, Api::Rest).await;
}

async fn check_replay(writer: Api, reader: Api) -> Vec<(i64, i64, i64)> {
    let mut effects = Vec::new();
    for clear in [false, true] {
        let client = Client::from(fixture().await);
        let id = client.create(writer, &draft(Uuid::new_v4())).await.unwrap();
        client
            .assert_draft(reader, id, "en", 1, "Original", Some("Intro"))
            .await;
        let key = Uuid::new_v4();
        let mut first = patch(key, 1, "Edited");
        if clear {
            first["excerpt"] = Value::Null;
        }
        let expected = if clear { None } else { Some("Intro") };
        client.edit(writer, id, &first).await.unwrap();
        client.assert_effects(id, 2, 2).await;
        client
            .assert_draft(reader, id, "en", 2, "Edited", expected)
            .await;
        client.edit(reader, id, &first).await.unwrap();
        client.assert_effects(id, 2, 2).await;
        let mut later = patch(Uuid::new_v4(), 2, "Latest");
        later["excerpt"] = json!("New");
        client.edit(reader, id, &later).await.unwrap();
        client.edit(reader, id, &first).await.unwrap();
        client
            .receipt(
                key,
                Some(id),
                "completed",
                json!({"revision":2,"schedule_changed":false}),
            )
            .await;
        let changed = patch(key, 1, "Rebound");
        client
            .edit(reader, id, &changed)
            .await
            .unwrap_err()
            .check(reader, 409, false);
        client.assert_effects(id, 3, 3).await;

        let stale_key = Uuid::new_v4();
        let stale = patch(stale_key, 1, "Stale");
        let failure = client.edit(writer, id, &stale).await.unwrap_err();
        failure.check(writer, 409, true);
        let replay = client.edit(reader, id, &stale).await.unwrap_err();
        replay.check(reader, 409, true);
        assert_eq!(replay.code, failure.code);
        client
            .receipt(stale_key, Some(id), "failed", Value::Null)
            .await;
        for api in BOTH {
            client
                .assert_draft(api, id, "fr", 3, "Latest", Some("New"))
                .await;
        }
        client.assert_effects(id, 3, 4).await;
        effects.push(client.counts().await);
    }
    effects
}

#[tokio::test]
async fn authority_is_rechecked_before_disclosing_either_receipt() {
    let client = Client::from(fixture().await);
    let create = draft(Uuid::new_v4());
    let id = client.create(Api::Rest, &create).await.unwrap();
    let edit = patch(Uuid::new_v4(), 1, "Private");
    client.edit(Api::Graphql, id, &edit).await.unwrap();
    let anonymous = Client {
        auth: None,
        ..client.clone()
    };
    let mut revoked = client.clone();
    revoked.auth.as_mut().unwrap().permissions.clear();
    let (tenant, actor) = seed_transport_actor(&client.db).await;
    let foreign = Client {
        tenant,
        auth: Some(actor),
        ..client.clone()
    };

    for api in BOTH {
        for (caller, status) in [(&anonymous, 401), (&revoked, 403)] {
            for denial in [
                caller.create(api, &create).await.unwrap_err(),
                caller.edit(api, id, &edit).await.unwrap_err(),
                caller
                    .edit(api, id, &patch(Uuid::new_v4(), 2, "Denied"))
                    .await
                    .unwrap_err(),
            ] {
                denial.check(api, status, false);
                if status == 403 {
                    assert_eq!(
                        denial.code,
                        match api {
                            Api::Rest => "blog_permission_denied",
                            Api::Graphql => "PERMISSION_DENIED",
                        }
                    );
                }
            }
        }
        foreign
            .edit(api, id, &edit)
            .await
            .unwrap_err()
            .check(api, 404, false);
        for command in [None, Some(json!("bad"))] {
            let mut invalid = patch(Uuid::nil(), 2, "Invalid");
            if let Some(value) = command {
                invalid["command_id"] = value;
            } else {
                invalid.as_object_mut().unwrap().remove("command_id");
            }
            client
                .edit(api, id, &invalid)
                .await
                .unwrap_err()
                .check(api, 422, false);
        }
        for invalid in [
            patch(Uuid::nil(), 2, "Nil"),
            patch(Uuid::new_v4(), 0, "Zero"),
        ] {
            client
                .edit(api, id, &invalid)
                .await
                .unwrap_err()
                .check(api, 400, false);
        }
    }
    let hinted = client
        .graphql(
            "query($id:UUID!, $tenant:UUID!){post(id:$id,tenantId:$tenant){title authorId}}",
            json!({"id":id,"tenant":foreign.tenant.id}),
            None,
        )
        .await;
    let check = GraphqlCheck::new("post", &hinted).unwrap();
    check.assert_error_count(1).unwrap();
    check.error_path(0, &[json!("post")]).unwrap();
    check
        .error_extension(0, "/extensions/code", "PERMISSION_DENIED")
        .unwrap();
    assert_eq!(hinted.get("data"), Some(&Value::Null));
    let path = format!("/api/blog/posts/{id}");
    let hidden = http(
        foreign.router(),
        "GET",
        &path,
        Value::Null,
        StatusCode::NOT_FOUND,
    )
    .await;
    let body = hidden.check().json::<Value>().unwrap().to_string();
    assert!(!body.contains("Private") && !body.contains(&client.actor().to_string()));
    for caller in [&anonymous, &foreign, &revoked] {
        let hidden = caller
            .graphql(
                "query($id:UUID!){post(id:$id){title authorId version}}",
                json!({"id":id}),
                None,
            )
            .await;
        assert_eq!(hidden, json!({"data":{"post":null}}));
    }
    client.assert_effects(id, 2, 2).await;

    rustok_test_host::set_module_enabled(&client.db, client.tenant.id, "blog", false)
        .await
        .unwrap();
    for api in BOTH {
        for denial in [
            client.edit(api, id, &edit).await.unwrap_err(),
            client.create(api, &create).await.unwrap_err(),
        ] {
            denial.check(api, 403, false);
            assert_eq!(denial.code, "MODULE_NOT_ENABLED");
        }
    }
    client.assert_effects(id, 2, 2).await;
    // The other project still has a valid grant and an independent command namespace.
    let other_id = foreign.create(Api::Graphql, &create).await.unwrap();
    assert_ne!(id, other_id);
    foreign
        .assert_draft(Api::Rest, other_id, "en", 1, "Original", Some("Intro"))
        .await;
    rustok_test_host::set_module_enabled(&client.db, client.tenant.id, "blog", true)
        .await
        .unwrap();
    for api in BOTH {
        assert_eq!(client.create(api, &create).await.unwrap(), id);
        client.edit(api, id, &edit).await.unwrap();
        client
            .assert_draft(api, id, "en", 2, "Private", Some("Intro"))
            .await;
    }
    assert_eq!(client.counts().await, (2, 3, 3));
}

#[tokio::test]
#[should_panic(expected = "REST version")]
async fn comparison_rejects_an_incorrect_revision() {
    let client = Client::from(fixture().await);
    let id = client
        .create(Api::Graphql, &draft(Uuid::new_v4()))
        .await
        .unwrap();
    client
        .assert_draft(Api::Rest, id, "en", 2, "Original", Some("Intro"))
        .await;
}
