use crate::{
    ProfileRecord, ProfileResult, ProfileVisibility, entities::profile, mutations::ProfileEdit,
};
use chrono::Utc;
use sea_orm::Set;

pub(crate) async fn update_profile_visibility_with_event(
    edit: ProfileEdit<'_>,
    visibility: ProfileVisibility,
) -> ProfileResult<ProfileRecord> {
    edit.save(
        profile::ActiveModel {
            visibility: Set(visibility),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        },
        None,
    )
    .await
}
