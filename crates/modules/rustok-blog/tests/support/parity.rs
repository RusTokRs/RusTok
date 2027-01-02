//! Blog-specific wire assertions. Each operation builds a fresh router or schema.
//! No fixture carries an acknowledgement or an aggregate between requests.
use crate::transport::{self, Fixture};
use async_graphql::{EmptySubscription, Request, Schema, Variables};
use axum::http::StatusCode;
use rustok_api::{AuthContext, RichTextDocument, TenantContext};
use rustok_blog::{BlogMutation, BlogQuery};
use rustok_events::{DomainEvent, EventEnvelope};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_test_utils::response::{GraphqlCheck, axum::collect};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Api {
    Rest,
    Graphql,
}
pub const BOTH: [Api; 2] = [Api::Rest, Api::Graphql];

impl Api {
    pub fn other(self) -> Self {
        match self {
            Self::Rest => Self::Graphql,
            Self::Graphql => Self::Rest,
        }
    }
}

pub fn draft(command: Uuid) -> Value {
    json!({"command_id":command, "locale":"en", "title":"Original", "excerpt":"Intro",
        "content":RichTextDocument::single_paragraph("Body"), "publish":false, "tags":[]})
}

pub fn patch(command: Uuid, version: i32, title: &str) -> Value {
    json!({"command_id":command, "locale":"en", "version":version, "title":title})
}

#[derive(Debug, PartialEq)]
pub struct Failure {
    pub status: u16,
    pub code: String,
    pub rejected: bool,
}

impl Failure {
    pub fn check(&self, api: Api, status: u16, durable: bool) {
        assert_eq!(self.status, status, "{api:?}: {self:?}");
        assert_eq!(self.rejected, api == Api::Graphql && durable, "{self:?}");
        let expected = match status {
            400 => "VALIDATION_ERROR",
            401 if api == Api::Graphql => "UNAUTHENTICATED",
            404 => "POST_NOT_FOUND",
            409 if durable => "BLOG_CONFLICT",
            409 => "CONFLICT",
            500 => "INTERNAL_ERROR",
            _ => return, // Extractor, permission and provider codes depend on the operation.
        };
        assert_eq!(self.code, expected, "{api:?}");
    }
}

#[derive(Clone)]
pub struct Client {
    pub db: DatabaseConnection,
    pub(crate) bus: TransactionalEventBus,
    pub tenant: TenantContext,
    pub auth: Option<AuthContext>,
    pub channels: bool,
}

impl From<Fixture> for Client {
    fn from((db, bus, tenant, auth): Fixture) -> Self {
        Self {
            db,
            bus,
            tenant,
            auth: Some(auth),
            channels: false,
        }
    }
}

impl Client {
    pub fn on(&self, db: DatabaseConnection) -> Self {
        let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        Self {
            db,
            bus,
            ..self.clone()
        }
    }

    pub fn actor(&self) -> Uuid {
        self.auth.as_ref().unwrap().user_id
    }

    pub fn router(&self) -> axum::Router {
        transport::router_with_channel(
            self.db.clone(),
            self.bus.clone(),
            self.tenant.clone(),
            self.auth.clone(),
            self.channels,
        )
    }

    pub async fn graphql(&self, query: &str, vars: Value, channel: Option<(Uuid, &str)>) -> Value {
        let mut schema = Schema::build(BlogQuery, BlogMutation, EmptySubscription)
            .data(self.db.clone())
            .data(self.bus.clone());
        if self.channels {
            let host = rustok_api::HostRuntimeContext::new(self.db.clone())
                .with_shared_value(rustok_channel::ports::in_process_active_selection_port(
                    self.db.clone(),
                ))
                .with_shared_value(
                    rustok_channel::ports::in_process_channel_write_reference_port(),
                );
            schema = schema.data(
                rustok_blog::graphql::attach_schema_data(
                    &rustok_api::graphql::GraphqlRuntimeInputs::new(host),
                )
                .unwrap(),
            );
        }
        let mut request = Request::new(query)
            .variables(Variables::from_json(vars))
            .data(self.tenant.clone());
        if let Some(auth) = &self.auth {
            request = request.data(auth.clone());
        }
        let context = rustok_api::RequestContext {
            tenant_id: self.tenant.id,
            user_id: self.auth.as_ref().map(|a| a.user_id),
            channel_id: channel.map(|c| c.0),
            channel_slug: channel.map(|c| c.1.to_owned()),
            channel_resolution_source: None,
            locale: "fr".into(),
            correlation_id: Uuid::new_v4().to_string(),
        };
        serde_json::to_value(schema.finish().execute(request.data(context)).await).unwrap()
    }

    pub async fn create(&self, api: Api, input: &Value) -> Result<Uuid, Failure> {
        let id = self.write(api, None, input.clone()).await?.unwrap();
        assert!(!id.is_nil());
        Ok(id)
    }

    pub async fn edit(&self, api: Api, id: Uuid, input: &Value) -> Result<(), Failure> {
        assert_eq!(self.write(api, Some(id), input.clone()).await?, None);
        Ok(())
    }

