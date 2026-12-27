//! Application services for the newsletter module.

mod campaign;
mod subscriber;

pub use campaign::CampaignService;
pub use subscriber::SubscriberService;

fn page_offset(page: u64, per_page: u64) -> crate::NewsletterResult<u64> {
    page.checked_sub(1)
        .and_then(|index| index.checked_mul(per_page))
        .filter(|offset| *offset <= i64::MAX as u64)
        .ok_or_else(|| crate::NewsletterError::validation("Page offset is out of range"))
}
