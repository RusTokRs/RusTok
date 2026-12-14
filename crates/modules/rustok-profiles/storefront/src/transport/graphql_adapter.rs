use rustok_graphql::{GraphqlRequest, execute as execute_graphql, graphql_url};
use serde::{Deserialize, Serialize};

use crate::model::{
    ProfileAvatarChoice, ProfileAvatarReceipt, ProfileLocaleReceipt, ProfilesStorefrontFollowState,
    ProfilesStorefrontImage, ProfilesStorefrontPage, ProfilesStorefrontProfile,
    SetProfilesStorefrontFollowCommand,
};

pub type GraphqlProfilesStorefrontError = String;

const PROFILE_QUERY: &str = "query ProfilesStorefrontProfile($handle: String!, $locale: String) { profile: profileByHandle(handle: $handle, locale: $locale) { user_id: userId handle display_name: displayName bio tags avatar_media_id: avatarMediaId banner_media_id: bannerMediaId avatar_image: avatarImage { url alt width height mime_type: mimeType } banner_image: bannerImage { url alt width height mime_type: mimeType } preferred_locale: preferredLocale visibility } }";
const FOLLOW_STATE_QUERY: &str = "query ProfilesStorefrontFollowState($userId: UUID!) { state: followState(userId: $userId) { user_id: userId following revision } }";
const FOLLOW_MUTATION: &str = "mutation ProfilesStorefrontFollow($idempotencyKey: String!, $userId: UUID!, $expectedRevision: String) { state: followUser(idempotencyKey: $idempotencyKey, userId: $userId, expectedRevision: $expectedRevision) { user_id: userId following revision } }";
const UNFOLLOW_MUTATION: &str = "mutation ProfilesStorefrontUnfollow($idempotencyKey: String!, $userId: UUID!, $expectedRevision: String) { state: unfollowUser(idempotencyKey: $idempotencyKey, userId: $userId, expectedRevision: $expectedRevision) { user_id: userId following revision } }";

const PROFILE_LOCALE_MUTATION: &str = "mutation UpdateProfilesStorefrontLocale($preferredLocale: String) { profile: updateMyProfileLocale(preferredLocale: $preferredLocale) { user_id: userId preferred_locale: preferredLocale } }";

#[derive(Serialize)]
struct ProfileLocaleVariables {
    #[serde(rename = "preferredLocale")]
    locale: Option<String>,
}

#[derive(Deserialize)]
struct ProfileLocaleResponse {
    profile: ProfileLocaleReceipt,
}

const AVATAR_CHOICES_QUERY: &str =
    "query OwnProfileAvatarImages { images: myMediaImages { id original_name: originalName } }";
const AVATAR_MUTATION: &str = "mutation UpdateProfilesStorefrontAvatar($avatarMediaId: UUID) { profile: updateMyProfileMedia(input: { avatarMediaId: $avatarMediaId }) { user_id: userId avatar_media_id: avatarMediaId } }";

#[derive(Deserialize)]
struct AvatarChoicesResponse {
    images: Vec<ProfileAvatarChoice>,
}

#[derive(Deserialize)]
struct AvatarMutationResponse {
    profile: ProfileAvatarReceipt,
}

#[derive(Serialize)]
struct AvatarVariables {
    #[serde(rename = "avatarMediaId")]
    avatar_media_id: Option<String>,
}

pub async fn avatar_choices(
    access_token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<ProfileAvatarChoice>, GraphqlProfilesStorefrontError> {
    let (Some(token), Some(tenant)) = (access_token, tenant_slug) else {
        return Err("authenticated profile context is required".into());
    };
    let response: AvatarChoicesResponse = execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(AVATAR_CHOICES_QUERY, None::<()>),
        Some(token),
        Some(tenant),
        None,
    )
    .await
    .map_err(|error| error.to_string())?;
    Ok(response.images)
}

pub async fn set_avatar(
    access_token: Option<String>,
    tenant_slug: Option<String>,
    expected_user_id: String,
    avatar_id: Option<String>,
) -> Result<ProfileAvatarReceipt, GraphqlProfilesStorefrontError> {
    let (Some(token), Some(tenant)) = (access_token, tenant_slug) else {
        return Err("authenticated profile context is required".into());
    };
    let response: AvatarMutationResponse = execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(
            AVATAR_MUTATION,
            Some(AvatarVariables {
                avatar_media_id: avatar_id.clone(),
            }),
        ),
        Some(token),
        Some(tenant),
        None,
    )
    .await
    .map_err(|error| error.to_string())?;
    if response.profile.user_id != expected_user_id || response.profile.avatar_media_id != avatar_id
    {
        return Err("profile avatar change was not confirmed".into());
    }
    Ok(response.profile)
}

