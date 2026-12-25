use std::collections::HashSet;

use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{PortActor, PortContext, PortError};
use rustok_core::{MigrationSource, SecurityContext, UserRole, events::TransactionalEventBus};
use rustok_events::{
    ContractEventEnvelope, ContractEventPayload, TaxonomyCategoryMediaDetachedEvent,
};
use rustok_outbox_storage::{OutboxTransport, SysEvents, SysEventsMigration};
use rustok_taxonomy::{
    CreateTaxonomyTermInput, SetTaxonomyCategoryPresentationInput,
    SetTaxonomyModuleCategoryImageInput, SetTaxonomyModuleCategoryVisualsInput,
    SyncModuleCategoryInput, TaxonomyCategoryMediaId, TaxonomyCategoryMediaReferenceValidator,
    TaxonomyError, TaxonomyModule, TaxonomyModuleCategoryImageTarget, TaxonomyResult,
    TaxonomyScopeType, TaxonomyService, TaxonomyTermKind, entities::taxonomy_category_presentation,
    sync_module_category_copy_in_tx,
};
use rustok_taxonomy::{
    TaxonomyCategoryMediaRetentionPort, apply_prepared_category_media_assignments_in_tx,
};
use rustok_test_utils::db::setup_test_db;
use sea_orm::{
    ActiveModelTrait, ConnectionTrait, DatabaseConnection, Set, Statement, TransactionTrait,
};
use sea_orm_migration::MigrationTrait;
use sea_orm_migration::prelude::SchemaManager;
use uuid::Uuid;

async fn setup() -> (DatabaseConnection, TaxonomyService) {
    let db = setup_test_db().await;
    let manager = SchemaManager::new(&db);
    for migration in TaxonomyModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("taxonomy migration should apply");
    }
    let service = TaxonomyService::new(db.clone());
    (db, service)
}

fn admin() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

async fn create_term(
    service: &TaxonomyService,
    tenant_id: Uuid,
    kind: TaxonomyTermKind,
    name: &str,
) -> Uuid {
    service
        .create_term(
            tenant_id,
            admin(),
            CreateTaxonomyTermInput {
                kind,
                scope_type: TaxonomyScopeType::Global,
                scope_value: None,
                locale: "en".to_string(),
                name: name.to_string(),
                slug: None,
                canonical_key: Some(format!("{}-{}", name.to_ascii_lowercase(), Uuid::new_v4())),
                description: None,
                aliases: Vec::new(),
            },
        )
        .await
        .expect("term should be created")
}

struct FakeMediaValidator {
    tenant_id: Uuid,
    public_images: HashSet<Uuid>,
}

impl FakeMediaValidator {
    fn new(tenant_id: Uuid, public_images: impl IntoIterator<Item = Uuid>) -> Self {
        Self {
            tenant_id,
            public_images: public_images.into_iter().collect(),
        }
    }
}

#[async_trait]
impl TaxonomyCategoryMediaReferenceValidator for FakeMediaValidator {
    async fn validate_public_image_reference(
        &self,
        tenant_id: Uuid,
        media_id: TaxonomyCategoryMediaId,
    ) -> TaxonomyResult<()> {
        let media_id = media_id.into_uuid();
        if tenant_id != self.tenant_id || !self.public_images.contains(&media_id) {
            return Err(TaxonomyError::validation(
                "Media reference is not an active public image in this tenant",
            ));
        }
        Ok(())
    }
}

#[tokio::test]
async fn category_without_presentation_reads_as_empty_revision_zero() {
    let (_db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let category_id = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        "Engineering",
    )
    .await;

    let presentation = service
        .get_category_presentation(tenant_id, admin(), category_id)
        .await
        .expect("empty canonical presentation should load");

    assert_eq!(presentation.term_id, category_id);
    assert_eq!(presentation.icon_key, None);
    assert_eq!(presentation.color, None);
    assert_eq!(presentation.image_media_id, None);
    assert_eq!(presentation.cover_media_id, None);
    assert_eq!(presentation.revision, 0);
}

#[tokio::test]
async fn canonical_presentation_normalizes_tokens_and_validates_media() {
    let (_db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let category_id = create_term(&service, tenant_id, TaxonomyTermKind::Category, "Support").await;
    let image_id = Uuid::new_v4();
    let cover_id = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant_id, [image_id, cover_id]);

    let presentation = service
        .set_category_presentation(
            tenant_id,
            admin(),
            category_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: Some("  Message-Square  ".to_string()),
                color: Some(" #F0A ".to_string()),
                image_media_id: Some(image_id.into()),
                cover_media_id: Some(cover_id.into()),
                expected_revision: Some(0),
            },
            Some(&validator),
        )
        .await
        .expect("valid canonical presentation should persist");

    assert_eq!(presentation.icon_key.as_deref(), Some("message-square"));
    assert_eq!(presentation.color.as_deref(), Some("#ff00aa"));
    assert_eq!(
        presentation.image_media_id.map(Into::<Uuid>::into),
        Some(image_id)
    );
    assert_eq!(
        presentation.cover_media_id.map(Into::<Uuid>::into),
        Some(cover_id)
    );
    assert_eq!(presentation.revision, 1);

    let read_back = service
        .get_category_presentation(tenant_id, admin(), category_id)
        .await
        .expect("canonical presentation should read back");
    assert_eq!(read_back, presentation);
}

#[tokio::test]
async fn presentation_noop_keeps_revision_and_changed_write_uses_cas() {
    let (_db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let category_id = create_term(&service, tenant_id, TaxonomyTermKind::Category, "General").await;

    let first = service
        .set_category_presentation(
            tenant_id,
            admin(),
            category_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: Some("messages-square".to_string()),
                color: Some("#ABCDEF".to_string()),
                image_media_id: None,
                cover_media_id: None,
                expected_revision: Some(0),
            },
            None,
        )
        .await
        .expect("first presentation should persist");
    assert_eq!(first.revision, 1);
    assert_eq!(first.color.as_deref(), Some("#abcdef"));

    let noop = service
        .set_category_presentation(
            tenant_id,
            admin(),
            category_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: Some(" messages-square ".to_string()),
                color: Some("#abcdef".to_string()),
                image_media_id: None,
                cover_media_id: None,
                expected_revision: Some(1),
            },
            None,
        )
        .await
        .expect("normalized no-op should succeed");
    assert_eq!(noop.revision, 1);

    let second = service
        .set_category_presentation(
            tenant_id,
            admin(),
            category_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: Some("messages-square".to_string()),
                color: Some("#11223344".to_string()),
                image_media_id: None,
                cover_media_id: None,
                expected_revision: Some(1),
            },
            None,
        )
        .await
        .expect("changed presentation should advance revision");
    assert_eq!(second.revision, 2);
    assert_eq!(second.color.as_deref(), Some("#11223344"));

    let stale = service
        .set_category_presentation(
            tenant_id,
            admin(),
            category_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: None,
                color: None,
                image_media_id: None,
                cover_media_id: None,
                expected_revision: Some(1),
            },
            None,
        )
        .await
        .expect_err("stale presentation writer must fail closed");
    assert!(matches!(stale, TaxonomyError::Conflict(_)));
}

#[tokio::test]
async fn presentation_rejects_tags_and_missing_media_capability() {
    let (_db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let tag_id = create_term(&service, tenant_id, TaxonomyTermKind::Tag, "Rust").await;

    let tag_error = service
        .set_category_presentation(
            tenant_id,
            admin(),
            tag_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: Some("tag".to_string()),
                color: None,
                image_media_id: None,
                cover_media_id: None,
                expected_revision: Some(0),
            },
            None,
        )
        .await
        .expect_err("Tag must not acquire Category presentation");
    assert!(matches!(tag_error, TaxonomyError::Validation(_)));

    let category_id = create_term(&service, tenant_id, TaxonomyTermKind::Category, "Media").await;
    let media_error = service
        .set_category_presentation(
            tenant_id,
            admin(),
            category_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: None,
                color: None,
                image_media_id: Some(Uuid::new_v4().into()),
                cover_media_id: None,
                expected_revision: Some(0),
            },
            None,
        )
        .await
        .expect_err("Media reference without owner validation must fail closed");
    assert!(matches!(media_error, TaxonomyError::Validation(_)));
}

