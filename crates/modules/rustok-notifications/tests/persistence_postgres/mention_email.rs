use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use rustok_api::{HostAuthorityContext, PortActor, PortContext, with_host_authority_scope};
use rustok_auth::VerifiedMailboxReader;
use rustok_email::{
    EmailConfig, EmailService, FORUM_MENTION_EMAIL_TEMPLATE_ID, ForumMentionEmailTemplate,
    SmtpConfig,
};
use rustok_email_ports::{EmailDeliveryPort, EmailDeliveryRequest, EmailProviderMode};
use rustok_notifications::{
    AuthorizeNotificationTargetRequest, DescribeNotificationRequest, MentionEmailChannel,
    MentionEmailDelivery, MentionEmailDispatch, MentionEmailMessage, MentionEmailOutcome,
    MentionEmailRecipient, MentionEmailReconciliationError, MentionEmailReconciliationRequest,
    MentionEmailReconciliationResult, MentionEmailReconciliationService,
    MentionEmailTerminalDecision, NotificationAudiencePage, NotificationInboxStorefrontPort,
    NotificationInboxStorefrontService, NotificationOpenAuthorization, NotificationProviderResult,
    NotificationRecipientPolicy, NotificationRecipientPolicyDecision,
    NotificationRecipientPolicyError, NotificationRecipientPolicyRequest, NotificationResult,
    NotificationSemanticDescriptor, NotificationSourceEventRef, NotificationSourceProvider,
    NotificationSourceRegistry, NotificationSourceSlug, NotificationTargetRoute,
    NotificationTypeKey, ResolveNotificationAudienceRequest, SetMentionEmailConsent,
    error::NotificationError,
};
use sea_orm::{ConnectionTrait, DatabaseConnection};
use uuid::Uuid;

const EVENT: &str = "forum.mention.user_added";