pub async fn set_locale(
    access_token: Option<String>,
    tenant_slug: Option<String>,
    expected_user_id: String,
    locale: Option<String>,
) -> Result<ProfileLocaleReceipt, GraphqlProfilesStorefrontError> {
    let (Some(token), Some(tenant)) = (access_token, tenant_slug) else {
        return Err("authenticated profile context is required".into());
    };

    let response: ProfileLocaleResponse = execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(
            PROFILE_LOCALE_MUTATION,
            Some(ProfileLocaleVariables { locale }),
        ),
        Some(token),
        Some(tenant),
        None,
    )
    .await
    .map_err(|error| error.to_string())?;
    if response.profile.user_id != expected_user_id {
        return Err("profile language receipt had an unexpected owner".into());
    }

    Ok(response.profile)
}

#[derive(Debug, Serialize)]
struct ProfileVariables {
    handle: String,
    locale: Option<String>,
}

#[derive(Debug, Serialize)]
struct FollowQueryVariables {
    #[serde(rename = "userId")]
    user_id: String,
}

#[derive(Debug, Serialize)]
struct FollowMutationVariables {
    #[serde(rename = "idempotencyKey")]
    idempotency_key: String,
    #[serde(rename = "userId")]
    user_id: String,
    #[serde(rename = "expectedRevision")]
    expected_revision: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProfileResponse {
    profile: Option<ProfileWire>,
}

#[derive(Debug, Deserialize)]
struct FollowQueryResponse {
    state: FollowReadStateWire,
}

#[derive(Debug, Deserialize)]
struct FollowMutationResponse {
    state: FollowMutationStateWire,
}

#[derive(Debug, Deserialize)]
struct ProfileImageWire {
    url: String,
    alt: Option<String>,
    width: Option<i32>,
    height: Option<i32>,
    mime_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProfileWire {
    user_id: String,
    handle: String,
    display_name: String,
    bio: Option<String>,
    tags: Vec<String>,
    avatar_media_id: Option<String>,
    banner_media_id: Option<String>,
    avatar_image: Option<ProfileImageWire>,
    banner_image: Option<ProfileImageWire>,
    preferred_locale: Option<String>,
    visibility: String,
}

#[derive(Debug, Deserialize)]
struct FollowReadStateWire {
    user_id: String,
    following: bool,
    revision: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FollowMutationStateWire {
    user_id: String,
    following: bool,
    revision: String,
}

pub async fn load_profile(
    access_token: Option<String>,
    tenant_slug: Option<String>,
    current_user_id: Option<String>,
    handle: String,
    locale: Option<String>,
) -> Result<ProfilesStorefrontPage, GraphqlProfilesStorefrontError> {
    let response: ProfileResponse = execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(PROFILE_QUERY, Some(ProfileVariables { handle, locale })),
        access_token.clone(),
        tenant_slug.clone(),
        None,
    )
    .await
    .map_err(|error| error.to_string())?;

    let viewer_authenticated = access_token.is_some() && current_user_id.is_some();
    let Some(profile) = response.profile.map(ProfilesStorefrontProfile::from) else {
        return Ok(ProfilesStorefrontPage {
            profile: None,
            viewer_authenticated,
            is_self: false,
            follow_state: None,
        });
    };
    let is_self = current_user_id.as_deref() == Some(profile.user_id.as_str());
    let expected_target_user_id = profile.user_id.clone();
    let follow_state = if viewer_authenticated && !is_self {
        execute_graphql::<_, FollowQueryResponse>(
            &graphql_url(),
            GraphqlRequest::new(
                FOLLOW_STATE_QUERY,
                Some(FollowQueryVariables {
                    user_id: profile.user_id.clone(),
                }),
            ),
            access_token,
            tenant_slug,
            None,
        )
        .await
        .ok()
        .map(|response| response.state)
        .filter(|state| {
            valid_follow_read_state(state, expected_target_user_id.as_str())
        })
        .map(Into::into)
    } else {
        None
    };

