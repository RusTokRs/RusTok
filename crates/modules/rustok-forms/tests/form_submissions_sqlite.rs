use std::{
    error::Error,
    sync::{Arc, Mutex},
};

use rustok_api::bound_table::BoundTable;
use rustok_api::{Permission, PortActor, PortContext, PortError};
use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_email_ports::{
    EmailDeliveryPort, EmailDeliveryReceipt, EmailDeliveryRequest, EmailProviderMode,
    require_email_delivery_policy,
};
use rustok_forms::dto::{FormSubmissionState, ListFormSubmissionsFilter};
use rustok_forms::{FormSubmission, FormsModule, FormsNotification, FormsService};
use rustok_test_host::bound_table;
use sea_orm::{ConnectOptions, Database, DatabaseConnection};
use sea_orm_migration::SchemaManager;
use serde_json::{Map, Value, json};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

fn test_fields() -> Map<String, Value> {
    json!({ "email": "lead@example.com", "message": "hello" })
        .as_object()
        .cloned()
        .expect("object literal")
}

#[tokio::test]
async fn honeypot_capture_is_stored_as_spam() -> TestResult<()> {
    let db = setup_db().await?;
    let service = FormsService::new(bound_table(&db, Uuid::new_v4())?, None);

    let mut fields = test_fields();
    fields.insert("website".to_string(), json!("http://spam.example"));
    let response = service
        .submit("contact", None, Some("en"), fields, "ip-hash-input", None)
        .await?;
    assert!(response.accepted, "honeypot answers exactly like success");

    let stored = service
        .list(
            read_security(),
            ListFormSubmissionsFilter {
                form_id: Some("contact".to_string()),
                state: Some(FormSubmissionState::Spam),
                page: 1,
                per_page: 20,
            },
        )
        .await?;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].state, FormSubmissionState::Spam);
    assert!(
        stored[0].payload.get("website").is_none(),
        "honeypot field must not be stored in the payload"
    );
    Ok(())
}

#[tokio::test]
async fn accepted_submission_persists_payload_without_event_storage() -> TestResult<()> {
    let db = setup_db().await?;
    let service = FormsService::new(bound_table(&db, Uuid::new_v4())?, None);

    let response = service
        .submit(
            "contact",
            None,
            Some("en"),
            test_fields(),
            "ip-hash-input",
            None,
        )
        .await?;
    assert!(response.accepted);

    let stored = service
        .list(
            read_security(),
            ListFormSubmissionsFilter {
                form_id: Some("contact".to_string()),
                state: Some(FormSubmissionState::New),
                page: 1,
                per_page: 20,
            },
        )
        .await?;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].payload["email"], json!("lead@example.com"));
    assert_eq!(stored[0].locale, "en");
    assert!(!SchemaManager::new(&db).has_table("sys_events").await?);
    Ok(())
}

struct RecordingDelivery {
    submissions: BoundTable<FormSubmission>,
    fail: bool,
    calls: Mutex<Vec<(PortContext, EmailDeliveryRequest)>>,
}

#[async_trait::async_trait]
impl EmailDeliveryPort for RecordingDelivery {
    async fn send_transactional_email(
        &self,
        context: PortContext,
        request: EmailDeliveryRequest,
    ) -> Result<EmailDeliveryReceipt, PortError> {
        require_email_delivery_policy(&context)?;
        let id = Uuid::parse_str(&context.correlation_id).expect("submission correlation ID");
        let stored = self
            .submissions
            .find(id)
            .await
            .expect("read from owner storage")
            .expect("submission must exist before notification");
        let expected = self
            .submissions
            .port_context(PortActor::service("forms"), &stored.locale, &id.to_string())
            .with_idempotency_key(format!("forms:submission:{id}"))
            .with_deadline(std::time::Duration::from_secs(3));
        assert_eq!(context, expected);
        assert_eq!(stored.locale, request.locale);
        assert_eq!(stored.payload, request.vars["payload"]);
        self.calls.lock().unwrap().push((context, request));
        if self.fail {
            return Err(PortError::unavailable(
                "fixture.not_delivered",
                "no delivery",
            ));
        }
        Ok(EmailDeliveryReceipt {
            accepted: true,
            provider_mode: EmailProviderMode::DisabledNoop,
        })
    }
}

fn with_notification(
    submissions: BoundTable<FormSubmission>,
    fail: bool,
) -> (FormsService, Arc<RecordingDelivery>) {
    let sender = Arc::new(RecordingDelivery {
        submissions: submissions.clone(),
        fail,
        calls: Mutex::new(Vec::new()),
    });
    let service = FormsService::new(
        submissions,
        Some(FormsNotification {
            sender: sender.clone(),
            to: "operator@example.test".into(),
            template_id: "forms/contact".into(),
        }),
    );
    (service, sender)
}

