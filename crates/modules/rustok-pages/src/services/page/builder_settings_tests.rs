//! The selected Modules participant, not a local Tenant service, authorizes builder work.
use super::PageService;
use crate::PagesError;
use async_trait::async_trait;
use rustok_api::{
    HostRuntimeContext, PortError, SharedStaticModuleSettingsReader,
    SharedStaticModuleSettingsTransactionReader, StaticModuleSettingsGrant,
    StaticModuleSettingsReader, StaticModuleSettingsSnapshot,
    StaticModuleSettingsTransactionReader,
};
use sea_orm::{Database, DatabaseTransaction, TransactionTrait};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use uuid::Uuid;

struct SelectedSettings {
    tenant: Uuid,
    read: StaticModuleSettingsGrant,
    locked: Result<StaticModuleSettingsGrant, PortError>,
    reads: AtomicUsize,
    locks: AtomicUsize,
}

#[async_trait]
impl StaticModuleSettingsReader for SelectedSettings {
    async fn settings(
        &self,
        _: Uuid,
        _: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        panic!("effective enablement cannot prove the exact grant")
    }
    async fn granted_settings(
        &self,
        tenant: Uuid,
        module: &str,
    ) -> Result<StaticModuleSettingsGrant, PortError> {
        assert_eq!((tenant, module), (self.tenant, "pages"));
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.read.clone())
    }
}

#[async_trait]
impl StaticModuleSettingsTransactionReader for SelectedSettings {
    async fn settings_in_tx(
        &self,
        _: &DatabaseTransaction,
        _: Uuid,
        _: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        panic!("effective enablement cannot prove the locked grant")
    }
    async fn granted_settings_in_tx(
        &self,
        _: &DatabaseTransaction,
        tenant: Uuid,
        module: &str,
    ) -> Result<StaticModuleSettingsGrant, PortError> {
        assert_eq!((tenant, module), (self.tenant, "pages"));
        self.locks.fetch_add(1, Ordering::SeqCst);
        self.locked.clone()
    }
}

#[tokio::test]
async fn builder_admission_uses_exact_independently_selected_grants_and_fails_closed() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let tenant = Uuid::new_v4();
    let settings = Arc::new(SelectedSettings {
        tenant,
        read: StaticModuleSettingsGrant::Absent,
        locked: Ok(StaticModuleSettingsGrant::Denied),
        reads: AtomicUsize::new(0),
        locks: AtomicUsize::new(0),
    });
    let ordinary = SharedStaticModuleSettingsReader(settings.clone());
    let locked = SharedStaticModuleSettingsTransactionReader(settings.clone());
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(ordinary.clone())
        .with_shared_value(locked.clone());
    let pages = PageService::new(
        db.clone(),
        rustok_test_utils::mock_transactional_event_bus(),
    )
    .with_module_settings_host(Some(&host));
    assert!(
        pages
            .ensure_builder_preview_enabled_for_tenant(tenant)
            .await
            .is_ok()
    );
    // Absent override is not a grant for inline editing (off by default).
    assert!(matches!(
        pages
            .ensure_builder_inline_edit_enabled_for_tenant(tenant)
            .await,
        Err(PagesError::FeatureDisabled { .. })
    ));
    let txn = db.begin().await.unwrap();
    assert!(matches!(
        pages.ensure_builder_enabled_in_tx(&txn, tenant).await,
        Err(PagesError::FeatureDisabled { .. })
    ));
    assert_eq!(settings.reads.load(Ordering::SeqCst), 2);
    assert_eq!(settings.locks.load(Ordering::SeqCst), 1);
    txn.rollback().await.unwrap();
    let withheld = HostRuntimeContext::new(db.clone())
        .with_shared_value(ordinary)
        .with_shared_value(locked)
        .with_shared_value(None::<SharedStaticModuleSettingsTransactionReader>);
    let pages = PageService::new(
        db.clone(),
        rustok_test_utils::mock_transactional_event_bus(),
    )
    .with_module_settings_host(Some(&withheld));
    let txn = db.begin().await.unwrap();
    assert!(matches!(
        pages.ensure_builder_enabled_in_tx(&txn, tenant).await,
        Err(PagesError::ModuleSettings(_))
    ));
    assert_eq!(settings.locks.load(Ordering::SeqCst), 1);
    assert_eq!(settings.reads.load(Ordering::SeqCst), 2);
    txn.rollback().await.unwrap();
    // Withdrawal is independent in the other direction as well: a native
    // transaction participant must not fill in an absent ordinary provider.
    let granted = Arc::new(SelectedSettings {
        tenant,
        read: StaticModuleSettingsGrant::Absent,
        locked: Ok(StaticModuleSettingsGrant::Granted(
            serde_json::json!({"builder":{"enabled":true}}),
        )),
        reads: AtomicUsize::new(0),
        locks: AtomicUsize::new(0),
    });
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(SharedStaticModuleSettingsReader(granted.clone()))
        .with_shared_value(SharedStaticModuleSettingsTransactionReader(granted.clone()))
        .with_shared_value(None::<SharedStaticModuleSettingsReader>);
    let pages = PageService::new(
        db.clone(),
        rustok_test_utils::mock_transactional_event_bus(),
    )
    .with_module_settings_host(Some(&host));
    assert!(matches!(
        pages
            .ensure_builder_preview_enabled_for_tenant(tenant)
            .await,
        Err(PagesError::ModuleSettings(_))
    ));
    let txn = db.begin().await.unwrap();
    pages
        .ensure_builder_enabled_in_tx(&txn, tenant)
        .await
        .unwrap();
    txn.rollback().await.unwrap();
    assert_eq!(granted.reads.load(Ordering::SeqCst), 0);
    assert_eq!(granted.locks.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn builder_lock_contention_and_malformed_projection_are_not_absent_defaults() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let tenant = Uuid::new_v4();
    let settings = Arc::new(SelectedSettings {
        tenant,
        read: StaticModuleSettingsGrant::Granted(serde_json::json!(["invalid"])),
        locked: Err(PortError::unavailable(
            "modules.static_settings_busy",
            "busy",
        )),
        reads: AtomicUsize::new(0),
        locks: AtomicUsize::new(0),
    });
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(SharedStaticModuleSettingsReader(settings.clone()))
        .with_shared_value(SharedStaticModuleSettingsTransactionReader(settings));
    let pages = PageService::new(
        db.clone(),
        rustok_test_utils::mock_transactional_event_bus(),
    )
    .with_module_settings_host(Some(&host));
    assert!(matches!(
        pages
            .ensure_builder_preview_enabled_for_tenant(tenant)
            .await,
        Err(PagesError::ModuleSettings(_))
    ));
    let txn = db.begin().await.unwrap();
    let error: rustok_core::RichError = pages
        .ensure_builder_enabled_in_tx(&txn, tenant)
        .await
        .unwrap_err()
        .into();
    assert_eq!(
        error.error_code.as_deref(),
        Some("PAGE_MODULE_SETTINGS_BUSY")
    );
    txn.rollback().await.unwrap();
}