    async fn write(
        &self,
        api: Api,
        id: Option<Uuid>,
        mut input: Value,
    ) -> Result<Option<Uuid>, Failure> {
        if api == Api::Rest {
            let (method, path) = match id {
                None => ("POST", "/api/blog/posts".to_owned()),
                Some(id) => ("PUT", format!("/api/blog/posts/{id}")),
            };
            let raw = transport::send(self.router(), method, &path, input).await;
            let status = raw.status();
            let response = collect(method, status, raw, 1024 * 1024).await.unwrap();
            let check = response.check();
            return match status {
                StatusCode::CREATED if id.is_none() => Ok(Some(check.json().unwrap())),
                StatusCode::OK if id.is_some() => {
                    check.empty().unwrap();
                    Ok(None)
                }
                StatusCode::UNAUTHORIZED | StatusCode::UNPROCESSABLE_ENTITY => {
                    assert!(!check.text("text/plain").unwrap().is_empty());
                    Err(Failure {
                        status: status.as_u16(),
                        code: status.to_string(),
                        rejected: false,
                    })
                }
                _ => {
                    assert!(
                        status.is_client_error() || status.is_server_error(),
                        "{status}"
                    );
                    let body: Value = check.json().unwrap();
                    let error: rustok_web::ErrorBody =
                        serde_json::from_value(body.clone()).unwrap();
                    assert_eq!(body, serde_json::to_value(&error).unwrap());
                    assert_eq!(error.retryable, None);
                    assert!(!error.message.contains("injected"));
                    Err(Failure {
                        status: status.as_u16(),
                        code: error.code,
                        rejected: false,
                    })
                }
            };
        }

        let fields = input.as_object_mut().unwrap();
        for (rest, gql) in [
            ("command_id", "commandId"),
            ("channel_slugs", "channelSlugs"),
        ] {
            if let Some(v) = fields.remove(rest) {
                fields.insert(gql.into(), v);
            }
        }
        let command = fields
            .get("commandId")
            .map(|v| Uuid::parse_str(v.as_str().unwrap()));
        let (field, query, vars) = match id {
            None => (
                "createPost",
                "mutation($input: CreatePostInput!) { createPost(input:$input) }",
                json!({"input":input}),
            ),
            Some(id) => (
                "updatePost",
                "mutation($id:UUID!, $input:UpdatePostInput!) { updatePost(id:$id,input:$input) }",
                json!({"id":id,"input":input}),
            ),
        };
        let response = self.graphql(query, vars, None).await;
        let check = GraphqlCheck::new(field, &response).unwrap();
        if let Some(errors) = response.get("errors") {
            check.assert_error_count(1).unwrap();
            check
                .data_missing(if id.is_some() {
                    "/updatePost"
                } else {
                    "/createPost"
                })
                .unwrap();
            let error = &errors[0];
            assert!(!error.to_string().contains("injected"));
            assert!(error["extensions"].get("retryable").is_none());
            let ext = &error["extensions"];
            if ext.is_null() {
                let message = error["message"].as_str().unwrap();
                match command {
                    None => assert!(message.contains("commandId"), "{error}"),
                    Some(Err(_)) => {
                        check.error_path(0, &[json!(field)]).unwrap();
                        assert!(message.contains("Failed to parse \"UUID\""), "{error}");
                    }
                    Some(Ok(_)) => panic!("unexpected GraphQL input error: {error}"),
                }
                return Err(Failure {
                    status: 422,
                    code: "commandId".into(),
                    rejected: false,
                });
            }
            check.error_path(0, &[json!(field)]).unwrap();
            let code = ext["code"].as_str().unwrap().to_string();
            let status = match code.as_str() {
                "UNAUTHENTICATED" => 401,
                "PERMISSION_DENIED" | "MODULE_NOT_ENABLED" => 403,
                _ => serde_json::from_value(ext["httpStatus"].clone())
                    .unwrap_or_else(|_| panic!("{error}")),
            };
            let rejected = ext.get("outcome").is_some();
            if rejected {
                assert_eq!(ext["outcome"], "rejected");
            }
            return Err(Failure {
                status,
                code,
                rejected,
            });
        }
        check.assert_no_errors().unwrap();
        if id.is_some() {
            assert!(check.data_at::<bool>("/updatePost").unwrap());
            Ok(None)
        } else {
            Ok(Some(check.data_at("/createPost").unwrap()))
        }
    }