    Ok(ProfilesStorefrontPage {
        profile: Some(profile),
        viewer_authenticated,
        is_self,
        follow_state,
    })
}

pub async fn set_follow(
    access_token: Option<String>,
    tenant_slug: Option<String>,
    command: SetProfilesStorefrontFollowCommand,
) -> Result<ProfilesStorefrontFollowState, GraphqlProfilesStorefrontError> {
    let expected_target_user_id = command.user_id.clone();
    let query = if command.following {
        FOLLOW_MUTATION
    } else {
        UNFOLLOW_MUTATION
    };
    let response: FollowMutationResponse = execute_graphql(
        &graphql_url(),
        GraphqlRequest::new(
            query,
            Some(FollowMutationVariables {
                idempotency_key: command.idempotency_key,
                user_id: command.user_id,
                expected_revision: command.expected_revision,
            }),
        ),
        access_token,
        tenant_slug,
        None,
    )
    .await
    .map_err(|error| error.to_string())?;

    if !valid_follow_mutation_state(
        &response.state,
        expected_target_user_id.as_str(),
        command.following,
    )
    {
        return Err("follow mutation returned an invalid owner or revision".into());
    }

    Ok(response.state.into())
}

impl From<ProfileImageWire> for ProfilesStorefrontImage {
    fn from(value: ProfileImageWire) -> Self {
        Self {
            url: value.url,
            alt: value.alt,
            width: value.width,
            height: value.height,
            mime_type: value.mime_type,
        }
    }
}

impl From<ProfileWire> for ProfilesStorefrontProfile {
    fn from(value: ProfileWire) -> Self {
        Self {
            user_id: value.user_id,
            handle: value.handle,
            display_name: value.display_name,
            bio: value.bio,
            tags: value.tags,
            avatar_media_id: value.avatar_media_id,
            banner_media_id: value.banner_media_id,
            avatar_image: value.avatar_image.map(Into::into),
            banner_image: value.banner_image.map(Into::into),
            preferred_locale: value.preferred_locale,
            visibility: value.visibility.to_ascii_lowercase(),
        }
    }
}

impl From<FollowReadStateWire> for ProfilesStorefrontFollowState {
    fn from(value: FollowReadStateWire) -> Self {
        Self {
            user_id: value.user_id,
            following: value.following,
            revision: value.revision,
        }
    }
}

impl From<FollowMutationStateWire> for ProfilesStorefrontFollowState {
    fn from(value: FollowMutationStateWire) -> Self {
        Self {
            user_id: value.user_id,
            following: value.following,
            revision: Some(value.revision),
        }
    }
}


fn valid_follow_read_state(state: &FollowReadStateWire, expected_user_id: &str) -> bool {
    state.user_id == expected_user_id
        && state.revision.as_deref().is_none_or(|revision| {
            revision.parse::<i64>().is_ok_and(|value| value > 0)
        })
}

fn valid_follow_mutation_state(
    state: &FollowMutationStateWire,
    expected_user_id: &str,
    expected_following: bool,
) -> bool {
    state.user_id == expected_user_id
        && state.following == expected_following
        && state
            .revision
            .parse::<i64>()
            .is_ok_and(|revision| revision > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphql_contract_uses_owner_fields_and_revision_reads() {
        assert!(PROFILE_QUERY.contains("profileByHandle"));
        assert!(PROFILE_QUERY.contains("avatarImage"));
        assert!(PROFILE_QUERY.contains("bannerImage"));
        assert!(FOLLOW_STATE_QUERY.contains("followState"));
        assert!(FOLLOW_STATE_QUERY.contains("revision"));
        assert!(FOLLOW_MUTATION.contains("expectedRevision: String"));
        assert!(UNFOLLOW_MUTATION.contains("unfollowUser"));
    }
    #[test]
    fn follow_receipts_are_bound_to_the_requested_target_and_positive_revision() {
        let read = FollowReadStateWire {
            user_id: "target".into(),
            following: true,
            revision: Some("4".into()),
        };
        assert!(valid_follow_read_state(&read, "target"));
        assert!(!valid_follow_read_state(&read, "other"));
        assert!(!valid_follow_read_state(
            &FollowReadStateWire {
                revision: Some("0".into()),
                ..read
            },
            "target",
        ));
        let mutation = FollowMutationStateWire {
            user_id: "target".into(),
            following: true,
            revision: "5".into(),
        };
        assert!(valid_follow_mutation_state(&mutation, "target", true));
        assert!(!valid_follow_mutation_state(&mutation, "target", false));
        assert!(!valid_follow_mutation_state(&mutation, "other", true));
        assert!(!valid_follow_mutation_state(
            &FollowMutationStateWire {
                revision: "not-a-revision".into(),
                ..mutation
            },
            "target",
            true,
        ));
    }

}