#[tokio::test]
async fn media_validator_rejects_non_public_or_cross_tenant_reference() {
    let (_db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let category_id = create_term(&service, tenant_id, TaxonomyTermKind::Category, "Images").await;
    let allowed_id = Uuid::new_v4();
    let rejected_id = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant_id, [allowed_id]);

    let error = service
        .set_category_presentation(
            tenant_id,
            admin(),
            category_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: None,
                color: None,
                image_media_id: Some(rejected_id.into()),
                cover_media_id: None,
                expected_revision: Some(0),
            },
            Some(&validator),
        )
        .await
        .expect_err("non-public Media reference must fail owner validation");
    assert!(matches!(error, TaxonomyError::Validation(_)));

    let foreign_validator = FakeMediaValidator::new(Uuid::new_v4(), [allowed_id]);
    let error = service
        .set_category_presentation(
            tenant_id,
            admin(),
            category_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: None,
                color: None,
                image_media_id: Some(allowed_id.into()),
                cover_media_id: None,
                expected_revision: Some(0),
            },
            Some(&foreign_validator),
        )
        .await
        .expect_err("cross-tenant Media reference must fail owner validation");
    assert!(matches!(error, TaxonomyError::Validation(_)));
}

#[tokio::test]
async fn presentation_rejects_nil_in_either_media_slot_even_with_permissive_validator() {
    let (_db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let category_id =
        create_term(&service, tenant_id, TaxonomyTermKind::Category, "Nil media").await;
    let nil = Uuid::nil();
    let valid = Uuid::new_v4();
    // Deliberately permissive to prove the canonical owner performs this check.
    let validator = FakeMediaValidator::new(tenant_id, [nil, valid]);
    for (image, cover) in [
        (Some(nil), None),
        (None, Some(nil)),
        (Some(valid), Some(nil)),
        (Some(nil), Some(valid)),
    ] {
        let error = service
            .set_category_presentation(
                tenant_id,
                admin(),
                category_id,
                SetTaxonomyCategoryPresentationInput {
                    icon_key: None,
                    color: None,
                    image_media_id: image.map(Into::into),
                    cover_media_id: cover.map(Into::into),
                    expected_revision: Some(0),
                },
                Some(&validator),
            )
            .await
            .expect_err("nil Media identity must not be admitted");
        assert!(matches!(error, TaxonomyError::Validation(_)));
    }
    let current = service
        .get_category_presentation(tenant_id, admin(), category_id)
        .await
        .expect("presentation read");
    assert_eq!(current.revision, 0);
    assert!(current.image_media_id.is_none());
    assert!(current.cover_media_id.is_none());
}

#[tokio::test]
async fn storage_boundary_rejects_tag_and_non_positive_revision() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let tag_id = create_term(&service, tenant_id, TaxonomyTermKind::Tag, "Direct Tag").await;
    let now = Utc::now().fixed_offset();

    let tag_error = taxonomy_category_presentation::ActiveModel {
        tenant_id: Set(tenant_id),
        term_id: Set(tag_id),
        icon_key: Set(Some("tag".to_string())),
        color: Set(None),
        image_media_id: Set(None),
        cover_media_id: Set(None),
        image_assignment_id: Set(None),
        cover_assignment_id: Set(None),
        revision: Set(1),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&db)
    .await
    .expect_err("direct Tag presentation storage must fail");
    assert!(tag_error.to_string().contains("not a Category"));

    let category_id = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        "Direct Category",
    )
    .await;
    let revision_error = taxonomy_category_presentation::ActiveModel {
        tenant_id: Set(tenant_id),
        term_id: Set(category_id),
        icon_key: Set(None),
        color: Set(None),
        image_media_id: Set(None),
        cover_media_id: Set(None),
        image_assignment_id: Set(None),
        cover_assignment_id: Set(None),
        revision: Set(0),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&db)
    .await
    .expect_err("non-positive presentation revision must fail storage validation");
    assert!(
        revision_error
            .to_string()
            .contains("revision must be positive")
    );
}