#[tokio::test]
async fn public_email_port_receives_the_persisted_submission_and_write_context() -> TestResult<()> {
    let db = setup_db().await?;
    let page_id = Uuid::new_v4();
    let (service, sender) = with_notification(bound_table(&db, Uuid::new_v4())?, false);
    let saved = service
        .submit(
            "contact",
            Some(page_id),
            Some(" EN "),
            test_fields(),
            "identity",
            None,
        )
        .await?;
    assert!(saved.accepted);

    let calls = sender.calls.lock().unwrap();
    let [(context, request)] = calls.as_slice() else {
        panic!("expected one delivery");
    };
    assert_eq!(context.actor, PortActor::service("forms"));
    assert_eq!(context.locale, "en");
    assert_eq!(context.correlation_id, saved.id.to_string());
    assert_eq!(
        context.idempotency_key.as_deref(),
        Some(format!("forms:submission:{}", saved.id).as_str())
    );
    assert_eq!(context.deadline_ms, Some(3_000));
    assert_eq!(request.to, "operator@example.test");
    assert_eq!(request.template_id, "forms/contact");
    assert_eq!(request.vars["submission_id"], json!(saved.id.to_string()));
    assert_eq!(request.vars["page_id"], json!(page_id.to_string()));
    assert_eq!(request.vars["form_id"], json!("contact"));
    Ok(())
}

#[tokio::test]
async fn spam_does_not_notify_and_delivery_failure_does_not_discard_or_retry_intake()
-> TestResult<()> {
    let db = setup_db().await?;
    let (service, sender) = with_notification(bound_table(&db, Uuid::new_v4())?, true);
    let mut spam = test_fields();
    spam.insert("website".into(), json!("discard"));
    let captured = service
        .submit("contact", None, None, spam, "identity", None)
        .await?;
    assert!(captured.accepted);
    assert!(sender.calls.lock().unwrap().is_empty());

    let saved = service
        .submit("contact", None, None, test_fields(), "identity", None)
        .await?;
    assert!(saved.accepted);
    assert_eq!(sender.calls.lock().unwrap().len(), 1);
    let stored = sender.submissions.find(saved.id).await?.unwrap();
    assert_eq!(stored.state, FormSubmissionState::New.as_str());
    Ok(())
}

#[tokio::test]
async fn rate_limit_rejects_sixth_submission_from_same_identity() -> TestResult<()> {
    let db = setup_db().await?;
    let service = FormsService::new(bound_table(&db, Uuid::new_v4())?, None);

    for _ in 0..5 {
        service
            .submit("contact", None, None, test_fields(), "same-identity", None)
            .await?;
    }
    let failure = service
        .submit("contact", None, None, test_fields(), "same-identity", None)
        .await
        .expect_err("sixth submission must be rejected");
    assert_eq!(
        failure.error_code().as_deref(),
        Some("FORM_SUBMIT_RATE_LIMITED")
    );

    service
        .submit("contact", None, None, test_fields(), "other-identity", None)
        .await
        .expect("a different identity is not rate limited");
    Ok(())
}

#[tokio::test]
async fn competing_submissions_share_the_last_available_slot() -> TestResult<()> {
    let db = setup_db().await?;
    let service = FormsService::new(bound_table(&db, Uuid::new_v4())?, None);
    let submit = || service.submit("contact", None, None, test_fields(), "same", None);
    for _ in 1..rustok_forms::FORM_SUBMIT_RATE_LIMIT {
        submit().await?;
    }
    let (left, right) = tokio::join!(submit(), submit());
    let refused = match (left, right) {
        (Err(error), Ok(_)) | (Ok(_), Err(error)) => error,
        _ => panic!("exactly one request should claim the last slot"),
    };
    assert_eq!(
        refused.error_code().as_deref(),
        Some("FORM_SUBMIT_RATE_LIMITED")
    );
    Ok(())
}

#[tokio::test]
async fn shared_database_keeps_inboxes_limits_and_updates_separate() -> TestResult<()> {
    let db = setup_db().await?;
    let first = FormsService::new(bound_table(&db, Uuid::new_v4())?, None);
    let second = FormsService::new(bound_table(&db, Uuid::new_v4())?, None);
    for _ in 0..rustok_forms::FORM_SUBMIT_RATE_LIMIT {
        first
            .submit("contact", None, None, test_fields(), "same", None)
            .await?;
    }
    let saved = second
        .submit("contact", None, None, test_fields(), "same", None)
        .await?;
    let filter = || ListFormSubmissionsFilter {
        form_id: Some("contact".into()),
        state: None,
        page: 1,
        per_page: 20,
    };
    let first_rows = first.list(read_security(), filter()).await?;
    assert_eq!(
        first_rows.len() as u64,
        rustok_forms::FORM_SUBMIT_RATE_LIMIT
    );
    assert!(first_rows.iter().all(|row| row.id != saved.id));
    let denied = first
        .set_state(
            manage_security(Uuid::new_v4()),
            saved.id,
            FormSubmissionState::Spam,
        )
        .await
        .expect_err("a foreign row must look absent");
    assert_eq!(
        denied.error_code().as_deref(),
        Some("FORM_SUBMISSION_NOT_FOUND")
    );
    let second_rows = second.list(read_security(), filter()).await?;
    assert_eq!(second_rows.len(), 1);
    assert_eq!(second_rows[0].id, saved.id);
    assert_eq!(second_rows[0].state, FormSubmissionState::New);
    second
        .set_state(
            manage_security(Uuid::new_v4()),
            saved.id,
            FormSubmissionState::Read,
        )
        .await?;
    Ok(())
}

