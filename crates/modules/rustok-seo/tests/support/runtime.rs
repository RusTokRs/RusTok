use std::sync::Arc;

use rustok_core::events::TransactionalEventBus;
use rustok_seo::{SeoApplicationServices, SeoTargetRegistry};
use sea_orm::DatabaseConnection;

pub fn services(db: &DatabaseConnection, events: TransactionalEventBus) -> SeoApplicationServices {
    let mut extensions = rustok_test_host::registry()
        .build_runtime_extensions()
        .expect("register platform services");
    extensions.insert(Arc::new(SeoTargetRegistry::default()));
    extensions.insert(rustok_test_host::settings_reader(db.clone()));
    extensions.insert(rustok_content_ports::SharedCanonicalRouteResolver(
        Arc::new(rustok_content_orchestration::OwnerCanonicalRouteResolver::new(db.clone())),
    ));
    SeoApplicationServices::from_runtime_extensions(db.clone(), events, &extensions)
        .expect("compose SEO with stored settings")
}