#[tokio::test]
async fn module_category_image_cas_keeps_the_unavailable_cover_and_other_presentation() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let term_id = Uuid::new_v4();
    let key = format!("product-category-{term_id}");
    let txn = db.begin().await.unwrap();
    sync_module_category_copy_in_tx(
        &txn,
        tenant_id,
        SyncModuleCategoryInput {
            category_id: term_id,
            module_scope: "product".to_string(),
            canonical_key: key.clone(),
            locale: "en".to_string(),
            name: "Cameras".to_string(),
            slug: "cameras".to_string(),
            aliases: Vec::new(),
            description: None,
            parent_id: None,
            position: 0,
            icon_key: None,
            color: None,
        },
    )
    .await
    .unwrap();
    txn.commit().await.unwrap();

    let auth = admin();
    let target = TaxonomyModuleCategoryImageTarget {
        term_id,
        canonical_key: &key,
        module_slug: "product",
    };
    let initial = service
        .get_module_category_image_presentation(tenant_id, &auth, target)
        .await
        .unwrap();
    assert_eq!(initial.revision, 0);
    assert_eq!(initial.image_media_id, None);
    let cover_id = Uuid::new_v4();
    let image_id = Uuid::new_v4();
    let seed_validator = FakeMediaValidator::new(tenant_id, [cover_id]);
    let initial = service
        .set_category_presentation(
            tenant_id,
            admin(),
            term_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: Some("camera".to_string()),
                color: Some("#111111".to_string()),
                image_media_id: None,
                cover_media_id: Some(cover_id.into()),
                expected_revision: Some(0),
            },
            Some(&seed_validator),
        )
        .await
        .unwrap();

    // The old cover is not admitted by the current Media read. Updating only
    // the thumbnail must not validate or change that unrelated reference.
    let thumbnail_validator = FakeMediaValidator::new(tenant_id, [image_id]);
    let assign = SetTaxonomyModuleCategoryImageInput {
        expected_revision: initial.revision,
        image_media_id: Some(image_id.into()),
    };
    let denied = service
        .set_module_category_image(
            tenant_id,
            &SecurityContext::public_read(),
            target,
            assign,
            Some(&thumbnail_validator),
        )
        .await;
    assert!(matches!(denied, Err(TaxonomyError::Forbidden(_))));
    let rejected = service
        .set_module_category_image(tenant_id, &auth, target, assign, None)
        .await;
    assert!(matches!(rejected, Err(TaxonomyError::Validation(_))));
    for wrong_target in [
        TaxonomyModuleCategoryImageTarget {
            module_slug: "blog",
            ..target
        },
        TaxonomyModuleCategoryImageTarget {
            canonical_key: "product-category-wrong",
            ..target
        },
    ] {
        let result = service
            .set_module_category_image(
                tenant_id,
                &auth,
                wrong_target,
                assign,
                Some(&thumbnail_validator),
            )
            .await;
        assert!(matches!(result, Err(TaxonomyError::TermNotFound(_))));
    }
    let cross_tenant = service
        .set_module_category_image(
            Uuid::new_v4(),
            &auth,
            target,
            assign,
            Some(&thumbnail_validator),
        )
        .await;
    assert!(matches!(cross_tenant, Err(TaxonomyError::TermNotFound(_))));

    let saved = service
        .set_module_category_image(tenant_id, &auth, target, assign, Some(&thumbnail_validator))
        .await
        .unwrap();
    assert_eq!(saved.revision, initial.revision + 1);
    assert_eq!(saved.image_media_id, Some(image_id.into()));
    assert_eq!(saved.cover_media_id, initial.cover_media_id);
    assert_eq!(saved.icon_key, initial.icon_key);
    assert_eq!(saved.color, initial.color);

    let stale = service
        .set_module_category_image(
            tenant_id,
            &auth,
            target,
            SetTaxonomyModuleCategoryImageInput {
                image_media_id: None,
                ..assign
            },
            None,
        )
        .await;
    assert!(matches!(stale, Err(TaxonomyError::Conflict(_))));

    let cleared = service
        .set_module_category_image(
            tenant_id,
            &auth,
            target,
            SetTaxonomyModuleCategoryImageInput {
                expected_revision: saved.revision,
                image_media_id: None,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(cleared.revision, saved.revision + 1);
    assert_eq!(cleared.image_media_id, None);
    assert_eq!(cleared.cover_media_id, initial.cover_media_id);
    assert_eq!(cleared.icon_key, initial.icon_key);
    assert_eq!(cleared.color, initial.color);

    let replace = SetTaxonomyModuleCategoryVisualsInput {
        expected_revision: cleared.revision,
        image_media_id: Some(image_id.into()),
        cover_media_id: Some(image_id.into()),
    };
    let both = service
        .set_module_category_visuals(
            tenant_id,
            &auth,
            target,
            replace,
            Some(&thumbnail_validator),
            None,
        )
        .await
        .unwrap();
    assert_eq!(both.revision, cleared.revision + 1);
    assert_eq!(both.image_media_id, Some(image_id.into()));
    assert_eq!(both.cover_media_id, Some(image_id.into()));
    assert_eq!(both.icon_key, initial.icon_key);
    assert_eq!(both.color, initial.color);
    let stale = service
        .set_module_category_visuals(tenant_id, &auth, target, replace, None, None)
        .await;
    assert!(matches!(stale, Err(TaxonomyError::Conflict(_))));
    let wrong = service
        .set_module_category_visuals(
            tenant_id,
            &auth,
            TaxonomyModuleCategoryImageTarget {
                module_slug: "forum",
                ..target
            },
            SetTaxonomyModuleCategoryVisualsInput {
                expected_revision: both.revision,
                image_media_id: None,
                cover_media_id: None,
            },
            None,
            None,
        )
        .await;
    assert!(matches!(wrong, Err(TaxonomyError::TermNotFound(_))));
    let removed = service
        .set_module_category_visuals(
            tenant_id,
            &auth,
            target,
            SetTaxonomyModuleCategoryVisualsInput {
                expected_revision: both.revision,
                image_media_id: None,
                cover_media_id: None,
            },
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(removed.image_media_id, None);
    assert_eq!(removed.cover_media_id, None);
    assert_eq!(removed.icon_key, initial.icon_key);
    assert_eq!(removed.color, initial.color);
}

#[tokio::test]
async fn staged_media_assignment_columns_reject_unpaired_and_duplicate_slot_ids() {
    let (db, service) = setup().await;
    let tenant_id = Uuid::new_v4();
    let category_id = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        "Assignments",
    )
    .await;
    let asset = Uuid::new_v4();
    let assignment = Uuid::new_v4();
    let other_assignment = Uuid::new_v4();
    let backend = db.get_database_backend();

    // Use the existing owner writer: it must still work and leave both
    // assignment identities absent until the retention contract is wired.
    let validator = FakeMediaValidator::new(tenant_id, [asset]);
    service
        .set_category_presentation(
            tenant_id,
            admin(),
            category_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: None,
                color: None,
                image_media_id: Some(asset.into()),
                cover_media_id: None,
                expected_revision: Some(0),
            },
            Some(&validator),
        )
        .await
        .expect("legacy image write");
    let probe = db.query_one_raw(Statement::from_sql_and_values(
        backend,
        "SELECT CASE WHEN image_assignment_id IS NULL AND cover_assignment_id IS NULL THEN 1 ELSE 0 END AS unprotected
         FROM taxonomy_category_presentations WHERE tenant_id = $1 AND term_id = $2",
        vec![tenant_id.into(), category_id.into()],
    )).await.unwrap().unwrap();
    assert_eq!(probe.try_get::<i32>("", "unprotected").unwrap(), 1);

    for (sql, values) in [
        (
            "UPDATE taxonomy_category_presentations SET cover_assignment_id = $3, revision = 2 WHERE tenant_id = $1 AND term_id = $2",
            vec![tenant_id.into(), category_id.into(), assignment.into()],
        ),
        (
            "UPDATE taxonomy_category_presentations SET image_assignment_id = $3, revision = 2 WHERE tenant_id = $1 AND term_id = $2",
            vec![tenant_id.into(), category_id.into(), Uuid::nil().into()],
        ),
        (
            "UPDATE taxonomy_category_presentations SET cover_media_id = $3, image_assignment_id = $4, cover_assignment_id = $4, revision = 2 WHERE tenant_id = $1 AND term_id = $2",
            vec![
                tenant_id.into(),
                category_id.into(),
                asset.into(),
                assignment.into(),
            ],
        ),
    ] {
        assert!(
            db.execute_raw(Statement::from_sql_and_values(backend, sql, values))
                .await
                .is_err()
        );
    }

    // Storage accepts separate candidate identities for slots sharing one asset.
    // This fixture is deliberately not a Media hold or production writer.
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        "UPDATE taxonomy_category_presentations SET cover_media_id = $3, image_assignment_id = $4, cover_assignment_id = $5, revision = 2 WHERE tenant_id = $1 AND term_id = $2",
        vec![tenant_id.into(), category_id.into(), asset.into(), assignment.into(), other_assignment.into()],
    )).await.expect("distinct paired identities");

    // The owner refuses protected detachment as a domain conflict before the SQL fence.
    let cleared = service
        .set_category_presentation(
            tenant_id,
            admin(),
            category_id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: None,
                color: None,
                image_media_id: None,
                cover_media_id: None,
                expected_revision: Some(2),
            },
            None,
        )
        .await
        .expect_err("legacy clear must refuse protected slots");
    assert!(matches!(cleared, TaxonomyError::Conflict(_)));
    let deleted = service
        .delete_term(tenant_id, category_id, admin())
        .await
        .expect_err("generic delete must refuse protected slots");
    assert!(matches!(deleted, TaxonomyError::Conflict(_)));
    let dedicated = service
        .delete_category_with_cleanup(
            tenant_id,
            category_id,
            admin(),
            &DeleteCleanup { refuse: false },
        )
        .await
        .expect_err("the admitted cleanup route must also refuse protected slots");
    assert!(matches!(dedicated, TaxonomyError::Conflict(_)));
    let current = service
        .get_category_presentation(tenant_id, admin(), category_id)
        .await
        .expect("protected presentation survives both refused commands");
    assert_eq!(current.revision, 2);
    assert_eq!(current.image_media_id, Some(asset.into()));
    assert_eq!(current.cover_media_id, Some(asset.into()));

    for sql in [
        "UPDATE taxonomy_category_presentations SET image_media_id = $3, revision = 3 WHERE tenant_id = $1 AND term_id = $2",
        "UPDATE taxonomy_category_presentations SET cover_media_id = $3, revision = 3 WHERE tenant_id = $1 AND term_id = $2",
        "UPDATE taxonomy_category_presentations SET image_assignment_id = $3, revision = 3 WHERE tenant_id = $1 AND term_id = $2",
    ] {
        let error = db
            .execute_raw(Statement::from_sql_and_values(
                backend,
                sql,
                vec![tenant_id.into(), category_id.into(), Uuid::new_v4().into()],
            ))
            .await
            .expect_err("protected assignment mutation must fail");
        assert!(error.to_string().contains("coordinated detachment"));
    }
    for sql in [
        "UPDATE taxonomy_category_presentations SET image_media_id = NULL, image_assignment_id = NULL, revision = 3 WHERE tenant_id = $1 AND term_id = $2",
        "DELETE FROM taxonomy_category_presentations WHERE tenant_id = $1 AND term_id = $2",
        "DELETE FROM taxonomy_terms WHERE tenant_id = $1 AND id = $2",
    ] {
        let error = db
            .execute_raw(Statement::from_sql_and_values(
                backend,
                sql,
                vec![tenant_id.into(), category_id.into()],
            ))
            .await
            .expect_err("protected assignment deletion must fail");
        assert!(error.to_string().contains("coordinated detachment"));
    }
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        "UPDATE taxonomy_category_presentations SET color = '#112233', revision = 3 WHERE tenant_id = $1 AND term_id = $2",
        vec![tenant_id.into(), category_id.into()],
    )).await.expect("unrelated metadata remains writable");
}

struct RecordingRetention(std::sync::Mutex<Vec<(Uuid, Uuid)>>);

#[async_trait]
impl TaxonomyCategoryMediaRetentionPort for RecordingRetention {
    async fn retain_confirmed(
        &self,
        _context: PortContext,
        media_id: TaxonomyCategoryMediaId,
        assignment_id: Uuid,
    ) -> Result<(), PortError> {
        self.0
            .lock()
            .unwrap()
            .push((media_id.into_uuid(), assignment_id));
        Ok(())
    }
}

