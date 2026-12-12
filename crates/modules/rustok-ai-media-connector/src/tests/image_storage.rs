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
use rustok_core::{ModuleRuntimeExtensions, module::RusToKModule};
use rustok_media::MediaService;
use rustok_outbox_storage::SysEventsMigration;
use rustok_storage::{LocalStorageConfig, StorageRuntime};
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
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
            decisions: ["ai", "media", "ai_media_connector"]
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
async fn connector_checks_owner_policy_and_persists_a_localized_asset() {
    let directory = tempfile::tempdir().unwrap();
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.path().to_string_lossy().into_owned(),
        base_url: "https://assets.example.test/media".to_owned(),
        fsync: false,
    })
    .unwrap();
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared(
        "PRAGMA foreign_keys = ON; CREATE TABLE tenants (id UUID PRIMARY KEY); CREATE TABLE users (id UUID PRIMARY KEY)",
    ).await.unwrap();
    let manager = SchemaManager::new(&db);
    SysEventsMigration.up(&manager).await.unwrap();
    for migration in rustok_media::migrations::migrations() {
        migration.up(&manager).await.unwrap();
    }
    let operator = GeneratedImageActor {
        tenant_id: Uuid::new_v4(),
        user_id: Uuid::new_v4(),
        permissions: &[Permission::MEDIA_CREATE, Permission::MEDIA_UPDATE],
    };
    for (table, id) in [("tenants", operator.tenant_id), ("users", operator.user_id)] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!("INSERT INTO {table} (id) VALUES (?)"),
            [id.into()],
        ))
        .await
        .unwrap();
    }
    let policy = Arc::new(TenantPolicy {
        tenant: operator.tenant_id,
        enabled: AtomicBool::new(true),
    });
    let mut extensions = ModuleRuntimeExtensions::default();
    let module = crate::AiMediaConnectorModule;
    module.register_runtime_extensions(&mut extensions).unwrap();
    assert!(module.register_runtime_extensions(&mut extensions).is_err());
    let factory = extensions.get::<SharedGeneratedImageSinkFactory>().unwrap();
    let incomplete = HostRuntimeContext::new(db.clone()).with_shared_value(storage.clone());
    assert!((factory.0)(&incomplete).is_none());
    let host = incomplete.with_shared_value(SharedModuleEffectivePolicyReader(policy.clone()));
    let sink = (factory.0)(&host).unwrap();
    let media = MediaService::new(db.clone(), storage);

    sink.check_admission(&operator).await.unwrap();
    policy.enabled.store(false, Ordering::SeqCst);
    assert_eq!(
        sink.save(&operator, asset()).await.err().unwrap().code,
        "ai_media_connector_disabled"
    );
    policy.enabled.store(true, Ordering::SeqCst);
    let denied = GeneratedImageActor {
        permissions: &[Permission::MEDIA_CREATE],
        ..operator
    };
    assert_eq!(
        sink.check_admission(&denied).await.unwrap_err().code,
        "ai_media_permission_denied"
    );
    db.execute_unprepared(
        "CREATE TRIGGER reject_initial_image_translation BEFORE INSERT ON media_translations
         WHEN NEW.title = 'Reject' BEGIN SELECT RAISE(ABORT, 'fixture rejection'); END;",
    )
    .await
    .unwrap();
    let mut invalid = asset();
    invalid.title = Some("Reject".into());
    assert_eq!(
        sink.save(&operator, invalid).await.err().unwrap().code,
        "ai_media_store_failed"
    );
    assert_eq!(media.list(operator.tenant_id, 10, 0).await.unwrap().1, 0);

    let receipt = sink.save(&operator, asset()).await.unwrap();
    assert_eq!(receipt.translation.locale, "ru");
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
}