pub async fn check(
    db: &DatabaseConnection,
    other_db: &DatabaseConnection,
    tenant: Uuid,
    user: Uuid,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut registry = NotificationSourceRegistry::default();
    let old_event = Uuid::new_v4();
    registry.register(Source { old_event })?;
    let registry = Arc::new(registry);
    let policy = Arc::new(AllowPolicy);
    let storefront =
        NotificationInboxStorefrontService::new(db.clone(), registry.clone(), policy.clone());
    let user_context = PortContext::new(
        tenant.to_string(),
        PortActor::user(user.to_string()),
        "ru",
        "local-probe",
    )
    .with_deadline(Duration::from_secs(5))
    .with_idempotency_key("local-probe-consent");
    let current = storefront
        .mention_email_consent(user_context.clone())
        .await?;
    let enrollment = storefront
        .set_mention_email_consent(
            user_context.clone(),
            SetMentionEmailConsent {
                enabled: true,
                expected_revision: current.revision,
            },
        )
        .await?;

    let smtp = smtp_from_env()?;
    let channel = Arc::new(Channel {
        mailboxes: VerifiedMailboxReader::new(other_db.clone()),
        calls: AtomicUsize::new(0),
        smtp,
    });
    let delivery = MentionEmailDelivery::new(
        db.clone(),
        registry.clone(),
        policy.clone(),
        channel.clone(),
    );
    let peer = MentionEmailDelivery::new(
        other_db.clone(),
        registry.clone(),
        policy.clone(),
        channel.clone(),
    );
    let old = insert_item(db, tenant, user, old_event).await?;
    assert_eq!(
        delivery.dispatch(tenant, old).await?,
        MentionEmailDispatch::Ineligible
    );
    assert_eq!(channel.calls.load(Ordering::SeqCst), 0);

    let first = insert_item(db, tenant, user, Uuid::new_v4()).await?;
    assert_eq!(
        delivery.dispatch(tenant, first).await?,
        MentionEmailDispatch::Ineligible
    );
    assert_eq!(channel.calls.load(Ordering::SeqCst), 0);
    db.execute_unprepared(&format!(
        "UPDATE users SET email_verified_at = CURRENT_TIMESTAMP WHERE id = '{user}'"
    ))
    .await?;

    let (a, b) = tokio::join!(
        delivery.dispatch(tenant, first),
        peer.dispatch(tenant, first)
    );
    for outcome in [a?, b?] {
        assert!(matches!(
            outcome,
            MentionEmailDispatch::Accepted | MentionEmailDispatch::InFlight
        ));
    }
    assert_eq!(
        delivery.dispatch(tenant, first).await?,
        MentionEmailDispatch::Accepted
    );
    assert_eq!(channel.calls.load(Ordering::SeqCst), 1);

    let second = insert_item(db, tenant, user, Uuid::new_v4()).await?;
    assert_eq!(
        delivery.dispatch(tenant, second).await?,
        MentionEmailDispatch::ReconciliationRequired
    );
    assert_eq!(
        delivery.dispatch(tenant, second).await?,
        MentionEmailDispatch::ReconciliationRequired
    );
    assert_eq!(channel.calls.load(Ordering::SeqCst), 2);

    let interrupted = insert_item(db, tenant, user, Uuid::new_v4()).await?;
    let attempt = Uuid::new_v4();
    db.execute_unprepared(&format!(
        "INSERT INTO notification_delivery_attempts (id, tenant_id, notification_id, recipient_id, \
         channel, status, idempotency_key, attempt_count, lease_owner, lease_expires_at) \
         VALUES ('{attempt}', '{tenant}', '{interrupted}', '{user}', 'email', 'leased', \
         'forum-mention-email:{interrupted}', 1, '{attempt}', CURRENT_TIMESTAMP - INTERVAL '1 minute')"
    )).await?;
    assert_eq!(
        delivery.dispatch(tenant, interrupted).await?,
        MentionEmailDispatch::ReconciliationRequired
    );
    assert_eq!(channel.calls.load(Ordering::SeqCst), 2);

    let reconciliation = MentionEmailReconciliationService::new(db.clone());
    let operator = Uuid::new_v4();
    let manage = HostAuthorityContext::manage(operator);
    let read = HostAuthorityContext::read(operator);
    assert!(matches!(
        reconciliation.inspect(tenant, second).await,
        Err(MentionEmailReconciliationError::Forbidden)
    ));
    let expected = with_host_authority_scope(read, reconciliation.inspect(tenant, second))
        .await?
        .expect("uncertain delivery");
    let request = MentionEmailReconciliationRequest {
        tenant_id: tenant,
        notification_id: second,
        expected,
        evidence_id: Uuid::new_v4(),
        decision: MentionEmailTerminalDecision::ConfirmedAccepted,
    };
    assert!(matches!(
        with_host_authority_scope(read, reconciliation.resolve_terminal(request)).await,
        Err(MentionEmailReconciliationError::Forbidden)
    ));
    assert_eq!(
        with_host_authority_scope(
            manage,
            reconciliation.resolve_terminal(MentionEmailReconciliationRequest {
                tenant_id: Uuid::new_v4(),
                ..request
            })
        )
        .await?,
        MentionEmailReconciliationResult::Conflict
    );
    assert_eq!(
        with_host_authority_scope(manage, reconciliation.resolve_terminal(request)).await?,
        MentionEmailReconciliationResult::Resolved
    );
    assert_eq!(
        with_host_authority_scope(manage, reconciliation.resolve_terminal(request)).await?,
        MentionEmailReconciliationResult::AlreadyResolved
    );
    assert_eq!(
        with_host_authority_scope(
            manage,
            reconciliation.resolve_terminal(MentionEmailReconciliationRequest {
                decision: MentionEmailTerminalDecision::ConfirmedNotAccepted,
                ..request
            })
        )
        .await?,
        MentionEmailReconciliationResult::Conflict
    );
    assert_eq!(
        delivery.dispatch(tenant, second).await?,
        MentionEmailDispatch::Accepted
    );
    assert_eq!(channel.calls.load(Ordering::SeqCst), 2);
    let interrupted_expected =
        with_host_authority_scope(read, reconciliation.inspect(tenant, interrupted))
            .await?
            .expect("expired attempt requires reconciliation");
    assert_eq!(
        with_host_authority_scope(
            manage,
            reconciliation.resolve_terminal(MentionEmailReconciliationRequest {
                notification_id: interrupted,
                expected: interrupted_expected,
                evidence_id: Uuid::new_v4(),
                decision: MentionEmailTerminalDecision::ConfirmedNotAccepted,
                ..request
            })
        )
        .await?,
        MentionEmailReconciliationResult::Resolved
    );
    assert_eq!(
        delivery.dispatch(tenant, interrupted).await?,
        MentionEmailDispatch::Refused
    );
    assert_eq!(channel.calls.load(Ordering::SeqCst), 2);

    let changed_address = insert_item(db, tenant, user, Uuid::new_v4()).await?;
    db.execute_unprepared(&format!(
        "UPDATE users SET email = 'replacement@example.test', email_verified_at = NULL WHERE id = '{user}'"
    ))
    .await?;
    assert_eq!(
        delivery.dispatch(tenant, changed_address).await?,
        MentionEmailDispatch::Ineligible
    );
    assert_eq!(channel.calls.load(Ordering::SeqCst), 2);
    db.execute_unprepared(&format!(
        "UPDATE users SET email_verified_at = CURRENT_TIMESTAMP WHERE id = '{user}'"
    ))
    .await?;

    let retry_channel = Arc::new(RetryChannel {
        calls: Mutex::new(Vec::new()),
        accept_at: Some(2),
    });
    let retry = MentionEmailDelivery::new(
        db.clone(),
        registry.clone(),
        policy.clone(),
        retry_channel.clone(),
    );
    let retry_peer = MentionEmailDelivery::new(
        other_db.clone(),
        registry.clone(),
        policy.clone(),
        retry_channel.clone(),
    );
    let retry_item = insert_item(db, tenant, user, Uuid::new_v4()).await?;
    assert_eq!(
        retry.dispatch(tenant, retry_item).await?,
        MentionEmailDispatch::RetryScheduled
    );
    assert_eq!(
        retry.dispatch(tenant, retry_item).await?,
        MentionEmailDispatch::RetryScheduled
    );
    assert_eq!(retry_channel.calls.lock().unwrap().len(), 1);
    make_retry_due(db, tenant, retry_item).await?;
    let (a, b) = tokio::join!(
        retry.dispatch(tenant, retry_item),
        retry_peer.dispatch(tenant, retry_item)
    );
    for outcome in [a?, b?] {
        assert!(matches!(
            outcome,
            MentionEmailDispatch::Accepted | MentionEmailDispatch::InFlight
        ));
    }
    assert_eq!(
        retry.dispatch(tenant, retry_item).await?,
        MentionEmailDispatch::Accepted
    );
    {
        let calls = retry_channel.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0], calls[1],
            "stable delivery identity across retries"
        );
    }

    let always_refused = Arc::new(RetryChannel {
        calls: Mutex::new(Vec::new()),
        accept_at: None,
    });
    let retry = MentionEmailDelivery::new(db.clone(), registry, policy, always_refused.clone());
    let exhausted = insert_item(db, tenant, user, Uuid::new_v4()).await?;
    for attempt in 1..=5 {
        let expected = if attempt < 5 {
            MentionEmailDispatch::RetryScheduled
        } else {
            MentionEmailDispatch::Refused
        };
        assert_eq!(retry.dispatch(tenant, exhausted).await?, expected);
        if attempt < 5 {
            make_retry_due(db, tenant, exhausted).await?;
        }
    }
    assert_eq!(
        retry.dispatch(tenant, exhausted).await?,
        MentionEmailDispatch::Refused
    );
    assert_eq!(always_refused.calls.lock().unwrap().len(), 5);

    let stale = insert_item(db, tenant, user, Uuid::new_v4()).await?;
    assert_eq!(
        retry.dispatch(tenant, stale).await?,
        MentionEmailDispatch::RetryScheduled
    );
    let revoked = storefront
        .set_mention_email_consent(
            user_context.clone(),
            SetMentionEmailConsent {
                enabled: false,
                expected_revision: enrollment.revision,
            },
        )
        .await?;
    let third = insert_item(db, tenant, user, Uuid::new_v4()).await?;
    assert_eq!(
        delivery.dispatch(tenant, third).await?,
        MentionEmailDispatch::Ineligible
    );
    assert_eq!(channel.calls.load(Ordering::SeqCst), 2);

    let reenrolled = storefront
        .set_mention_email_consent(
            user_context.clone(),
            SetMentionEmailConsent {
                enabled: true,
                expected_revision: revoked.revision,
            },
        )
        .await?;
    make_retry_due(db, tenant, stale).await?;
    assert_eq!(
        retry.dispatch(tenant, stale).await?,
        MentionEmailDispatch::Ineligible
    );
    assert_eq!(
        retry.dispatch(tenant, stale).await?,
        MentionEmailDispatch::Ineligible
    );
    assert_eq!(always_refused.calls.lock().unwrap().len(), 6);
    storefront
        .set_mention_email_consent(
            user_context,
            SetMentionEmailConsent {
                enabled: false,
                expected_revision: reenrolled.revision,
            },
        )
        .await?;
    Ok(())
}

