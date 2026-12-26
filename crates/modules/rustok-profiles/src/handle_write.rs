use crate::{
    ProfileRecord, ProfileResult, ProfileService, entities::profile, mutations::ProfileEdit,
};
use chrono::Utc;
use sea_orm::Set;

pub(crate) async fn update_profile_handle_with_event(
    edit: ProfileEdit<'_>,
    handle: &str,
) -> ProfileResult<ProfileRecord> {
    // The unique index arbitrates concurrent claims. The facade resolves
    // the owner after rollback before reporting a duplicate handle.
    edit.save(
        profile::ActiveModel {
            handle: Set(ProfileService::normalize_handle(handle)?),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        },
        None,
    )
    .await
}
