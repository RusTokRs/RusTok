//! Typed discovery for the host-composed Newsletter campaign port.

use std::sync::Arc;

use rustok_api::HostRuntimeContext;

use crate::NewsletterCampaignPort;

/// The Newsletter owner publishes its factory during module registration.
#[derive(Clone, Copy)]
pub struct NewsletterCampaignFactory(
    pub fn(&HostRuntimeContext) -> Option<Arc<dyn NewsletterCampaignPort>>,
);

/// Resolve the selected provider without linking the Newsletter runtime.
pub fn campaign_port_from_host(
    host: &HostRuntimeContext,
) -> Option<Arc<dyn NewsletterCampaignPort>> {
    let factory = host.shared_get::<NewsletterCampaignFactory>()?;
    (factory.0)(host)
}
