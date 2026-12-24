//! Transport-agnostic orchestration helpers for Flex attached mode.

use async_trait::async_trait;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use rustok_core::field_schema::FlexError;
use rustok_events::EventEnvelope;

use crate::registry::{
    CreateFieldDefinitionCommand, FieldDefRegistry, FieldDefinitionView,
    UpdateFieldDefinitionCommand,
};

/// Optional cache abstraction used by orchestration helpers.
#[async_trait]
pub trait FieldDefinitionCachePort: Send + Sync {
    async fn get(&self, tenant_id: Uuid, entity_type: &str) -> Option<Vec<FieldDefinitionView>>;
    async fn set(&self, tenant_id: Uuid, entity_type: &str, rows: Vec<FieldDefinitionView>);
    async fn invalidate(&self, tenant_id: Uuid, entity_type: &str);

    /// Optional generation token to protect against late fills after concurrent invalidation.
    async fn generation(&self, _tenant_id: Uuid, _entity_type: &str) -> Option<u64> {
        None
    }

    /// Set cached rows only if the cache generation still matches the recorded generation token.
    async fn set_if_generation(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        rows: Vec<FieldDefinitionView>,
        generation: u64,
    ) {
        let _ = generation;
        self.set(tenant_id, entity_type, rows).await;
    }
}

pub async fn list_field_definitions(
    registry: &FieldDefRegistry,
    db: &DatabaseConnection,
    tenant_id: Uuid,
    entity_type: &str,
) -> Result<Vec<FieldDefinitionView>, FlexError> {
    let service = registry.get(entity_type)?;
    service.list_all(db, tenant_id).await
}

pub async fn list_field_definitions_with_cache(
    registry: &FieldDefRegistry,
    db: &DatabaseConnection,
    cache: &dyn FieldDefinitionCachePort,
    tenant_id: Uuid,
    entity_type: &str,
) -> Result<Vec<FieldDefinitionView>, FlexError> {
    // The registry is the admission authority. A retained cache entry must
    // not make a donor available after its owner leaves the composition.
    let service = registry.get(entity_type)?;
    if let Some(rows) = cache.get(tenant_id, entity_type).await {
        return Ok(rows);
    }

    let generation = cache.generation(tenant_id, entity_type).await;
    let rows = service.list_all(db, tenant_id).await?;
    if let Some(token) = generation {
        cache
            .set_if_generation(tenant_id, entity_type, rows.clone(), token)
            .await;
    } else {
        cache.set(tenant_id, entity_type, rows.clone()).await;
    }

    Ok(rows)
}

pub async fn invalidate_field_definition_cache(
    cache: &dyn FieldDefinitionCachePort,
    tenant_id: Uuid,
    entity_type: &str,
) {
    cache.invalidate(tenant_id, entity_type).await;
}

pub async fn find_field_definition(
    registry: &FieldDefRegistry,
    db: &DatabaseConnection,
    tenant_id: Uuid,
    entity_type: &str,
    id: Uuid,
) -> Result<Option<FieldDefinitionView>, FlexError> {
    let service = registry.get(entity_type)?;
    service.find_by_id(db, tenant_id, id).await
}

pub async fn reorder_field_definitions(
    registry: &FieldDefRegistry,
    db: &DatabaseConnection,
    tenant_id: Uuid,
    entity_type: &str,
    ids: &[Uuid],
) -> Result<Vec<FieldDefinitionView>, FlexError> {
    let service = registry.get(entity_type)?;
    service.reorder(db, tenant_id, ids).await
}

pub async fn create_field_definition(
    registry: &FieldDefRegistry,
    db: &DatabaseConnection,
    tenant_id: Uuid,
    entity_type: &str,
    actor_id: Option<Uuid>,
    input: CreateFieldDefinitionCommand,
) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
    let service = registry.get(entity_type)?;
    service.create(db, tenant_id, actor_id, input).await
}

pub async fn update_field_definition(
    registry: &FieldDefRegistry,
    db: &DatabaseConnection,
    tenant_id: Uuid,
    entity_type: &str,
    actor_id: Option<Uuid>,
    id: Uuid,
    input: UpdateFieldDefinitionCommand,
) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
    let service = registry.get(entity_type)?;
    service.update(db, tenant_id, actor_id, id, input).await
}

