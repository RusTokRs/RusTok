use crate::{
    ProfileError, ProfileRecord, ProfileResult, entities::profile, mutations::ProfileEdit,
};
use chrono::Utc;
use rustok_api::Patch;
use sea_orm::Set;
use uuid::Uuid;

pub(crate) async fn update_profile_media_with_event(
    edit: ProfileEdit<'_>,
    avatar_media_id: Patch<Uuid>,
    banner_media_id: Patch<Uuid>,
) -> ProfileResult<ProfileRecord> {
    if avatar_media_id.is_keep() && banner_media_id.is_keep() {
        return Err(ProfileError::Validation(
            "at least one profile media field must be supplied".to_string(),
        ));
    }
    // Keep omitted fields out of the update, including concurrent slot edits.
    let mut changes = profile::ActiveModel {
        updated_at: Set(Utc::now().into()),
        ..Default::default()
    };
    match avatar_media_id {
        Patch::Keep => {}
        Patch::Set(id) => changes.avatar_media_id = Set(Some(id)),
        Patch::Clear => changes.avatar_media_id = Set(None),
    }
    match banner_media_id {
        Patch::Keep => {}
        Patch::Set(id) => changes.banner_media_id = Set(Some(id)),
        Patch::Clear => changes.banner_media_id = Set(None),
    }
    edit.save(changes, None).await
}
