pub(crate) mod channel_service;

pub use channel_service::{
    ChannelService, SalesChannelIndexEventWriter, in_process_public_module_read_port,
    in_process_public_module_transaction_read_port,
    in_process_storefront_module_admission_port,
};

/// Keep the detail read bounded and its offset representable on both supported databases.
pub(crate) fn validate_channel_page(page: u64, per_page: u64) -> Result<(), &'static str> {
    const MAX_CHANNEL_PAGE_SIZE: u64 = 250;

    if page == 0 || !(1..=MAX_CHANNEL_PAGE_SIZE).contains(&per_page) {
        return Err("channel pagination requires page >= 1 and per_page in 1..=250");
    }
    if (page - 1)
        .checked_mul(per_page)
        .and_then(|offset| i64::try_from(offset).ok())
        .is_none()
    {
        return Err("channel pagination offset exceeds the database range");
    }
    Ok(())
}