#[tokio::test]
async fn payload_bounds_are_enforced() -> TestResult<()> {
    let db = setup_db().await?;
    let service = FormsService::new(bound_table(&db, Uuid::new_v4())?, None);

    let mut too_many = Map::new();
    for index in 0..51 {
        too_many.insert(format!("field-{index}"), json!("x"));
    }
    let failure = service
        .submit("contact", None, None, too_many, "ip", None)
        .await
        .expect_err("payload with too many fields is rejected");
    assert_eq!(
        failure.error_code().as_deref(),
        Some("FORM_SUBMIT_PAYLOAD_INVALID")
    );

    let long_value = Map::from_iter([("message".to_string(), json!("x".repeat(4097)))]);
    let failure = service
        .submit("contact", None, None, long_value, "ip", None)
        .await
        .expect_err("oversized field value is rejected");
    assert_eq!(
        failure.error_code().as_deref(),
        Some("FORM_SUBMIT_PAYLOAD_INVALID")
    );
    Ok(())
}

#[tokio::test]
async fn triage_state_machine_enforces_allowed_transitions() -> TestResult<()> {
    let handler_id = Uuid::new_v4();
    let db = setup_db().await?;
    let service = FormsService::new(bound_table(&db, Uuid::new_v4())?, None);
    let security = manage_security(handler_id);

    let response = service
        .submit("contact", None, None, test_fields(), "ip", None)
        .await?;

    let read = service
        .set_state(security.clone(), response.id, FormSubmissionState::Read)
        .await?;
    assert_eq!(read.state, FormSubmissionState::Read);

    let handled = service
        .set_state(security.clone(), response.id, FormSubmissionState::Handled)
        .await?;
    assert_eq!(handled.state, FormSubmissionState::Handled);
    assert_eq!(handled.handled_by, Some(handler_id));
    assert!(handled.handled_at.is_some());

    let failure = service
        .set_state(security.clone(), response.id, FormSubmissionState::Handled)
        .await
        .expect_err("handled -> handled is not allowed");
    assert_eq!(
        failure.error_code().as_deref(),
        Some("FORM_SUBMISSION_STATE_INVALID")
    );

    let reopened = service
        .set_state(security, response.id, FormSubmissionState::Read)
        .await?;
    assert_eq!(reopened.state, FormSubmissionState::Read);
    Ok(())
}

#[tokio::test]
async fn nil_uuid_validation_is_enforced() -> TestResult<()> {
    let db = setup_db().await?;
    let service = FormsService::new(bound_table(&db, Uuid::new_v4())?, None);

    // Invalid admission is rejected before constructing any service.
    assert!(bound_table::<FormSubmission>(&db, Uuid::nil()).is_err());

    // Nil page_id rejected in submit
    let err = service
        .submit(
            "contact",
            Some(Uuid::nil()),
            None,
            test_fields(),
            "ip",
            None,
        )
        .await
        .expect_err("nil page_id in submit must fail");
    assert!(err.to_string().contains("page_id must not be nil"));

    // Nil submission id rejected in set_state
    let err = service
        .set_state(
            manage_security(Uuid::new_v4()),
            Uuid::nil(),
            FormSubmissionState::Read,
        )
        .await
        .expect_err("nil submission id in set_state must fail");
    assert!(err.to_string().contains("id must not be nil"));

    Ok(())
}

fn read_security() -> SecurityContext {
    SecurityContext::from_permissions(
        UserRole::Manager,
        Some(Uuid::new_v4()),
        [Permission::FORMS_READ, Permission::FORMS_LIST],
    )
}

fn manage_security(handler_id: Uuid) -> SecurityContext {
    SecurityContext::from_permissions(
        UserRole::Manager,
        Some(handler_id),
        [Permission::FORMS_READ, Permission::FORMS_MANAGE],
    )
}

async fn setup_db() -> TestResult<DatabaseConnection> {
    let database_url = format!(
        "sqlite:file:forms_submissions_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;

    let manager = SchemaManager::new(&db);
    for migration in FormsModule.migrations() {
        migration.up(&manager).await?;
    }
    Ok(db)
}