#[tokio::test]
async fn staged_retained_writer_persists_exact_generations_and_rejects_stale_preparation() {
    let (db, service) = setup().await;
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let events = TransactionalEventBus::new(std::sync::Arc::new(OutboxTransport::new(db.clone())));
    let tenant_id = Uuid::new_v4();
    let category_id =
        create_term(&service, tenant_id, TaxonomyTermKind::Category, "Retained").await;
    let asset = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant_id, [asset]);
    let retention = RecordingRetention(Default::default());
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("test"),
        "en",
        "retain",
    );
    let input = SetTaxonomyCategoryPresentationInput {
        icon_key: Some("  Image ".into()),
        color: Some("#ABC".into()),
        image_media_id: Some(asset.into()),
        cover_media_id: Some(asset.into()),
        expected_revision: Some(0),
    };
    let prepared = service
        .prepare_retained_category_media_assignments(
            tenant_id,
            &admin(),
            category_id,
            &input,
            context.clone(),
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let stale = service
        .prepare_retained_category_media_assignments(
            tenant_id,
            &admin(),
            category_id,
            &input,
            context.clone(),
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let txn = db.begin().await.unwrap();
    let saved = apply_prepared_category_media_assignments_in_tx(
        &txn,
        tenant_id,
        category_id,
        prepared,
        &events,
    )
    .await
    .unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.icon_key.as_deref(), Some("image"));
    assert_eq!(saved.color.as_deref(), Some("#aabbcc"));
    txn.commit().await.unwrap();

    use sea_orm::EntityTrait;
    let row = taxonomy_category_presentation::Entity::find_by_id((tenant_id, category_id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let calls = retention.0.lock().unwrap().clone();
    assert_eq!(row.image_assignment_id, Some(calls[0].1));
    assert_eq!(row.cover_assignment_id, Some(calls[1].1));
    assert_ne!(row.image_assignment_id, row.cover_assignment_id);
    assert_eq!(calls.len(), 4);
    assert_eq!(&calls[..2], &calls[2..]);
    let txn = db.begin().await.unwrap();
    assert!(matches!(
        apply_prepared_category_media_assignments_in_tx(
            &txn,
            tenant_id,
            category_id,
            stale,
            &events
        )
        .await,
        Err(TaxonomyError::Conflict(_))
    ));
    txn.commit().await.unwrap();

    let clear = SetTaxonomyCategoryPresentationInput {
        expected_revision: Some(1),
        image_media_id: None,
        ..input
    };
    let prepared = service
        .prepare_retained_category_media_assignments(
            tenant_id,
            &admin(),
            category_id,
            &clear,
            context,
            None,
            &retention,
        )
        .await
        .unwrap();
    let txn = db.begin().await.unwrap();
    assert!(
        apply_prepared_category_media_assignments_in_tx(
            &txn,
            tenant_id,
            category_id,
            prepared,
            &events,
        )
        .await
        .is_err(),
        "the temporary SQL fence remains authoritative"
    );
    txn.commit().await.unwrap();
    let current = taxonomy_category_presentation::Entity::find_by_id((tenant_id, category_id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current, row);
}

// Exercise the eventual writer on a fresh isolated fixture without the
// temporary SQL detachment fence. Production migrations are unchanged.
#[tokio::test]
async fn staged_retained_detach_and_event_are_atomic_after_test_only_fence_removal() {
    use sea_orm::EntityTrait;
    let (db, service) = setup().await;
    let fence = TaxonomyModule
        .migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261215_000014_fence_category_media_assignments")
        .expect("temporary fence migration");
    fence.down(&SchemaManager::new(&db)).await.unwrap();
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let events = TransactionalEventBus::new(std::sync::Arc::new(OutboxTransport::new(db.clone())));
    let tenant_id = Uuid::new_v4();
    let category_id = create_term(&service, tenant_id, TaxonomyTermKind::Category, "Detach").await;
    let asset = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant_id, [asset]);
    let retention = RecordingRetention(Default::default());
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("test"),
        "en",
        "detach",
    );
    let input = SetTaxonomyCategoryPresentationInput {
        icon_key: None,
        color: None,
        image_media_id: Some(asset.into()),
        cover_media_id: Some(asset.into()),
        expected_revision: Some(0),
    };
    let prepared = service
        .prepare_retained_category_media_assignments(
            tenant_id,
            &admin(),
            category_id,
            &input,
            context.clone(),
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let txn = db.begin().await.unwrap();
    apply_prepared_category_media_assignments_in_tx(
        &txn,
        tenant_id,
        category_id,
        prepared,
        &events,
    )
    .await
    .unwrap();
    txn.commit().await.unwrap();
    let row = taxonomy_category_presentation::Entity::find_by_id((tenant_id, category_id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let image_assignment = row.image_assignment_id.unwrap();
    let cover_assignment = row.cover_assignment_id.unwrap();
    let clear = SetTaxonomyCategoryPresentationInput {
        image_media_id: None,
        expected_revision: Some(1),
        ..input
    };

    // A caller rollback removes the exact event as well as the slot change.
    for commit in [false, true] {
        let prepared = service
            .prepare_retained_category_media_assignments(
                tenant_id,
                &admin(),
                category_id,
                &clear,
                context.clone(),
                None,
                &retention,
            )
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        let saved = apply_prepared_category_media_assignments_in_tx(
            &txn,
            tenant_id,
            category_id,
            prepared,
            &events,
        )
        .await
        .unwrap();
        assert_eq!(saved.revision, 2);
        let event = SysEvents::find_by_id(image_assignment)
            .one(&txn)
            .await
            .unwrap()
            .unwrap();
        let envelope: ContractEventEnvelope = serde_json::from_value(event.payload).unwrap();
        assert_eq!(envelope.id(), image_assignment);
        assert_eq!(envelope.tenant_id(), tenant_id);
        assert_eq!(
            envelope.payload().unwrap(),
            &ContractEventPayload::TaxonomyCategoryMediaDetached(
                TaxonomyCategoryMediaDetachedEvent {
                    assignment_id: image_assignment,
                    media_id: asset
                }
            )
        );
        assert!(
            SysEvents::find_by_id(cover_assignment)
                .one(&txn)
                .await
                .unwrap()
                .is_none()
        );
        if commit {
            txn.commit().await.unwrap();
        } else {
            txn.rollback().await.unwrap();
            assert!(
                SysEvents::find_by_id(image_assignment)
                    .one(&db)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                taxonomy_category_presentation::Entity::find_by_id((tenant_id, category_id))
                    .one(&db)
                    .await
                    .unwrap()
                    .unwrap(),
                row
            );
        }
    }
    let current = taxonomy_category_presentation::Entity::find_by_id((tenant_id, category_id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.revision, 2);
    assert_eq!(current.image_assignment_id, None);
    assert_eq!(current.image_media_id, None);
    assert_eq!(current.cover_assignment_id, Some(cover_assignment));
    assert_eq!(current.cover_media_id, Some(asset));
    assert!(
        SysEvents::find_by_id(image_assignment)
            .one(&db)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(retention.0.lock().unwrap().len(), 2);
}

struct DeleteCleanup {
    refuse: bool,
}

#[async_trait]
impl
    rustok_taxonomy::TaxonomyCategoryDeleteCleanupPort<
        sea_orm::DatabaseTransaction,
        rustok_taxonomy::TaxonomyError,
    > for DeleteCleanup
{
    async fn cleanup_in_tx(
        &self,
        _txn: &sea_orm::DatabaseTransaction,
        _tenant_id: Uuid,
        _category_id: Uuid,
    ) -> TaxonomyResult<()> {
        if self.refuse {
            return Err(TaxonomyError::conflict("test cleanup refusal"));
        }
        Ok(())
    }
}

#[tokio::test]
async fn staged_category_deletion_records_both_generations_and_rolls_back_failures() {
    use sea_orm::EntityTrait;
    let (db, service) = setup().await;
    let fence = TaxonomyModule
        .migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261215_000014_fence_category_media_assignments")
        .expect("temporary fence migration");
    fence.down(&SchemaManager::new(&db)).await.unwrap();
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let events = TransactionalEventBus::new(std::sync::Arc::new(OutboxTransport::new(db.clone())));
    let deleting = TaxonomyService::with_event_bus(db.clone(), events.clone());
    let tenant_id = Uuid::new_v4();
    let asset = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant_id, [asset]);
    let retention = RecordingRetention(Default::default());
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("test"),
        "en",
        "delete",
    );
    for with_cleanup in [false, true] {
        let category_id = create_term(
            &service,
            tenant_id,
            TaxonomyTermKind::Category,
            &format!("DeleteMedia-{with_cleanup}"),
        )
        .await;
        let prepared = service
            .prepare_retained_category_media_assignments(
                tenant_id,
                &admin(),
                category_id,
                &SetTaxonomyCategoryPresentationInput {
                    icon_key: None,
                    color: None,
                    image_media_id: Some(asset.into()),
                    cover_media_id: Some(asset.into()),
                    expected_revision: Some(0),
                },
                context.clone(),
                Some(&validator),
                &retention,
            )
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        apply_prepared_category_media_assignments_in_tx(
            &txn,
            tenant_id,
            category_id,
            prepared,
            &events,
        )
        .await
        .unwrap();
        txn.commit().await.unwrap();
        let row = taxonomy_category_presentation::Entity::find_by_id((tenant_id, category_id))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let ids = [
            row.image_assignment_id.unwrap(),
            row.cover_assignment_id.unwrap(),
        ];
        assert_ne!(ids[0], ids[1]);
        assert!(matches!(
            service.delete_term(tenant_id, category_id, admin()).await,
            Err(TaxonomyError::Conflict(_))
        ));
        if with_cleanup {
            assert!(
                deleting
                    .delete_category_with_cleanup(
                        tenant_id,
                        category_id,
                        admin(),
                        &DeleteCleanup { refuse: true },
                    )
                    .await
                    .is_err()
            );
        }
        for id in ids {
            assert!(SysEvents::find_by_id(id).one(&db).await.unwrap().is_none());
        }
        assert_eq!(
            taxonomy_category_presentation::Entity::find_by_id((tenant_id, category_id))
                .one(&db)
                .await
                .unwrap()
                .unwrap(),
            row
        );
        deleting
            .delete_category_with_cleanup(
                tenant_id,
                category_id,
                admin(),
                &DeleteCleanup { refuse: false },
            )
            .await
            .unwrap();
        assert!(
            taxonomy_category_presentation::Entity::find_by_id((tenant_id, category_id))
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
        for id in ids {
            let event = SysEvents::find_by_id(id).one(&db).await.unwrap().unwrap();
            let envelope: ContractEventEnvelope = serde_json::from_value(event.payload).unwrap();
            assert_eq!(envelope.id(), id);
            assert_eq!(envelope.tenant_id(), tenant_id);
            assert_eq!(
                envelope.payload().unwrap(),
                &ContractEventPayload::TaxonomyCategoryMediaDetached(
                    TaxonomyCategoryMediaDetachedEvent {
                        assignment_id: id,
                        media_id: asset
                    }
                )
            );
        }
    }
    assert_eq!(retention.0.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn staged_category_delete_rolls_back_first_detachment_if_second_publication_conflicts() {
    use sea_orm::EntityTrait;
    let (db, service) = setup().await;
    let fence = TaxonomyModule
        .migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261215_000014_fence_category_media_assignments")
        .expect("temporary fence migration");
    fence.down(&SchemaManager::new(&db)).await.unwrap();
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let events = TransactionalEventBus::new(std::sync::Arc::new(OutboxTransport::new(db.clone())));
    let deleting = TaxonomyService::with_event_bus(db.clone(), events.clone());
    let tenant_id = Uuid::new_v4();
    let category_id = create_term(
        &service,
        tenant_id,
        TaxonomyTermKind::Category,
        "DeleteConflict",
    )
    .await;
    let asset = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant_id, [asset]);
    let retention = RecordingRetention(Default::default());
    let prepared = service
        .prepare_retained_category_media_assignments(
            tenant_id,
            &admin(),
            category_id,
            &SetTaxonomyCategoryPresentationInput {
                icon_key: None,
                color: None,
                image_media_id: Some(asset.into()),
                cover_media_id: Some(asset.into()),
                expected_revision: Some(0),
            },
            PortContext::new(
                tenant_id.to_string(),
                PortActor::service("test"),
                "en",
                "delete-conflict",
            ),
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let txn = db.begin().await.unwrap();
    apply_prepared_category_media_assignments_in_tx(
        &txn,
        tenant_id,
        category_id,
        prepared,
        &events,
    )
    .await
    .unwrap();
    txn.commit().await.unwrap();
    let row = taxonomy_category_presentation::Entity::find_by_id((tenant_id, category_id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let image_id = row.image_assignment_id.unwrap();
    let cover_id = row.cover_assignment_id.unwrap();

    // Reserve the second envelope ID with incompatible facts in this isolated
    // fixture. The first event and owner delete must not survive the conflict.
    let txn = db.begin().await.unwrap();
    let incompatible = ContractEventEnvelope::new_with_envelope_id(
        cover_id,
        tenant_id,
        None,
        TaxonomyCategoryMediaDetachedEvent {
            assignment_id: cover_id,
            media_id: Uuid::new_v4(),
        },
    )
    .unwrap();
    events
        .publish_contract_once_in_tx(&txn, incompatible)
        .await
        .unwrap();
    txn.commit().await.unwrap();

    assert!(
        deleting
            .delete_category_with_cleanup(
                tenant_id,
                category_id,
                admin(),
                &DeleteCleanup { refuse: false }
            )
            .await
            .is_err()
    );
    assert!(
        SysEvents::find_by_id(image_id)
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        SysEvents::find_by_id(cover_id)
            .one(&db)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        taxonomy_category_presentation::Entity::find_by_id((tenant_id, category_id))
            .one(&db)
            .await
            .unwrap()
            .unwrap(),
        row
    );
}

#[tokio::test]
async fn staged_backfill_protects_legacy_slots_in_bounded_pages_without_replacing_assets() {
    use sea_orm::EntityTrait;
    let (db, service) = setup().await;
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let events = TransactionalEventBus::new(std::sync::Arc::new(OutboxTransport::new(db.clone())));
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let asset = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant, [asset]);
    let foreign_validator = FakeMediaValidator::new(foreign, [asset]);
    let retention = RecordingRetention(Default::default());
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::service("test"),
        "en",
        "backfill",
    );
    let mut ids = Vec::new();
    for (scope, name, validator) in [
        (tenant, "LegacyOne", &validator),
        (tenant, "LegacyTwo", &validator),
        (foreign, "Foreign", &foreign_validator),
    ] {
        let id = create_term(&service, scope, TaxonomyTermKind::Category, name).await;
        service
            .set_category_presentation(
                scope,
                admin(),
                id,
                SetTaxonomyCategoryPresentationInput {
                    icon_key: Some("image".into()),
                    color: Some("#abc".into()),
                    image_media_id: Some(asset.into()),
                    cover_media_id: Some(asset.into()),
                    expected_revision: Some(0),
                },
                Some(validator),
            )
            .await
            .unwrap();
        if scope == tenant {
            ids.push(id);
        }
    }
    ids.sort();
    let first = service
        .backfill_category_media_assignments(
            tenant,
            &admin(),
            context.clone(),
            None,
            1,
            &retention,
            &events,
        )
        .await
        .unwrap();
    assert_eq!(first.completed, vec![ids[0]]);
    assert_eq!(first.next_after, Some(ids[0]));
    assert!(first.has_more);
    let second = service
        .backfill_category_media_assignments(
            tenant,
            &admin(),
            context.clone(),
            first.next_after,
            1,
            &retention,
            &events,
        )
        .await
        .unwrap();
    assert_eq!(second.completed, vec![ids[1]]);
    assert!(!second.has_more);
    for id in ids {
        let row = taxonomy_category_presentation::Entity::find_by_id((tenant, id))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.image_media_id, Some(asset));
        assert_eq!(row.cover_media_id, Some(asset));
        assert_eq!(row.color.as_deref(), Some("#aabbcc"));
        assert_eq!(row.revision, 2);
        assert!(row.image_assignment_id.is_some());
        assert!(row.cover_assignment_id.is_some());
        assert_ne!(row.image_assignment_id, row.cover_assignment_id);
        for assignment in [
            row.image_assignment_id.unwrap(),
            row.cover_assignment_id.unwrap(),
        ] {
            assert!(
                SysEvents::find_by_id(assignment)
                    .one(&db)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }
    let replay = service
        .backfill_category_media_assignments(
            tenant,
            &admin(),
            context,
            None,
            100,
            &retention,
            &events,
        )
        .await
        .unwrap();
    assert!(replay.completed.is_empty());
    assert!(!replay.has_more);
    assert_eq!(retention.0.lock().unwrap().len(), 4);
}

struct PartialBackfillRetention {
    calls: std::sync::Mutex<Vec<Uuid>>,
    fail_second: bool,
}

#[async_trait]
impl TaxonomyCategoryMediaRetentionPort for PartialBackfillRetention {
    async fn retain_confirmed(
        &self,
        _context: PortContext,
        _media_id: TaxonomyCategoryMediaId,
        assignment_id: Uuid,
    ) -> Result<(), PortError> {
        let mut calls = self.calls.lock().unwrap();
        calls.push(assignment_id);
        if self.fail_second && calls.len() == 2 {
            return Err(PortError::timeout(
                "media.timeout",
                "Uncertain retain outcome",
            ));
        }
        Ok(())
    }
}

#[tokio::test]
async fn staged_backfill_stops_at_partial_retain_failure_and_retries_without_skipping() {
    use rustok_taxonomy::CategoryMediaBackfillFailureKind;
    use sea_orm::EntityTrait;
    let (db, service) = setup().await;
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let events = TransactionalEventBus::new(std::sync::Arc::new(OutboxTransport::new(db.clone())));
    let tenant = Uuid::new_v4();
    let asset = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant, [asset]);
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::service("test"),
        "en",
        "backfill-retry",
    );
    let id = create_term(&service, tenant, TaxonomyTermKind::Category, "LegacyRetry").await;
    service
        .set_category_presentation(
            tenant,
            admin(),
            id,
            SetTaxonomyCategoryPresentationInput {
                icon_key: None,
                color: None,
                image_media_id: Some(asset.into()),
                cover_media_id: Some(asset.into()),
                expected_revision: Some(0),
            },
            Some(&validator),
        )
        .await
        .unwrap();
    let before = taxonomy_category_presentation::Entity::find_by_id((tenant, id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let failing = PartialBackfillRetention {
        calls: Default::default(),
        fail_second: true,
    };
    let failure = service
        .backfill_category_media_assignments(
            tenant,
            &admin(),
            context.clone(),
            None,
            1,
            &failing,
            &events,
        )
        .await
        .unwrap();
    assert!(failure.completed.is_empty());
    assert_eq!(failure.next_after, None);
    assert!(failure.has_more);
    let failed = failure.failed.unwrap();
    assert_eq!(failed.category_id, id);
    assert_eq!(failed.kind, CategoryMediaBackfillFailureKind::Unavailable);
    assert_eq!(
        taxonomy_category_presentation::Entity::find_by_id((tenant, id))
            .one(&db)
            .await
            .unwrap()
            .unwrap(),
        before
    );
    let failed_ids = failing.calls.lock().unwrap().clone();
    let retry = RecordingRetention(Default::default());
    let restarted = TaxonomyService::new(db.clone());
    let success = restarted
        .backfill_category_media_assignments(
            tenant,
            &admin(),
            context,
            failure.next_after,
            1,
            &retry,
            &events,
        )
        .await
        .unwrap();
    assert_eq!(success.completed, vec![id]);
    assert!(success.failed.is_none());
    let after = taxonomy_category_presentation::Entity::find_by_id((tenant, id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.revision, 2);
    assert_eq!(after.image_assignment_id, Some(failed_ids[0]));
    assert_eq!(after.cover_assignment_id, Some(failed_ids[1]));
    assert_eq!(
        retry
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|(_, id)| *id)
            .collect::<Vec<_>>(),
        failed_ids
    );
}

#[tokio::test]
async fn staged_retained_global_command_requires_events_before_retaining_and_keeps_fence() {
    use sea_orm::EntityTrait;
    let (db, legacy) = setup().await;
    let tenant = Uuid::new_v4();
    let id = create_term(
        &legacy,
        tenant,
        TaxonomyTermKind::Category,
        "RetainedCommand",
    )
    .await;
    let asset = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant, [asset]);
    let retention = RecordingRetention(Default::default());
    let security = admin();
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::user(security.user_id.unwrap().to_string()),
        "en",
        "retained-command",
    );
    let input = SetTaxonomyCategoryPresentationInput {
        icon_key: None,
        color: None,
        image_media_id: Some(asset.into()),
        cover_media_id: None,
        expected_revision: Some(0),
    };
    assert!(
        legacy
            .set_retained_category_presentation(
                tenant,
                &security,
                id,
                input.clone(),
                context.clone(),
                Some(&validator),
                &retention,
            )
            .await
            .is_err()
    );
    assert!(retention.0.lock().unwrap().is_empty());
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let events = TransactionalEventBus::new(std::sync::Arc::new(OutboxTransport::new(db.clone())));
    let retained = TaxonomyService::with_event_bus(db.clone(), events);
    let saved = retained
        .set_retained_category_presentation(
            tenant,
            &security,
            id,
            input,
            context.clone(),
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    assert_eq!(saved.revision, 1);
    let row = taxonomy_category_presentation::Entity::find_by_id((tenant, id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(row.image_assignment_id.is_some());
    assert!(
        retained
            .set_retained_category_presentation(
                tenant,
                &security,
                id,
                SetTaxonomyCategoryPresentationInput {
                    icon_key: None,
                    color: None,
                    image_media_id: None,
                    cover_media_id: None,
                    expected_revision: Some(1),
                },
                context,
                None,
                &retention,
            )
            .await
            .is_err()
    );
    assert_eq!(retention.0.lock().unwrap().len(), 1);
    assert_eq!(
        taxonomy_category_presentation::Entity::find_by_id((tenant, id))
            .one(&db)
            .await
            .unwrap()
            .unwrap(),
        row
    );
    assert!(
        SysEvents::find_by_id(row.image_assignment_id.unwrap())
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );
}

// Raw SQL deliberately exercises the permanent owner-local identity guard,
// without pretending that fixture assignments are confirmed Media holds.
#[tokio::test]
async fn category_media_generation_identity_is_global_and_never_reused() {
    let (db, service) = setup().await;
    let fence = TaxonomyModule
        .migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261215_000014_fence_category_media_assignments")
        .unwrap();
    // Only this isolated fixture removes the temporary detachment fence.
    fence.down(&SchemaManager::new(&db)).await.unwrap();
    let tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let first = create_term(
        &service,
        tenant,
        TaxonomyTermKind::Category,
        "FirstGeneration",
    )
    .await;
    let second = create_term(
        &service,
        tenant,
        TaxonomyTermKind::Category,
        "SecondGeneration",
    )
    .await;
    let foreign = create_term(
        &service,
        other_tenant,
        TaxonomyTermKind::Category,
        "ForeignGeneration",
    )
    .await;
    let asset = Uuid::new_v4();
    let id = Uuid::new_v4();
    let backend = db.get_database_backend();
    let insert_image = "INSERT INTO taxonomy_category_presentations (tenant_id, term_id, image_media_id, image_assignment_id, revision) VALUES ($1,$2,$3,$4,1)";
    let insert_cover = "INSERT INTO taxonomy_category_presentations (tenant_id, term_id, cover_media_id, cover_assignment_id, revision) VALUES ($1,$2,$3,$4,1)";
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        insert_image,
        vec![tenant.into(), first.into(), asset.into(), id.into()],
    ))
    .await
    .unwrap();
    for (scope, category, sql) in [
        (tenant, second, insert_image),
        (tenant, second, insert_cover),
        (other_tenant, foreign, insert_cover),
    ] {
        assert!(
            db.execute_raw(Statement::from_sql_and_values(
                backend,
                sql,
                vec![scope.into(), category.into(), asset.into(), id.into()]
            ))
            .await
            .is_err()
        );
    }
    // Existing generation cannot be rebound to another asset, even after
    // the test-only removal of the original fence.
    assert!(db.execute_raw(Statement::from_sql_and_values(backend,
        "UPDATE taxonomy_category_presentations SET image_media_id=$3, revision=2 WHERE tenant_id=$1 AND term_id=$2",
        vec![tenant.into(), first.into(), Uuid::new_v4().into()])).await.is_err());
    db.execute_raw(Statement::from_sql_and_values(backend,
        "UPDATE taxonomy_category_presentations SET image_media_id=NULL, image_assignment_id=NULL, revision=2 WHERE tenant_id=$1 AND term_id=$2",
        vec![tenant.into(), first.into()])).await.unwrap();
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            insert_cover,
            vec![tenant.into(), second.into(), asset.into(), id.into()]
        ))
        .await
        .is_err()
    );
    let fresh = Uuid::new_v4();
    let txn = db.begin().await.unwrap();
    txn.execute_raw(Statement::from_sql_and_values(
        backend,
        insert_cover,
        vec![tenant.into(), second.into(), asset.into(), fresh.into()],
    ))
    .await
    .unwrap();
    txn.rollback().await.unwrap();
    // Uncommitted reservations roll back with the presentation.
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        insert_cover,
        vec![tenant.into(), second.into(), asset.into(), fresh.into()],
    ))
    .await
    .unwrap();
    let registry = TaxonomyModule
        .migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20261215_000015_reserve_category_media_assignment_ids"
        })
        .unwrap();
    assert!(registry.down(&SchemaManager::new(&db)).await.is_err());
}