    pub async fn assert_draft(
        &self,
        api: Api,
        id: Uuid,
        locale: &str,
        revision: i32,
        title: &str,
        excerpt: Option<&str>,
    ) {
        let mut expected = json!({"id":id,"author_id":self.actor(),"title":title,"version":revision,
            "excerpt":excerpt,"content_plain_text":"Body","requested_locale":locale,"effective_locale":"en",
            "available_locales":["en"],"status":"DRAFT","tags":[],"channel_slugs":[]});
        match api {
            Api::Rest => {
                expected["status"] = json!("draft");
                let response = transport::http(
                    self.router(),
                    "GET",
                    &format!("/api/blog/posts/{id}?locale={locale}"),
                    Value::Null,
                    StatusCode::OK,
                )
                .await;
                let body: Value = response.check().json().unwrap();
                assert!(body.get("tenant_id").is_none());
                for (key, want) in expected.as_object().unwrap() {
                    assert_eq!(body.get(key), Some(want), "REST {key}");
                }
            }
            Api::Graphql => {
                let response = self.graphql("query($id:UUID!, $locale:String!) { post(id:$id,locale:$locale) {
                    id author_id:authorId title version excerpt content_plain_text:contentPlainText
                    requested_locale:requestedLocale effective_locale:effectiveLocale available_locales:availableLocales
                    status tags channel_slugs:channelSlugs }}",json!({"id":id,"locale":locale}),None).await;
                GraphqlCheck::new("post", &response)
                    .unwrap()
                    .assert_no_errors()
                    .unwrap();
                assert_eq!(response["data"]["post"], expected);
            }
        }
    }

    pub async fn counts(&self) -> (i64, i64, i64) {
        let sql = "SELECT (SELECT COUNT(*) FROM blog_posts) AS posts,
                          (SELECT COUNT(*) FROM sys_events) AS events,
                          (SELECT COUNT(*) FROM owner_operation_receipts) AS receipts";
        let query = Statement::from_string(self.db.get_database_backend(), sql);
        let row = self.db.query_one_raw(query).await.unwrap().unwrap();
        (
            row.try_get("", "posts").unwrap(),
            row.try_get("", "events").unwrap(),
            row.try_get("", "receipts").unwrap(),
        )
    }

    pub async fn receipt(&self, command: Uuid, subject: Option<Uuid>, status: &str, ack: Value) {
        let operation = if subject.is_some() {
            "update_post"
        } else {
            "create_post"
        };
        let key = rustok_outbox_storage::idempotency::scoped_caller_idempotency_key(
            "blog",
            self.tenant.id,
            self.actor(),
            operation,
            subject,
            &command.to_string(),
        );
        let sql = "SELECT status, response_json, error_json FROM owner_operation_receipts
                   WHERE owner_slug='blog' AND tenant_id=$1 AND operation=$2 AND idempotency_key=$3";
        let query = Statement::from_sql_and_values(
            self.db.get_database_backend(),
            sql,
            [self.tenant.id.into(), operation.into(), key.into()],
        );
        let rows = self.db.query_all_raw(query).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].try_get::<String>("", "status").unwrap(), status);
        assert_eq!(
            rows[0]
                .try_get::<Option<Value>>("", "response_json")
                .unwrap(),
            (!ack.is_null()).then_some(ack)
        );
        assert_eq!(
            rows[0]
                .try_get::<Option<Value>>("", "error_json")
                .unwrap()
                .is_some(),
            status == "failed"
        );
    }

    pub async fn assert_effects(&self, id: Uuid, revision: i32, receipts: i64) {
        let (rows, events, stored) = self.counts().await;
        println!("rustok-api-count rows 1 {rows}");
        println!("rustok-api-count events {revision} {events}");
        println!("rustok-api-count receipts {receipts} {stored}");
        assert_eq!((rows, events, stored), (1, i64::from(revision), receipts));
        let backend = self.db.get_database_backend();
        let row = self
            .db
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT id,tenant_id,author_id,version FROM blog_posts",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<Uuid>("", "id").unwrap(), id);
        assert_eq!(
            row.try_get::<Uuid>("", "tenant_id").unwrap(),
            self.tenant.id
        );
        assert_eq!(row.try_get::<Uuid>("", "author_id").unwrap(), self.actor());
        assert_eq!(row.try_get::<i32>("", "version").unwrap(), revision);
        let events = self
            .db
            .query_all_raw(Statement::from_string(
                backend,
                "SELECT id,tenant_id,event_type,payload FROM sys_events",
            ))
            .await
            .unwrap();
        let mut creations = 0;
        for row in events {
            let envelope: EventEnvelope =
                serde_json::from_value(row.try_get("", "payload").unwrap()).unwrap();
            assert_eq!(row.try_get::<Uuid>("", "id").unwrap(), envelope.id);
            assert_eq!(
                row.try_get::<Uuid>("", "tenant_id").unwrap(),
                self.tenant.id
            );
            assert_eq!(envelope.tenant_id, self.tenant.id);
            assert_eq!(envelope.actor_id, Some(self.actor()));
            assert_eq!(
                row.try_get::<String>("", "event_type").unwrap(),
                envelope.event_type
            );
            match envelope.event {
                DomainEvent::BlogPostCreated {
                    post_id,
                    author_id,
                    locale,
                } => {
                    assert_eq!(envelope.event_type, "blog.post.created");
                    assert_eq!(
                        (post_id, author_id, locale.as_str()),
                        (id, Some(self.actor()), "en")
                    );
                    creations += 1;
                }
                DomainEvent::BlogPostUpdated { post_id, locale } => {
                    assert_eq!(envelope.event_type, "blog.post.updated");
                    assert_eq!((post_id, locale.as_str()), (id, "en"));
                }
                other => panic!("unexpected event {other:?}"),
            }
        }
        assert_eq!(creations, 1);
    }
}
