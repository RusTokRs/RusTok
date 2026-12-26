use super::*;

#[tokio::test]
async fn editorial_edit_receipt_replays_original_revision_without_repeating_events() {
    use rustok_api::Permission;

    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let service = PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let tenant = Uuid::new_v4();
    let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor.clone(),
            crate::tests::hardening::post_input("editorial-receipt"),
        )
        .await
        .unwrap();
    let original = post_edit_persisted_state(&db, post).await;
    let edit = UpdatePostInput {
        locale: Some("en".into()),
        title: Some("Edited draft".into()),
        ..post_edit_input(original.0.version)
    };
    let command = Uuid::new_v4();
    let revision = service
        .update_editorial_draft(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            actor.clone(),
            command,
            edit.clone(),
        )
        .await
        .unwrap();
    assert_eq!(revision, original.0.version + 1);
    let committed = post_edit_persisted_state(&db, post).await;
    assert_eq!(committed.2.len(), original.2.len() + 1);
    assert_eq!(
        service
            .update_editorial_draft(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                post,
                actor.clone(),
                command,
                edit.clone()
            )
            .await
            .unwrap(),
        revision
    );
    assert_eq!(post_edit_persisted_state(&db, post).await, committed);

    let mut changed = edit.clone();
    changed.title = Some("Rebound command".into());
    assert_eq!(
        crate::BlogPublicError::from(
            service
                .update_editorial_draft(
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    post,
                    actor.clone(),
                    command,
                    changed
                )
                .await
                .unwrap_err()
        )
        .status,
        409
    );
    let denied = SecurityContext::from_permissions(
        UserRole::Admin,
        actor.user_id,
        [Permission::BLOG_POSTS_READ],
    );
    assert!(matches!(
        service
            .update_editorial_draft(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                post,
                denied,
                command,
                edit.clone()
            )
            .await,
        Err(BlogError::Forbidden(_))
    ));
    assert_eq!(post_edit_persisted_state(&db, post).await, committed);

    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            actor.clone(),
            uuid::Uuid::new_v4(),
            UpdatePostInput {
                locale: Some("en".into()),
                title: Some("Later edit".into()),
                ..post_edit_input(revision)
            },
        )
        .await
        .unwrap();
    let later = post_edit_persisted_state(&db, post).await;
    assert_eq!(
        service
            .update_editorial_draft(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                post,
                actor,
                command,
                edit
            )
            .await
            .unwrap(),
        revision
    );
    assert_eq!(post_edit_persisted_state(&db, post).await, later);
}

#[tokio::test]
async fn editorial_edit_rolls_back_when_event_write_fails_and_retries_same_command() {
    let db = setup_test_db().await;
    ensure_blog_schema(&db).await;
    let service = PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let tenant = Uuid::new_v4();
    let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor.clone(),
            crate::tests::hardening::post_input("editorial-retry"),
        )
        .await
        .unwrap();
    let original = post_edit_persisted_state(&db, post).await;
    let edit = UpdatePostInput {
        locale: Some("en".into()),
        title: Some("Retry draft".into()),
        ..post_edit_input(original.0.version)
    };
    let command = Uuid::new_v4();
    use sea_orm::ConnectionTrait;
    db.execute_unprepared("CREATE TRIGGER reject_editorial_event BEFORE INSERT ON sys_events BEGIN SELECT RAISE(ABORT, 'injected outbox failure'); END").await.unwrap();
    assert!(
        service
            .update_editorial_draft(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                post,
                actor.clone(),
                command,
                edit.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(post_edit_persisted_state(&db, post).await, original);
    db.execute_unprepared("DROP TRIGGER reject_editorial_event")
        .await
        .unwrap();
    let revision = service
        .update_editorial_draft(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            actor.clone(),
            command,
            edit.clone(),
        )
        .await
        .unwrap();
    assert_eq!(revision, original.0.version + 1);
    assert_eq!(
        service
            .update_editorial_draft(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                post,
                actor,
                command,
                edit
            )
            .await
            .unwrap(),
        revision
    );
    assert_eq!(
        post_edit_persisted_state(&db, post).await.2.len(),
        original.2.len() + 1
    );
}

#[tokio::test]
async fn ordinary_edit_replays_and_rejects_payload_rebinding() {
    let (db, events) = crate::tests::hardening::setup_hardening_schema().await;
    let service = PostService::new(db.clone(), events);
    let tenant = Uuid::new_v4();
    let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor.clone(),
            crate::tests::hardening::post_input("ordinary-edit-receipt"),
        )
        .await
        .unwrap();
    let original = post_edit_persisted_state(&db, post).await;
    let input = UpdatePostInput {
        locale: Some("en".into()),
        title: Some("Confirmed edit".into()),
        ..post_edit_input(original.0.version)
    };
    let command = Uuid::new_v4();
    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            actor.clone(),
            command,
            input.clone(),
        )
        .await
        .unwrap();
    let committed = post_edit_persisted_state(&db, post).await;
    assert_eq!(committed.0.version, original.0.version + 1);
    assert_eq!(committed.2.len(), original.2.len() + 1);
    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            actor.clone(),
            command,
            input.clone(),
        )
        .await
        .unwrap();
    assert_eq!(post_edit_persisted_state(&db, post).await, committed);
    let mut changed = input.clone();
    changed.title = Some("Different edit".into());
    let conflict = service
        .update_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            actor.clone(),
            command,
            changed,
        )
        .await
        .unwrap_err();
    assert_eq!(crate::BlogPublicError::from(conflict).status, 409);
    let stale_command = Uuid::new_v4();
    for _ in 0..2 {
        assert!(matches!(
            service.update_post(rustok_api::StorageScope::try_from(tenant).unwrap(), post, actor.clone(), stale_command, input.clone()).await,
            Err(BlogError::EditRejected(ref public)) if public.status == 409
        ));
    }
    assert!(matches!(
        service
            .update_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                post,
                actor,
                Uuid::nil(),
                input
            )
            .await,
        Err(BlogError::Validation(_))
    ));
    assert_eq!(post_edit_persisted_state(&db, post).await, committed);
}