#[tokio::test]
async fn sqlite_category_media_replace_cannot_bypass_protected_identity() {
    let (db, service) = setup().await;
    let tenant = Uuid::new_v4();
    let first = create_term(&service, tenant, TaxonomyTermKind::Category, "ReplaceGuard").await;
    let second = create_term(
        &service,
        tenant,
        TaxonomyTermKind::Category,
        "DuplicateGuard",
    )
    .await;
    let asset = Uuid::new_v4();
    let assignment = Uuid::new_v4();
    let backend = db.get_database_backend();
    let insert = "INSERT INTO taxonomy_category_presentations (tenant_id, term_id, image_media_id, image_assignment_id, revision) VALUES ($1,$2,$3,$4,1)";
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        insert,
        vec![tenant.into(), first.into(), asset.into(), assignment.into()],
    ))
    .await
    .unwrap();
    assert!(db.execute_raw(Statement::from_sql_and_values(backend,
        "INSERT OR REPLACE INTO taxonomy_category_presentations (tenant_id, term_id, revision) VALUES ($1,$2,1)",
        vec![tenant.into(), first.into()])).await.is_err());
    assert!(db.execute_raw(Statement::from_sql_and_values(backend,
        "INSERT OR IGNORE INTO taxonomy_category_presentations (tenant_id, term_id, cover_media_id, cover_assignment_id, revision) VALUES ($1,$2,$3,$4,1)",
        vec![tenant.into(), second.into(), asset.into(), assignment.into()])).await.is_err());
    let current = service
        .get_category_presentation(tenant, admin(), first)
        .await
        .unwrap();
    assert_eq!(current.image_media_id, Some(asset.into()));
}

