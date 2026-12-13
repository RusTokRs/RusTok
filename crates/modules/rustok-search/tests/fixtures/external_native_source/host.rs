use rustok_core::{
    ModuleEventListenerContext, ModuleRegistry, RusToKModule,
    search_projection::search_projection_source_registry_from_extensions,
};
use rustok_events::{DomainEvent, ValidateEvent};
use rustok_search::SearchModule;
use sea_orm::{DbBackend, MockDatabase};
use third_party_classifieds::{Classifieds, SLUG};

fn main() {
    let registry = ModuleRegistry::new()
        .register(Classifieds)
        .register(SearchModule);
    let mut extensions = registry.build_runtime_extensions().unwrap();
    assert!(
        Classifieds
            .register_runtime_extensions(&mut extensions)
            .is_err()
    );
    let sources = search_projection_source_registry_from_extensions(&extensions).unwrap();
    assert_eq!(sources.source_modules(), vec![SLUG]);
    let db = MockDatabase::new(DbBackend::Postgres).into_connection();
    let source = sources
        .build_with_extensions(SLUG, db.clone(), &extensions)
        .unwrap();
    assert_eq!(source.reindex_entity_type(), Some("classified_ad"));
    let ctx = ModuleEventListenerContext {
        db,
        extensions: &extensions,
    };
    let handlers = registry.build_event_listeners(&ctx);
    let event = |slug: &str| DomainEvent::ReindexRequested {
        target_type: format!("source:{slug}"),
        target_id: None,
    };
    assert!(event(SLUG).validate().is_ok());
    assert!(event(&"a".repeat(48)).validate().is_ok());
    assert!(handlers.iter().any(|handler| handler.handles(&event(SLUG))));
    assert!(
        !handlers
            .iter()
            .any(|handler| handler.handles(&event("unregistered")))
    );
    println!(
        "Independent native source registered, recognized by Search's real listener, duplicate and unknown source rejected"
    );
}
