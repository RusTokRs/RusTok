use crate::{
    ProfileError, ProfileRecord, ProfileResult, ProfileService, entities::profile,
    mutations::ProfileEdit,
};
use chrono::Utc;
use sea_orm::Set;

pub(crate) async fn update_profile_locale_with_event(
    edit: ProfileEdit<'_>,
    preferred_locale: Option<&str>,
) -> ProfileResult<ProfileRecord> {
    let preferred_locale = ProfileService::normalize_locale(preferred_locale)?;
    let requested = preferred_locale
        .clone()
        .or(ProfileService::normalize_locale(edit.default_locale())?)
        .ok_or_else(|| {
            ProfileError::InvalidLocale("effective profile locale is required".into())
        })?;
    let candidates = ProfileService::locale_candidates(
        Some(&requested),
        preferred_locale.as_deref(),
        edit.default_locale(),
    )?;
    // Preference changes select an existing copy. They never create one.
    if !edit.has_translation(candidates).await? {
        return Err(ProfileError::Validation(
            "profile copy is unavailable in the new preferred or tenant default language".into(),
        ));
    }
    edit.save(
        profile::ActiveModel {
            preferred_locale: Set(preferred_locale),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        },
        Some(&requested),
    )
    .await
}