async fn make_retry_due(
    db: &DatabaseConnection,
    tenant: Uuid,
    item: Uuid,
) -> Result<(), sea_orm::DbErr> {
    db.execute_unprepared(&format!(
        "UPDATE notification_delivery_attempts SET next_attempt_at = CURRENT_TIMESTAMP - INTERVAL '1 second' \
         WHERE tenant_id = '{tenant}' AND notification_id = '{item}' AND channel = 'email' AND status = 'retryable_error'"
    )).await?;
    Ok(())
}

struct RetryChannel {
    calls: Mutex<Vec<Uuid>>,
    accept_at: Option<usize>,
}

#[async_trait]
impl MentionEmailChannel for RetryChannel {
    async fn recipient(
        &self,
        _tenant_id: Uuid,
        _recipient_id: Uuid,
    ) -> NotificationResult<Option<MentionEmailRecipient>> {
        Ok(Some(MentionEmailRecipient {
            mailbox: "replacement@example.test".into(),
            locale: "ru".into(),
            inbox_url: "https://example.test/ru/notifications".into(),
        }))
    }

    async fn send(&self, message: MentionEmailMessage) -> MentionEmailOutcome {
        let mut calls = self.calls.lock().unwrap();
        calls.push(message.delivery_id);
        if self.accept_at == Some(calls.len()) {
            MentionEmailOutcome::Accepted
        } else {
            MentionEmailOutcome::RetryableNotAccepted
        }
    }
}

