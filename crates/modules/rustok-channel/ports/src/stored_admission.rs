use async_trait::async_trait;
use rustok_api::{PortContext, PortError};

use crate::ChannelSelection;

pub const CHANNEL_STORED_ADMISSION_CLAIM: &str = "channel:stored_admission:read";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredChannelAdmission {
    pub canonical_slug: String,
    pub permits_modules: bool,
}

/// Inspect an explicit, persisted selection and its module denials in one
/// owner observation. Missing, retired and foreign identities are errors, not
/// a request for a different channel. This is not tenant module admission or
/// a lock spanning subsequent consumer writes.
#[async_trait]
pub trait StoredChannelAdmissionPort: Send + Sync {
    async fn read_stored_channel_admission(
        &self,
        context: PortContext,
        selector: ChannelSelection,
        required_modules: &[&str],
    ) -> Result<StoredChannelAdmission, PortError>;
}
