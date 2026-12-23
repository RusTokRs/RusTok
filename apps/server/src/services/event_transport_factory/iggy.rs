//! Host regression tests for Events connector cleanup evidence.
#[cfg(test)]
mod tests {
    use super::super::*;
    use rustok_events_module::IggyTransportOpenError;

    #[tokio::test]
    async fn events_connector_open_failure_does_not_report_a_failed_close() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let error = map_preparation_error(
            &ctx,
            RuntimePreparationError::Connector(IggyTransportOpenError::Open(
                rustok_core::Error::External("open refused".into()),
            )),
        );
        assert!(error.to_string().contains("open refused"));
        assert!(!StopHandle::ensure(&ctx).is_stopping());
        crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn events_connector_cleanup_evidence_reaches_host_shutdown() {
        for error in [
            IggyTransportOpenError::CleanupFailed(rustok_core::Error::External(
                "close refused".into(),
            )),
            IggyTransportOpenError::InitializationCleanupFailed {
                primary: rustok_core::Error::External("topology refused".into()),
                cleanup: rustok_core::Error::External("close refused".into()),
            },
            IggyTransportOpenError::InitializationCleanupTimedOut {
                primary: rustok_core::Error::External("identity refused".into()),
            },
            IggyTransportOpenError::CleanupTimedOut,
        ] {
            let ctx = ServerRuntimeContext::new(
                sea_orm::DatabaseConnection::default(),
                crate::common::settings::RustokSettings::default(),
            );
            let error = map_preparation_error(&ctx, RuntimePreparationError::Connector(error));
            assert!(error.to_string().contains("close"));
            assert!(StopHandle::ensure(&ctx).is_stopping());
            let shutdown = crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
                .await
                .expect_err("incomplete Events cleanup must remain visible to the host");
            assert!(
                shutdown
                    .to_string()
                    .contains("event startup resource cleanup")
            );
        }
    }
}