async fn insert_item(
    db: &DatabaseConnection,
    tenant: Uuid,
    recipient: Uuid,
    event: Uuid,
) -> Result<Uuid, sea_orm::DbErr> {
    let id = Uuid::new_v4();
    let target = Uuid::new_v4();
    db.execute_unprepared(&format!(
        "INSERT INTO notifications (id, tenant_id, recipient_id, source_slug, source_event_id, \
         source_revision, notification_type, template_key, target_owner, target_kind, target_id, template_data_json, idempotency_key) \
         VALUES ('{id}', '{tenant}', '{recipient}', 'forum', '{event}', 1, '{EVENT}', \
         '{EVENT}', 'forum', 'forum.topic', '{target}', '{{}}'::jsonb, '{id}')"
    )).await?;
    Ok(id)
}

struct Source {
    old_event: Uuid,
}

#[async_trait]
impl NotificationSourceProvider for Source {
    fn slug(&self) -> NotificationSourceSlug {
        NotificationSourceSlug::new("forum").unwrap()
    }
    fn display_name(&self) -> &'static str {
        "Forum test source"
    }
    fn supported_types(&self) -> Vec<NotificationTypeKey> {
        vec![NotificationTypeKey::new(EVENT).unwrap()]
    }
    async fn describe_event(
        &self,
        _: DescribeNotificationRequest,
    ) -> NotificationProviderResult<Option<NotificationSemanticDescriptor>> {
        panic!("the pilot starts from a committed inbox item")
    }
    async fn resolve_audience(
        &self,
        _: ResolveNotificationAudienceRequest,
    ) -> NotificationProviderResult<NotificationAudiencePage> {
        panic!("the pilot starts from a committed inbox item")
    }
    async fn authorize_target_open(
        &self,
        _: AuthorizeNotificationTargetRequest,
    ) -> NotificationProviderResult<NotificationOpenAuthorization> {
        Ok(NotificationOpenAuthorization::Allowed {
            route: NotificationTargetRoute::new("/forum/test").unwrap(),
        })
    }
    async fn visible_mention_occurred_at(
        &self,
        event: NotificationSourceEventRef,
        _: Uuid,
    ) -> NotificationProviderResult<Option<i64>> {
        Ok(Some(if event.event_id() == self.old_event {
            0
        } else {
            chrono::Utc::now().timestamp_micros()
        }))
    }
}