#[tokio::test]
async fn category_media_generation_migration_refuses_ambiguous_existing_ids_atomically() {
    let (db, service) = setup().await;
    let registry = TaxonomyModule
        .migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20261215_000015_reserve_category_media_assignment_ids"
        })
        .unwrap();
    let manager = SchemaManager::new(&db);
    registry.down(&manager).await.unwrap();
    let tenant = Uuid::new_v4();
    let first = create_term(&service, tenant, TaxonomyTermKind::Category, "UpgradeFirst").await;
    let second = create_term(
        &service,
        tenant,
        TaxonomyTermKind::Category,
        "UpgradeSecond",
    )
    .await;
    let asset = Uuid::new_v4();
    let assignment = Uuid::new_v4();
    let backend = db.get_database_backend();
    for id in [first, second] {
        db.execute_raw(Statement::from_sql_and_values(backend,
            "INSERT INTO taxonomy_category_presentations (tenant_id, term_id, image_media_id, image_assignment_id, revision) VALUES ($1,$2,$3,$4,1)",
            vec![tenant.into(), id.into(), asset.into(), assignment.into()])).await.unwrap();
    }
    assert!(registry.up(&manager).await.is_err());
    assert!(
        !manager
            .has_table("taxonomy_category_media_assignment_ids")
            .await
            .unwrap()
    );
    // Failed migration must not rewrite either ambiguous owner.
    for id in [first, second] {
        let current = service
            .get_category_presentation(tenant, admin(), id)
            .await
            .unwrap();
        assert_eq!(current.image_media_id, Some(asset.into()));
        assert_eq!(current.revision, 1);
    }
}

