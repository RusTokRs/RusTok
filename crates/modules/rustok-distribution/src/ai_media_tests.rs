use crate::ai_integration::fixtures;
use rustok_core::ModuleRegistry;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use rustok_ai::generated_image_sink::{
    GeneratedImage, GeneratedImageActor, SharedGeneratedImageSinkFactory,
};
use rustok_api::{
    HostRuntimeContext, Permission,
    module_policy::{
        ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
        ModuleEffectivePolicyReaderError, ModuleEffectivePolicyView,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_media::MediaService;
use rustok_outbox_storage::SysEventsMigration;
use rustok_storage::{LocalStorageConfig, StorageRuntime};
use sea_orm::{ConnectionTrait, Database};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

struct TenantPolicy {
    tenant: Uuid,
    enabled: AtomicBool,
}

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for TenantPolicy {
    async fn resolve(
        &self,
        tenant_id: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        if tenant_id != self.tenant {
            return Err(ModuleEffectivePolicyReaderError::Unavailable);
        }
        let policy_revision = "connector-fixture".to_owned();
        Ok(ModuleEffectivePolicyView {
            decisions: ["ai", "media"]
                .into_iter()
                .map(|slug| ModuleEffectivePolicyDecisionView {
                    module_slug: slug.to_owned(),
                    enabled: slug != "media" || self.enabled.load(Ordering::SeqCst),
                    selection_source:
                        rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault,
                    policy_revision: policy_revision.clone(),
                    denial_reasons: vec![],
                })
                .collect(),
            policy_revision,
        })
    }
}

fn asset() -> GeneratedImage {
    GeneratedImage {
        file_name: "hero.png".to_owned(),
        mime_type: "image/png".to_owned(),
        bytes: STANDARD.decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
        ).unwrap(),
        locale: "ru".to_owned(),
        title: Some("Hero".to_owned()),
        alt_text: Some("An image".to_owned()),
        caption: None,
    }
}

#[tokio::test]
async fn binding_checks_owner_policy_and_persists_a_localized_asset() {
    let directory = tempfile::tempdir().unwrap();
    let storage = StorageRuntime::local(&LocalStorageConfig {
        // Let Storage create its own private root even under a group-writable umask.
        base_dir: directory
            .path()
            .join("media")
            .to_string_lossy()
            .into_owned(),
        base_url: "https://assets.example.test/media".to_owned(),
        fsync: false,
    })
    .unwrap();
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared(
        "PRAGMA foreign_keys = ON; CREATE TABLE tenants (id UUID PRIMARY KEY, is_active BOOLEAN NOT NULL DEFAULT TRUE); CREATE TABLE users (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, status TEXT NOT NULL DEFAULT 'active')",
    ).await.unwrap();
    let manager = SchemaManager::new(&db);
    SysEventsMigration.up(&manager).await.unwrap();
    for migration in rustok_media::migrations::migrations() {
        migration.up(&manager).await.unwrap();
    }
    let operator = GeneratedImageActor {
        run_id: Uuid::new_v4(),
        tenant_id: Uuid::new_v4(),
        user_id: Uuid::new_v4(),
        permissions: &[Permission::MEDIA_CREATE, Permission::MEDIA_UPDATE],
    };
    fixtures::prepare(&db, "media", "ai.media_images").await;
    fixtures::execute(
        &db,
        "INSERT INTO tenants (id) VALUES (?)",
        [operator.tenant_id.into()],
    )
    .await;
    fixtures::grant(
        &db,
        operator.tenant_id,
        operator.user_id,
        "manager",
        operator.permissions,
    )
    .await;
    let policy = Arc::new(TenantPolicy {
        tenant: operator.tenant_id,
        enabled: AtomicBool::new(true),
    });
    let ai_only = ModuleRegistry::new().register(rustok_ai::AiModule);
    let owner_only = ModuleRegistry::new().register(rustok_media::MediaModule);
    for registry in [ai_only, owner_only] {
        let extensions = crate::build_runtime_extensions(&registry).unwrap();
        assert!(!extensions.contains::<SharedGeneratedImageSinkFactory>());
    }
    let registry = ModuleRegistry::new()
        .register(rustok_ai::AiModule)
        .register(rustok_media::MediaModule);
    let mut extensions = crate::build_runtime_extensions(&registry).unwrap();
    assert!(super::register(&mut extensions).is_err());
    let factory = extensions.get::<SharedGeneratedImageSinkFactory>().unwrap();
    let incomplete = fixtures::owner_readers(
        extensions
            .apply_to_host_runtime(HostRuntimeContext::new(db.clone()))
            .with_shared_value(storage.clone()),
        &db,
    );
    assert!((factory.0)(&incomplete).is_none());
    let host = incomplete.with_shared_value(SharedModuleEffectivePolicyReader(policy.clone()));
    assert!(
        (factory.0)(
            &fixtures::owner_readers(HostRuntimeContext::new(db.clone()), &db)
                .with_shared_value(SharedModuleEffectivePolicyReader(policy.clone()))
        )
        .is_none()
    );
    let sink = (factory.0)(&host).unwrap();
    let media = MediaService::new(db.clone(), storage);

    sink.check_admission(&operator).await.unwrap();
    policy.enabled.store(false, Ordering::SeqCst);
    assert_eq!(
        sink.save(&operator, asset()).await.err().unwrap().code,
        "ai_integration.disabled"
    );
    policy.enabled.store(true, Ordering::SeqCst);
    let denied = GeneratedImageActor {
        permissions: &[Permission::MEDIA_CREATE],
        ..operator
    };
    assert_eq!(
        sink.check_admission(&denied).await.unwrap_err().code,
        "ai_integration.permission_denied"
    );
    db.execute_unprepared(
        "CREATE TRIGGER reject_initial_image_translation BEFORE INSERT ON media_translations
         WHEN NEW.title = 'Reject' BEGIN SELECT RAISE(ABORT, 'fixture rejection'); END;",
    )
    .await
    .unwrap();
    let rejected_run = GeneratedImageActor {
        run_id: Uuid::new_v4(),
        ..operator
    };
    let mut invalid = asset();
    invalid.title = Some("Reject".into());
    assert_eq!(
        sink.save(&rejected_run, invalid).await.err().unwrap().code,
        "media.import_unavailable"
    );
    assert_eq!(media.list(operator.tenant_id, 10, 0).await.unwrap().1, 0);

    fixtures::set_intent(&db, operator.tenant_id, "media_images", "disabled").await;
    assert_eq!(
        sink.save(&operator, asset()).await.err().unwrap().code,
        "ai_integration.disabled"
    );
    fixtures::set_intent(&db, operator.tenant_id, "media_images", "enabled").await;
    let invalid_locale_run = GeneratedImageActor {
        run_id: Uuid::new_v4(),
        ..operator
    };
    let mut invalid_locale = asset();
    invalid_locale.locale = "bad/locale".into();
    assert_eq!(
        sink.save(&invalid_locale_run, invalid_locale)
            .await
            .err()
            .unwrap()
            .kind,
        rustok_api::PortErrorKind::Validation
    );
    assert_eq!(media.list(operator.tenant_id, 10, 0).await.unwrap().1, 0);
    let receipt = sink.save(&operator, asset()).await.unwrap();
    assert_eq!(receipt.translation.locale, "ru");
    // Simulate the first response being lost before the caller recorded it.
    let replay = sink.save(&operator, asset()).await.unwrap();
    assert_eq!(replay.media_item.id, receipt.media_item.id);
    assert_eq!(replay.translation.id, receipt.translation.id);
    assert_eq!(media.list(operator.tenant_id, 10, 0).await.unwrap().1, 1);
    let mut changed = asset();
    changed.title = Some("Different request".into());
    let conflict = sink.save(&operator, changed).await.err().unwrap();
    assert_eq!(conflict.kind, rustok_api::PortErrorKind::Conflict);
    let stored = media
        .get(operator.tenant_id, receipt.media_item.id)
        .await
        .unwrap();
    assert_eq!(stored.owner_module, "ai");
    assert_eq!(stored.uploaded_by, Some(operator.user_id));
    let translations = media
        .get_translations(operator.tenant_id, stored.id)
        .await
        .unwrap();
    assert_eq!(translations[0].id, receipt.translation.id);
    assert_eq!(translations[0].title.as_deref(), Some("Hero"));
    assert!(media.get(Uuid::new_v4(), stored.id).await.is_err());
    db.execute_unprepared("DELETE FROM role_permissions")
        .await
        .unwrap();
    assert_eq!(
        sink.save(&operator, asset()).await.err().unwrap().code,
        "ai_integration.permission_denied"
    );
}