struct AllowPolicy;

#[async_trait]
impl NotificationRecipientPolicy for AllowPolicy {
    async fn evaluate(
        &self,
        _: NotificationRecipientPolicyRequest,
    ) -> Result<NotificationRecipientPolicyDecision, NotificationRecipientPolicyError> {
        Ok(NotificationRecipientPolicyDecision::Allow)
    }
}

struct Channel {
    mailboxes: VerifiedMailboxReader,
    calls: AtomicUsize,
    smtp: Option<EmailService>,
}

#[async_trait]
impl MentionEmailChannel for Channel {
    async fn recipient(
        &self,
        tenant_id: Uuid,
        recipient_id: Uuid,
    ) -> NotificationResult<Option<MentionEmailRecipient>> {
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::service("notification-pilot"),
            "ru",
            "probe",
        )
        .with_deadline(Duration::from_secs(3));
        let mailbox = self
            .mailboxes
            .read(&context, recipient_id)
            .await
            .map_err(|error| NotificationError::ProviderFailure {
                retryable: error.retryable,
            })?;
        Ok(mailbox.map(|mailbox| MentionEmailRecipient {
            mailbox: mailbox.into_address(),
            locale: "ru".into(),
            inbox_url: "https://example.test/ru/notifications".into(),
        }))
    }
    async fn send(&self, message: MentionEmailMessage) -> MentionEmailOutcome {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        let Some(smtp) = &self.smtp else {
            return if index == 0 {
                MentionEmailOutcome::Accepted
            } else {
                MentionEmailOutcome::Unknown
            };
        };
        let context = PortContext::new(
            message.tenant_id.to_string(),
            PortActor::service("notification-pilot"),
            "ru",
            "probe",
        )
        .with_deadline(Duration::from_secs(3))
        .with_idempotency_key(message.delivery_id.to_string());
        match smtp
            .send_transactional_email(
                context,
                EmailDeliveryRequest {
                    template_id: FORUM_MENTION_EMAIL_TEMPLATE_ID.into(),
                    locale: message.recipient.locale,
                    to: message.recipient.mailbox,
                    vars: serde_json::json!({"inbox_url": message.recipient.inbox_url}),
                },
            )
            .await
        {
            Ok(result) if result.accepted && result.provider_mode == EmailProviderMode::Smtp => {
                MentionEmailOutcome::Accepted
            }
            Ok(_) => MentionEmailOutcome::Refused,
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "email.smtp_temporary_refusal" | "email.deadline_before_send"
                ) =>
            {
                MentionEmailOutcome::RetryableNotAccepted
            }
            Err(error) if error.code == "email.smtp_permanent_refusal" => {
                MentionEmailOutcome::Refused
            }
            Err(error) if error.code == "email.smtp_outcome_unknown" => {
                MentionEmailOutcome::Unknown
            }
            Err(error) => panic!("unexpected SMTP error: {}", error.code),
        }
    }
}

fn smtp_from_env() -> Result<Option<EmailService>, Box<dyn std::error::Error>> {
    let Ok(port) = std::env::var("RUSTOK_MENTION_SMTP_TEST_PORT") else {
        return Ok(None);
    };
    let ca = std::fs::read(std::env::var("RUSTOK_MENTION_SMTP_TEST_CA")?)?;
    let config = EmailConfig {
        enabled: true,
        from: "sender@example.test".into(),
        smtp: SmtpConfig {
            host: "localhost".into(),
            port: port.parse()?,
            ..Default::default()
        },
        ..Default::default()
    };
    Ok(Some(
        EmailService::from_config_with_ca(&config, &ca)?
            .with_provider(Arc::new(ForumMentionEmailTemplate)),
    ))
}