#[tokio::test]
async fn staged_retain_journal_survives_outer_rollback_and_separates_intents() {
    let (db, service) = setup().await;
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let events = TransactionalEventBus::new(std::sync::Arc::new(OutboxTransport::new(db.clone())));
    let tenant = Uuid::new_v4();
    let id = create_term(
        &service,
        tenant,
        TaxonomyTermKind::Category,
        "JournalRollback",
    )
    .await;
    let asset = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant, [asset]);
    let retention = RecordingRetention(Default::default());
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::service("journal-test"),
        "en",
        "first",
    );
    let input = SetTaxonomyCategoryPresentationInput {
        icon_key: None,
        color: None,
        image_media_id: Some(asset.into()),
        cover_media_id: None,
        expected_revision: Some(0),
    };
    let prepared = service
        .prepare_retained_category_media_assignments(
            tenant,
            &admin(),
            id,
            &input,
            context.clone(),
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let first = retention.0.lock().unwrap()[0].1;
    let backend = db.get_database_backend();
    let pending = db
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            "SELECT committed FROM taxonomy_category_media_retain_attempts WHERE assignment_id=$1",
            vec![first.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert!(!pending.try_get::<bool>("", "committed").unwrap());
    let txn = db.begin().await.unwrap();
    apply_prepared_category_media_assignments_in_tx(&txn, tenant, id, prepared, &events)
        .await
        .unwrap();
    let staged = txn
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            "SELECT committed FROM taxonomy_category_media_retain_attempts WHERE assignment_id=$1",
            vec![first.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert!(staged.try_get::<bool>("", "committed").unwrap());
    txn.rollback().await.unwrap();

    // Different normalized intent and actor must not reuse the candidate.
    let alternative = SetTaxonomyCategoryPresentationInput {
        color: Some("#112233".into()),
        ..input.clone()
    };
    let _other = service
        .prepare_retained_category_media_assignments(
            tenant,
            &admin(),
            id,
            &alternative,
            context.clone(),
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let other_context = PortContext::new(
        tenant.to_string(),
        PortActor::service("other-actor"),
        "en",
        "other",
    );
    let _other_actor = service
        .prepare_retained_category_media_assignments(
            tenant,
            &admin(),
            id,
            &input,
            other_context,
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let restarted = TaxonomyService::new(db.clone());
    let retry = restarted
        .prepare_retained_category_media_assignments(
            tenant,
            &admin(),
            id,
            &input,
            context,
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let calls = retention.0.lock().unwrap().clone();
    assert_eq!(calls.len(), 4);
    assert_ne!(calls[1].1, first);
    assert_ne!(calls[2].1, first);
    assert_ne!(calls[1].1, calls[2].1);
    assert_eq!(calls[3].1, first);
    let txn = db.begin().await.unwrap();
    apply_prepared_category_media_assignments_in_tx(&txn, tenant, id, retry, &events)
        .await
        .unwrap();
    txn.commit().await.unwrap();
    for (index, (_, assignment)) in calls.into_iter().take(3).enumerate() {
        let row = db.query_one_raw(Statement::from_sql_and_values(backend,
            "SELECT committed FROM taxonomy_category_media_retain_attempts WHERE assignment_id=$1",
            vec![assignment.into()])).await.unwrap().unwrap();
        assert_eq!(row.try_get::<bool>("", "committed").unwrap(), index == 0);
    }
}

#[tokio::test]
async fn retired_retain_group_fences_old_preparation_and_replay_preserves_successor() {
    use rustok_taxonomy::CategoryMediaRetainState;
    let (db, service) = setup().await;
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let events = TransactionalEventBus::new(std::sync::Arc::new(OutboxTransport::new(db.clone())));
    let tenant = Uuid::new_v4();
    let id = create_term(&service, tenant, TaxonomyTermKind::Category, "Retire").await;
    let asset = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant, [asset]);
    let retention = RecordingRetention(Default::default());
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::service("retirement-test"),
        "en",
        "first",
    );
    let input = SetTaxonomyCategoryPresentationInput {
        icon_key: None,
        color: None,
        image_media_id: Some(asset.into()),
        cover_media_id: Some(asset.into()),
        expected_revision: Some(0),
    };
    let old = service
        .prepare_retained_category_media_assignments(
            tenant,
            &admin(),
            id,
            &input,
            context.clone(),
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let first = retention.0.lock().unwrap()[0].1;
    assert!(
        service
            .retire_category_media_retain_attempt(
                tenant,
                &SecurityContext::public_read(),
                &context,
                first,
            )
            .await
            .is_err()
    );
    service
        .retire_category_media_retain_attempt(tenant, &admin(), &context, first)
        .await
        .unwrap();
    let page = service
        .list_category_media_retain_attempts(tenant, &admin(), &context, None, 50)
        .await
        .unwrap();
    assert_eq!(page.attempts.len(), 2);
    assert!(
        page.attempts
            .iter()
            .all(|a| a.state == CategoryMediaRetainState::Retired)
    );
    let txn = db.begin().await.unwrap();
    assert!(
        apply_prepared_category_media_assignments_in_tx(&txn, tenant, id, old, &events)
            .await
            .is_err()
    );
    txn.rollback().await.unwrap();
    let fresh = service
        .prepare_retained_category_media_assignments(
            tenant,
            &admin(),
            id,
            &input,
            context.clone(),
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let calls = retention.0.lock().unwrap().clone();
    assert_eq!(calls.len(), 4);
    assert_ne!(calls[0].1, calls[2].1);
    assert_ne!(calls[1].1, calls[3].1);
    service
        .retire_category_media_retain_attempt(tenant, &admin(), &context, first)
        .await
        .unwrap();
    let txn = db.begin().await.unwrap();
    apply_prepared_category_media_assignments_in_tx(&txn, tenant, id, fresh, &events)
        .await
        .unwrap();
    txn.commit().await.unwrap();
    assert!(
        service
            .retire_category_media_retain_attempt(tenant, &admin(), &context, calls[2].1,)
            .await
            .is_err()
    );
    let page = service
        .list_category_media_retain_attempts(tenant, &admin(), &context, None, 50)
        .await
        .unwrap();
    assert_eq!(
        page.attempts
            .iter()
            .filter(|a| a.state == CategoryMediaRetainState::Committed)
            .count(),
        2
    );
    assert_eq!(
        page.attempts
            .iter()
            .filter(|a| a.state == CategoryMediaRetainState::Retired)
            .count(),
        2
    );
}

struct RecordingRetiredCleanup {
    calls: std::sync::Mutex<Vec<(Uuid, Uuid, Uuid)>>,
}

#[async_trait]
impl rustok_taxonomy::TaxonomyCategoryMediaCleanupPort for RecordingRetiredCleanup {
    async fn release_retired_confirmed(
        &self,
        proof: &rustok_taxonomy::RetiredCategoryMediaAssignment,
    ) -> Result<(), PortError> {
        let mut calls = self.calls.lock().unwrap();
        calls.push((proof.tenant_id(), proof.assignment_id(), proof.media_id()));
        if calls.len() == 1 {
            return Err(PortError::unavailable("media.unknown", "Unknown result"));
        }
        Ok(())
    }
}

#[tokio::test]
async fn retired_cleanup_requires_proof_and_replays_unknown_outcome() {
    use rustok_taxonomy::CategoryMediaRetainState;
    let (db, service) = setup().await;
    let tenant = Uuid::new_v4();
    let id = create_term(&service, tenant, TaxonomyTermKind::Category, "Cleanup").await;
    let asset = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant, [asset]);
    let retention = RecordingRetention(Default::default());
    let cleanup = RecordingRetiredCleanup {
        calls: Default::default(),
    };
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::service("cleanup-test"),
        "en",
        "first",
    );
    let input = SetTaxonomyCategoryPresentationInput {
        icon_key: None,
        color: None,
        image_media_id: Some(asset.into()),
        cover_media_id: None,
        expected_revision: Some(0),
    };
    let _old = service
        .prepare_retained_category_media_assignments(
            tenant,
            &admin(),
            id,
            &input,
            context.clone(),
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let assignment = retention.0.lock().unwrap()[0].1;
    assert!(
        service
            .cleanup_retired_category_media_assignment(
                tenant,
                &admin(),
                &context,
                assignment,
                &cleanup,
            )
            .await
            .is_err()
    );
    assert!(cleanup.calls.lock().unwrap().is_empty());
    service
        .retire_category_media_retain_attempt(tenant, &admin(), &context, assignment)
        .await
        .unwrap();
    assert!(
        service
            .cleanup_retired_category_media_assignment(
                tenant,
                &SecurityContext::public_read(),
                &context,
                assignment,
                &cleanup,
            )
            .await
            .is_err()
    );
    assert!(
        service
            .cleanup_retired_category_media_assignment(
                tenant,
                &admin(),
                &context,
                assignment,
                &cleanup,
            )
            .await
            .is_err()
    );
    let page = service
        .list_category_media_retain_attempts(tenant, &admin(), &context, None, 50)
        .await
        .unwrap();
    assert_eq!(page.attempts[0].state, CategoryMediaRetainState::Retired);
    let restarted = TaxonomyService::new(db);
    restarted
        .cleanup_retired_category_media_assignment(tenant, &admin(), &context, assignment, &cleanup)
        .await
        .unwrap();
    restarted
        .cleanup_retired_category_media_assignment(tenant, &admin(), &context, assignment, &cleanup)
        .await
        .unwrap();
    assert_eq!(
        *cleanup.calls.lock().unwrap(),
        vec![(tenant, assignment, asset); 2]
    );
    let page = restarted
        .list_category_media_retain_attempts(tenant, &admin(), &context, None, 50)
        .await
        .unwrap();
    assert_eq!(page.attempts[0].state, CategoryMediaRetainState::Released);
}

#[tokio::test]
async fn deleted_category_pending_group_can_be_retired_and_cleaned_without_a_live_owner() {
    use rustok_taxonomy::CategoryMediaRetainState;
    let (db, service) = setup().await;
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let events = TransactionalEventBus::new(std::sync::Arc::new(OutboxTransport::new(db.clone())));
    let tenant = Uuid::new_v4();
    let category = create_term(
        &service,
        tenant,
        TaxonomyTermKind::Category,
        "DeletedPending",
    )
    .await;
    let asset = Uuid::new_v4();
    let validator = FakeMediaValidator::new(tenant, [asset]);
    let retention = RecordingRetention(Default::default());
    let cleanup = RecordingRetiredCleanup {
        calls: Default::default(),
    };
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::service("deleted-retain-test"),
        "en",
        "first",
    );
    let input = SetTaxonomyCategoryPresentationInput {
        icon_key: None,
        color: None,
        image_media_id: Some(asset.into()),
        cover_media_id: Some(asset.into()),
        expected_revision: Some(0),
    };
    let old = service
        .prepare_retained_category_media_assignments(
            tenant,
            &admin(),
            category,
            &input,
            context.clone(),
            Some(&validator),
            &retention,
        )
        .await
        .unwrap();
    let calls = retention.0.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    service
        .delete_category_with_cleanup(tenant, category, admin(), &DeleteCleanup { refuse: false })
        .await
        .unwrap();
    let page = service
        .list_category_media_retain_attempts(tenant, &admin(), &context, None, 50)
        .await
        .unwrap();
    assert_eq!(page.attempts.len(), 2);
    assert!(
        page.attempts
            .iter()
            .all(|a| a.state == CategoryMediaRetainState::PendingStale)
    );
    let foreign = Uuid::new_v4();
    let foreign_context = PortContext::new(
        foreign.to_string(),
        PortActor::service("deleted-retain-test"),
        "en",
        "foreign",
    );
    assert!(
        service
            .retire_category_media_retain_attempt(foreign, &admin(), &foreign_context, calls[0].1)
            .await
            .is_err()
    );
    service
        .retire_category_media_retain_attempt(tenant, &admin(), &context, calls[0].1)
        .await
        .unwrap();
    service
        .retire_category_media_retain_attempt(tenant, &admin(), &context, calls[1].1)
        .await
        .unwrap();
    let txn = db.begin().await.unwrap();
    assert!(
        apply_prepared_category_media_assignments_in_tx(&txn, tenant, category, old, &events)
            .await
            .is_err()
    );
    txn.rollback().await.unwrap();
    let page = service
        .list_category_media_retain_attempts(tenant, &admin(), &context, None, 50)
        .await
        .unwrap();
    assert!(
        page.attempts
            .iter()
            .all(|a| a.state == CategoryMediaRetainState::Retired)
    );

    assert!(
        service
            .cleanup_retired_category_media_assignment(
                tenant,
                &admin(),
                &context,
                calls[0].1,
                &cleanup,
            )
            .await
            .is_err()
    );
    let restarted = TaxonomyService::new(db);
    for (_, assignment) in &calls {
        restarted
            .cleanup_retired_category_media_assignment(
                tenant,
                &admin(),
                &context,
                *assignment,
                &cleanup,
            )
            .await
            .unwrap();
    }
    let page = restarted
        .list_category_media_retain_attempts(tenant, &admin(), &context, None, 50)
        .await
        .unwrap();
    assert_eq!(page.attempts.len(), 2);
    assert!(
        page.attempts
            .iter()
            .all(|a| a.state == CategoryMediaRetainState::Released)
    );
}
