#![cfg(all(feature = "mod-region", not(feature = "mod-commerce")))]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use rustok_api::{HostRuntimeContext, PortActor, PortContext, PortError};
use rustok_region::{RegionListRequest, RegionReadPort, RegionReadProjection, RegionReadRequest};
use rustok_server::{
    common::settings::RustokSettings,
    services::{
        commerce_provider_runtime::attach_commerce_provider_registries,
        server_runtime_context::ServerRuntimeContext,
    },
};
use sea_orm::Database;
use uuid::Uuid;

type RegionPort = Arc<dyn RegionReadPort>;

#[derive(Default)]
struct SelectedRegion(Mutex<Vec<(String, Option<String>)>>);

#[async_trait]
impl RegionReadPort for SelectedRegion {
    async fn read_region(
        &self,
        _: PortContext,
        _: RegionReadRequest,
    ) -> Result<Option<RegionReadProjection>, PortError> {
        panic!("the region directory must use the list contract");
    }

    async fn list_regions_for_tenant(
        &self,
        context: PortContext,
        request: RegionListRequest,
    ) -> Result<Vec<RegionReadProjection>, PortError> {
        self.0
            .lock()
            .unwrap()
            .push((context.tenant_id, request.requested_locale));
        Ok(Vec::new())
    }
}

#[tokio::test]
async fn standalone_region_attaches_default_and_uses_host_selected_provider() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let server = ServerRuntimeContext::new(db.clone(), RustokSettings::default());

    let first =
        attach_commerce_provider_registries(HostRuntimeContext::new(db.clone()), &server).unwrap();
    let embedded = first.shared_get::<RegionPort>().unwrap();
    assert!(Arc::ptr_eq(
        &embedded,
        &server.shared_get::<RegionPort>().unwrap(),
    ));
    let second =
        attach_commerce_provider_registries(HostRuntimeContext::new(db.clone()), &server).unwrap();
    assert!(Arc::ptr_eq(
        &embedded,
        &second.shared_get::<RegionPort>().unwrap()
    ));

    let selected = Arc::new(SelectedRegion::default());
    let selected_port: RegionPort = selected.clone();
    let host = HostRuntimeContext::new(db.clone()).with_shared_value(selected_port.clone());
    let attached = attach_commerce_provider_registries(host, &server).unwrap();
    let port = attached.shared_get::<RegionPort>().unwrap();
    assert!(Arc::ptr_eq(&selected_port, &port));

    // No Region schema is installed. The selected provider, not local storage, answers.
    let tenant = Uuid::new_v4().to_string();
    let rows = port
        .list_regions_for_tenant(
            PortContext::new(
                &tenant,
                PortActor::service("region-test"),
                "de",
                "test-list",
            )
            .with_deadline(std::time::Duration::from_secs(3)),
            RegionListRequest {
                requested_locale: Some("de".into()),
                tenant_default_locale: Some("en".into()),
            },
        )
        .await
        .unwrap();
    assert!(rows.is_empty());
    assert_eq!(*selected.0.lock().unwrap(), [(tenant, Some("de".into()))]);
    assert!(
        Arc::ptr_eq(&embedded, &server.shared_get::<RegionPort>().unwrap()),
        "host-specific selected Region cannot contaminate the server baseline"
    );
    let unavailable = attach_commerce_provider_registries(
        HostRuntimeContext::new(db.clone())
            .with_shared_value(selected_port.clone())
            .with_shared_value::<Option<RegionPort>>(None),
        &server,
    )
    .unwrap();
    assert!(matches!(
        unavailable.shared_get::<Option<RegionPort>>(),
        Some(None)
    ));
    let recovered =
        attach_commerce_provider_registries(HostRuntimeContext::new(db), &server).unwrap();
    assert!(Arc::ptr_eq(
        &embedded,
        &recovered
            .shared_get::<Option<RegionPort>>()
            .flatten()
            .unwrap()
    ));
}
