use crate::{ProfileRecord, ProfileResult, ProfileService, mutations::ProfileEdit};

pub(crate) async fn update_profile_content_with_event(
    edit: ProfileEdit<'_>,
    display_name: &str,
    bio: Option<&str>,
) -> ProfileResult<ProfileRecord> {
    let display_name = ProfileService::normalize_display_name(display_name)?;
    let locale = edit.translation_locale()?;
    edit.save_translation(&locale, display_name, bio).await
}