pub async fn deactivate_field_definition(
    registry: &FieldDefRegistry,
    db: &DatabaseConnection,
    tenant_id: Uuid,
    entity_type: &str,
    actor_id: Option<Uuid>,
    id: Uuid,
) -> Result<EventEnvelope, FlexError> {
    let service = registry.get(entity_type)?;
    service.deactivate(db, tenant_id, actor_id, id).await
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use async_trait::async_trait;
    use sea_orm::{Database, DatabaseConnection};
    use serde_json::json;
    use uuid::Uuid;

    use rustok_core::field_schema::FlexError;
    use rustok_events::EventEnvelope;

    use crate::registry::{
        CreateFieldDefinitionCommand, FieldDefRegistry, FieldDefinitionService,
        FieldDefinitionView, UpdateFieldDefinitionCommand,
    };

    use super::{FieldDefinitionCachePort, list_field_definitions_with_cache};

    #[derive(Default)]
    struct InMemoryCache {
        rows: std::sync::Mutex<Option<Vec<FieldDefinitionView>>>,
    }

    #[async_trait]
    impl FieldDefinitionCachePort for InMemoryCache {
        async fn get(
            &self,
            _tenant_id: Uuid,
            _entity_type: &str,
        ) -> Option<Vec<FieldDefinitionView>> {
            self.rows.lock().expect("cache lock").clone()
        }

        async fn set(&self, _tenant_id: Uuid, _entity_type: &str, rows: Vec<FieldDefinitionView>) {
            *self.rows.lock().expect("cache lock") = Some(rows);
        }

        async fn invalidate(&self, _tenant_id: Uuid, _entity_type: &str) {
            *self.rows.lock().expect("cache lock") = None;
        }
    }

    struct MockService {
        entity_type: &'static str,
        calls: Arc<AtomicUsize>,
        rows: Vec<FieldDefinitionView>,
    }

    #[async_trait]
    impl FieldDefinitionService for MockService {
        fn entity_type(&self) -> &'static str {
            self.entity_type
        }

        async fn list_all(
            &self,
            _db: &DatabaseConnection,
            _tenant_id: Uuid,
        ) -> Result<Vec<FieldDefinitionView>, FlexError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.rows.clone())
        }

        async fn list_active(
            &self,
            _db: &DatabaseConnection,
            _tenant_id: Uuid,
        ) -> Result<Vec<FieldDefinitionView>, FlexError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .rows
                .iter()
                .filter(|row| row.is_active)
                .take(flex_ports::MAX_FLEX_ATTACHED_FIELDS + 1)
                .cloned()
                .collect())
        }

        async fn find_by_id(
            &self,
            _db: &DatabaseConnection,
            _tenant_id: Uuid,
            _id: Uuid,
        ) -> Result<Option<FieldDefinitionView>, FlexError> {
            Ok(None)
        }

        async fn reorder(
            &self,
            _db: &DatabaseConnection,
            _tenant_id: Uuid,
            _ids: &[Uuid],
        ) -> Result<Vec<FieldDefinitionView>, FlexError> {
            Ok(Vec::new())
        }

        async fn create(
            &self,
            _db: &DatabaseConnection,
            _tenant_id: Uuid,
            _actor_id: Option<Uuid>,
            _input: CreateFieldDefinitionCommand,
        ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
            Err(FlexError::Database("not used in test".to_string()))
        }

        async fn update(
            &self,
            _db: &DatabaseConnection,
            _tenant_id: Uuid,
            _actor_id: Option<Uuid>,
            _id: Uuid,
            _input: UpdateFieldDefinitionCommand,
        ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
            Err(FlexError::Database("not used in test".to_string()))
        }

        async fn deactivate(
            &self,
            _db: &DatabaseConnection,
            _tenant_id: Uuid,
            _actor_id: Option<Uuid>,
            _id: Uuid,
        ) -> Result<EventEnvelope, FlexError> {
            Err(FlexError::Database("not used in test".to_string()))
        }
    }

    fn sample_view() -> FieldDefinitionView {
        FieldDefinitionView {
            id: Uuid::new_v4(),
            field_key: "nickname".to_string(),
            field_type: "text".to_string(),
            label: json!({"en": "Nickname"}),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position: 0,
            is_active: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    async fn test_db() -> DatabaseConnection {
        Database::connect("sqlite::memory:")
            .await
            .expect("sqlite memory db")
    }

    #[test]
    fn duplicate_or_invalid_definition_donor_cannot_override_selected_owner() {
        let provider = |entity_type| -> Arc<dyn FieldDefinitionService> {
            Arc::new(MockService {
                entity_type,
                calls: Arc::new(AtomicUsize::new(0)),
                rows: Vec::new(),
            })
        };
        let mut registry = FieldDefRegistry::new();
        let first = provider("external.item");
        registry.register(first.clone()).unwrap();
        assert!(registry.register(provider("external.item")).is_err());
        assert!(registry.register(provider("external..item")).is_err());
        assert!(Arc::ptr_eq(&registry.get("external.item").unwrap(), &first));
        assert!(registry.get("external..item").is_err());
    }

    #[tokio::test]
    async fn list_with_cache_hits_service_once_and_uses_cache_afterwards() {
        let db = test_db().await;
        let tenant_id = Uuid::new_v4();
        let mut registry = FieldDefRegistry::new();
        let calls = Arc::new(AtomicUsize::new(0));
        registry
            .register(Arc::new(MockService {
                entity_type: "user",
                calls: calls.clone(),
                rows: vec![sample_view()],
            }))
            .unwrap();
        let cache = InMemoryCache::default();

        let first = list_field_definitions_with_cache(&registry, &db, &cache, tenant_id, "user")
            .await
            .expect("first call");
        let second = list_field_definitions_with_cache(&registry, &db, &cache, tenant_id, "user")
            .await
            .expect("second call");

        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cached_definitions_do_not_admit_an_unregistered_donor() {
        let db = test_db().await;
        let tenant_id = Uuid::new_v4();
        let registry = FieldDefRegistry::new();
        let cache = InMemoryCache::default();
        cache.set(tenant_id, "product", vec![sample_view()]).await;

        let error = list_field_definitions_with_cache(&registry, &db, &cache, tenant_id, "product")
            .await
            .expect_err("retained cache must not admit an unregistered donor");

        assert!(matches!(error, FlexError::UnknownEntityType(name) if name == "product"));
    }

    #[tokio::test]
    async fn list_with_cache_returns_unknown_entity_type_for_missing_route() {
        let db = test_db().await;
        let tenant_id = Uuid::new_v4();
        let registry = FieldDefRegistry::new();
        let cache = InMemoryCache::default();

        let err = list_field_definitions_with_cache(&registry, &db, &cache, tenant_id, "unknown")
            .await
            .expect_err("unknown entity type should fail");

        assert!(matches!(err, FlexError::UnknownEntityType(_)));
    }
}