#[tokio::test]
async fn ordinary_schedule_receipt_rechecks_publish_authority_but_noop_does_not() {
    use rustok_api::Permission;
    let (db, events) = crate::tests::hardening::setup_hardening_schema().await;
    let service = PostService::new(db.clone(), events);
    let tenant = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let publisher = SecurityContext::new(UserRole::Admin, Some(actor_id));
    let editor = SecurityContext::from_permissions(
        UserRole::Admin,
        Some(actor_id),
        [Permission::BLOG_POSTS_UPDATE],
    );
    let post = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            publisher.clone(),
            crate::tests::hardening::post_input("schedule-replay"),
        )
        .await
        .unwrap();
    let original = post_edit_persisted_state(&db, post).await;
    let noop = UpdatePostInput {
        scheduled_at: Patch::Clear,
        ..post_edit_input(original.0.version)
    };
    let noop_id = Uuid::new_v4();
    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            editor.clone(),
            noop_id,
            noop.clone(),
        )
        .await
        .unwrap();
    let scheduled = UpdatePostInput {
        scheduled_at: Patch::Set(chrono::Utc::now() + chrono::Duration::hours(2)),
        ..post_edit_input(original.0.version)
    };
    let command = Uuid::new_v4();
    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            publisher.clone(),
            command,
            scheduled.clone(),
        )
        .await
        .unwrap();
    let committed = post_edit_persisted_state(&db, post).await;
    assert!(matches!(
        service
            .update_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                post,
                editor.clone(),
                command,
                scheduled.clone()
            )
            .await,
        Err(BlogError::Forbidden(_))
    ));
    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            publisher,
            command,
            scheduled,
        )
        .await
        .unwrap();
    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            editor,
            noop_id,
            noop,
        )
        .await
        .unwrap();
    assert_eq!(post_edit_persisted_state(&db, post).await, committed);
}

#[tokio::test]
async fn ordinary_edit_retry_after_event_failure_uses_original_command() {
    use sea_orm::ConnectionTrait;
    let (db, events) = crate::tests::hardening::setup_hardening_schema().await;
    let service = PostService::new(db.clone(), events);
    let tenant = Uuid::new_v4();
    let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let post = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor.clone(),
            crate::tests::hardening::post_input("ordinary-edit-rollback"),
        )
        .await
        .unwrap();
    let original = post_edit_persisted_state(&db, post).await;
    let input = UpdatePostInput {
        locale: Some("en".into()),
        title: Some("Retry this exact edit".into()),
        ..post_edit_input(original.0.version)
    };
    let command = Uuid::new_v4();
    db.execute_unprepared(
        "CREATE TRIGGER reject_ordinary_edit_event BEFORE INSERT ON sys_events BEGIN SELECT RAISE(ABORT, 'injected outbox failure'); END"
    ).await.unwrap();
    assert!(
        service
            .update_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                post,
                actor.clone(),
                command,
                input.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(post_edit_persisted_state(&db, post).await, original);
    db.execute_unprepared("DROP TRIGGER reject_ordinary_edit_event")
        .await
        .unwrap();
    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            actor.clone(),
            command,
            input.clone(),
        )
        .await
        .unwrap();
    let saved = post_edit_persisted_state(&db, post).await;
    service
        .update_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            actor,
            command,
            input,
        )
        .await
        .unwrap();
    assert_eq!(post_edit_persisted_state(&db, post).await, saved);
    assert_eq!(saved.2.len(), original.2.len() + 1);
}
