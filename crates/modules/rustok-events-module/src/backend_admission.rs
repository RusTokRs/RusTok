//! The deployment selects modules; Events decides which of those modules
//! are prerequisites for a route. A compiled crate, persisted checkpoint,
//! secret or executable never substitutes for an installed module.

use std::collections::BTreeSet;

use crate::EventDeliveryProfile;

/// Immutable snapshot of the validated deployment's module membership.
/// Core-only hosts do not need to install a connector for local delivery.
#[derive(Clone, Debug, Default)]
pub struct EventModuleSelection {
    installed: BTreeSet<String>,
}

impl EventModuleSelection {
    pub fn from_slugs(slugs: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            installed: slugs.into_iter().map(Into::into).collect(),
        }
    }

    pub fn supports_profile(&self, profile: EventDeliveryProfile) -> bool {
        self.require_profile(profile).is_ok()
    }

    pub fn require_profile(
        &self,
        profile: EventDeliveryProfile,
    ) -> Result<(), BackendNotInstalled> {
        // Local delivery is a core Events capability. Historical broker drain
        // and standalone journal both need the explicitly selected connector.
        if profile.requires_iggy() && !self.installed.contains("iggy_connector") {
            return Err(BackendNotInstalled {
                module: "Iggy Connector",
            });
        }
        Ok(())
    }

    /// Registry-only hosts can inherit the database's active writer even
    /// when their desired setting is stale. Validate the resolved route as
    /// well as the configured one, before returning publisher authority.
    #[cfg(any(feature = "outbox-publisher", feature = "iggy-publisher"))]
    pub(crate) fn require_resolved_writer(
        &self,
        reliability: rustok_core::events::ReliabilityLevel,
    ) -> Result<(), BackendNotInstalled> {
        if reliability == rustok_core::events::ReliabilityLevel::Streaming {
            self.require_profile(EventDeliveryProfile::Iggy)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendNotInstalled {
    module: &'static str,
}

impl std::fmt::Display for BackendNotInstalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is not installed in the serving composition",
            self.module
        )
    }
}

impl std::error::Error for BackendNotInstalled {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_selected_connector_admits_broker_profiles() {
        for selection in [
            EventModuleSelection::default(),
            EventModuleSelection::from_slugs(["events", "outbox", "iggy"]),
        ] {
            assert!(selection.supports_profile(EventDeliveryProfile::Outbox));
            for profile in [EventDeliveryProfile::Iggy, EventDeliveryProfile::OutboxIggy] {
                assert!(
                    selection
                        .require_profile(profile)
                        .unwrap_err()
                        .to_string()
                        .contains("Iggy Connector")
                );
            }
        }
        let selected = EventModuleSelection::from_slugs(["events", "iggy_connector"]);
        for profile in [
            EventDeliveryProfile::Outbox,
            EventDeliveryProfile::Iggy,
            EventDeliveryProfile::OutboxIggy,
        ] {
            assert!(selected.supports_profile(profile));
        }
    }

    #[cfg(any(feature = "outbox-publisher", feature = "iggy-publisher"))]
    #[test]
    fn stale_local_desire_cannot_admit_uninstalled_resolved_streaming_writer() {
        use rustok_core::events::ReliabilityLevel;
        let selection = EventModuleSelection::default();
        assert!(
            selection
                .require_profile(EventDeliveryProfile::Outbox)
                .is_ok()
        );
        assert!(
            selection
                .require_resolved_writer(ReliabilityLevel::Outbox)
                .is_ok()
        );
        assert!(
            selection
                .require_resolved_writer(ReliabilityLevel::Streaming)
                .is_err()
        );
        let selected = EventModuleSelection::from_slugs(["iggy_connector"]);
        assert!(
            selected
                .require_resolved_writer(ReliabilityLevel::Streaming)
                .is_ok()
        );
    }
}
