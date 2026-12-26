use std::{sync::Arc, time::Duration};

use async_graphql::{ComplexObject, Context, Enum, InputObject, MaybeUndefined, SimpleObject};
use rustok_api::{ChannelContext, Patch, PortActor, RequestContext, StorageScope};
use rustok_core::ModuleRuntimeExtensions;
use rustok_media_ports::{MediaPublicImageProvider, MediaPublicImageReadPort};
use uuid::Uuid;

use crate::{
    ProfileImagePresentation, ProfileMediaSlot, ProfileRecord, ProfileStatus, ProfileSummary,
    ProfileVisibility, UpsertProfileInput, profile_image_presentation,
    validate_profile_media_asset,
};

const PROFILE_MEDIA_PRESENTATION_DEADLINE: Duration = Duration::from_secs(2);

pub use crate::api::{GqlProfileSummary, GqlProfileVisibility};

impl From<ProfileVisibility> for GqlProfileVisibility {
    fn from(value: ProfileVisibility) -> Self {
        match value {
            ProfileVisibility::Public => Self::Public,
            ProfileVisibility::Authenticated => Self::Authenticated,
            ProfileVisibility::FollowersOnly => Self::FollowersOnly,
            ProfileVisibility::Private => Self::Private,
        }
    }
}

impl From<GqlProfileVisibility> for ProfileVisibility {
    fn from(value: GqlProfileVisibility) -> Self {
        match value {
            GqlProfileVisibility::Public => Self::Public,
            GqlProfileVisibility::Authenticated => Self::Authenticated,
            GqlProfileVisibility::FollowersOnly => Self::FollowersOnly,
            GqlProfileVisibility::Private => Self::Private,
        }
    }
}

#[derive(Enum, Copy, Clone, Eq, PartialEq, Debug)]
pub enum GqlProfileStatus {
    Active,
    Hidden,
    Blocked,
}

impl From<ProfileStatus> for GqlProfileStatus {
    fn from(value: ProfileStatus) -> Self {
        match value {
            ProfileStatus::Active => Self::Active,
            ProfileStatus::Hidden => Self::Hidden,
            ProfileStatus::Blocked => Self::Blocked,
        }
    }
}

#[derive(SimpleObject, Debug, Clone)]
pub struct GqlProfileImage {
    pub url: String,
    pub alt: Option<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub mime_type: Option<String>,
}

impl From<ProfileImagePresentation> for GqlProfileImage {
    fn from(value: ProfileImagePresentation) -> Self {
        Self {
            url: value.url,
            alt: value.alt,
            width: value.width,
            height: value.height,
            mime_type: value.mime_type,
        }
    }
}

#[derive(SimpleObject, Debug, Clone)]
#[graphql(complex)]
pub struct GqlProfile {
    #[graphql(skip)]
    scope: StorageScope,
    pub user_id: Uuid,
    pub handle: String,
    pub display_name: String,
    pub bio: Option<String>,
    pub tags: Vec<String>,
    pub avatar_media_id: Option<Uuid>,
    pub banner_media_id: Option<Uuid>,
    pub preferred_locale: Option<String>,
    pub visibility: GqlProfileVisibility,
    pub status: GqlProfileStatus,
}

#[ComplexObject]
impl GqlProfile {
    /// Compatibility receipt for clients that fence saves across account changes.
    #[graphql(name = "tenantId")]
    async fn binding_receipt(&self) -> Uuid {
        self.scope.for_adapter()
    }

    async fn avatar_image(&self, ctx: &Context<'_>) -> Option<GqlProfileImage> {
        resolve_public_profile_image(
            ctx,
            self.scope,
            self.user_id,
            self.avatar_media_id,
            Some(self.display_name.clone()),
            ProfileMediaSlot::Avatar,
        )
        .await
    }

    async fn banner_image(&self, ctx: &Context<'_>) -> Option<GqlProfileImage> {
        resolve_public_profile_image(
            ctx,
            self.scope,
            self.user_id,
            self.banner_media_id,
            Some(self.display_name.clone()),
            ProfileMediaSlot::Banner,
        )
        .await
    }
}

impl GqlProfile {
    pub(super) fn bound(value: ProfileRecord, scope: StorageScope) -> Self {
        Self {
            scope,
            user_id: value.user_id,
            handle: value.handle,
            display_name: value.display_name,
            bio: value.bio,
            tags: value.tags,
            avatar_media_id: value.avatar_media_id,
            banner_media_id: value.banner_media_id,
            preferred_locale: value.preferred_locale,
            visibility: value.visibility.into(),
            status: value.status.into(),
        }
    }
}

fn public_image_provider(ctx: &Context<'_>) -> Option<Arc<dyn MediaPublicImageReadPort>> {
    if let Some(provider) = ctx.data_opt::<MediaPublicImageProvider>() {
        return Some(provider.port());
    }
    ctx.data_opt::<Arc<ModuleRuntimeExtensions>>()
        .and_then(|extensions| extensions.get::<MediaPublicImageProvider>())
        .map(MediaPublicImageProvider::port)
}

async fn resolve_public_profile_image(
    ctx: &Context<'_>,
    scope: StorageScope,
    profile_user_id: Uuid,
    media_id: Option<Uuid>,
    alt: Option<String>,
    slot: ProfileMediaSlot,
) -> Option<GqlProfileImage> {
    let media_id = media_id?;
    let provider = public_image_provider(ctx)?;
    let request = ctx.data_opt::<RequestContext>();
    let locale = request
        .map(|request| request.locale.as_str())
        .unwrap_or("und");
    let mut port_context = scope
        .port_context(
            PortActor::service("profiles-graphql-presentation"),
            locale,
            format!(
                "profiles-graphql-{}-image-{}",
                slot.as_str(),
                Uuid::new_v4()
            ),
        )
        .with_deadline(PROFILE_MEDIA_PRESENTATION_DEADLINE);
    if let Some(channel) = ctx.data_opt::<ChannelContext>() {
        port_context = port_context.with_channel(channel.slug.clone());
    }

    match provider
        .get_public_image_asset(port_context, media_id, alt)
        .await
    {
        Ok(public_asset) => {
            if let Err(error) =
                validate_profile_media_asset(scope, profile_user_id, slot, &public_asset.asset)
            {
                tracing::warn!(
                    scope = ?scope,
                    profile_user_id = %profile_user_id,
                    profile_media_slot = slot.as_str(),
                    media_id = %media_id,
                    error = %error,
                    "Profile image reference failed owner validation"
                );
                return None;
            }
            public_asset
                .descriptor
                .and_then(profile_image_presentation)
                .map(Into::into)
        }
        Err(error) => {
            tracing::warn!(
                scope = ?scope,
                profile_user_id = %profile_user_id,
                profile_media_slot = slot.as_str(),
                media_id = %media_id,
                error_code = %error.code,
                "Profile image presentation is unavailable"
            );
            None
        }
    }
}

impl From<ProfileSummary> for GqlProfileSummary {
    fn from(value: ProfileSummary) -> Self {
        let value: crate::api::ProfileSummary = value.into();
        value.into()
    }
}

#[derive(InputObject, Debug, Clone)]
pub struct GqlUpsertProfileInput {
    pub handle: String,
    pub display_name: String,
    pub bio: Option<String>,
    pub tags: Option<Vec<String>>,
    pub avatar_media_id: Option<Uuid>,
    pub banner_media_id: Option<Uuid>,
    pub preferred_locale: Option<String>,
    pub visibility: GqlProfileVisibility,
}

impl From<GqlUpsertProfileInput> for UpsertProfileInput {
    fn from(value: GqlUpsertProfileInput) -> Self {
        Self {
            handle: value.handle,
            display_name: value.display_name,
            bio: value.bio,
            tags: value.tags.unwrap_or_default(),
            avatar_media_id: value.avatar_media_id,
            banner_media_id: value.banner_media_id,
            preferred_locale: value.preferred_locale,
            visibility: value.visibility.into(),
        }
    }
}

#[derive(InputObject, Debug, Clone)]
pub struct GqlUpdateMyProfileContentInput {
    pub display_name: String,
    pub bio: Option<String>,
}

#[derive(InputObject, Debug, Clone)]
pub struct GqlUpdateMyProfileMediaInput {
    /// Omit to keep the current avatar; pass null to remove it.
    pub avatar_media_id: MaybeUndefined<Uuid>,
    /// Omit to keep the current banner; pass null to remove it.
    pub banner_media_id: MaybeUndefined<Uuid>,
}

impl GqlUpdateMyProfileMediaInput {
    pub(super) fn into_patches(self) -> (Patch<Uuid>, Patch<Uuid>) {
        fn media_patch(input: MaybeUndefined<Uuid>) -> Patch<Uuid> {
            match input {
                MaybeUndefined::Undefined => Patch::Keep,
                MaybeUndefined::Null => Patch::Clear,
                MaybeUndefined::Value(id) => Patch::Set(id),
            }
        }

        (
            media_patch(self.avatar_media_id),
            media_patch(self.banner_media_id),
        )
    }
}

#[cfg(test)]
mod profile_media_patch_tests {
    use super::*;
    use async_graphql::{InputType, Value};

    #[test]
    fn graphql_media_input_distinguishes_omission_null_and_asset() {
        let id = Uuid::new_v4();
        let value = Value::from_json(serde_json::json!({ "avatarMediaId": id })).unwrap();
        let patch = GqlUpdateMyProfileMediaInput::parse(Some(value)).unwrap();
        assert_eq!(patch.into_patches(), (Patch::Set(id), Patch::Keep));

        let value = Value::from_json(serde_json::json!({ "bannerMediaId": null })).unwrap();
        let patch = GqlUpdateMyProfileMediaInput::parse(Some(value)).unwrap();
        assert_eq!(patch.into_patches(), (Patch::Keep, Patch::Clear));

        let value = Value::from_json(serde_json::json!({})).unwrap();
        let patch = GqlUpdateMyProfileMediaInput::parse(Some(value)).unwrap();
        assert_eq!(patch.into_patches(), (Patch::Keep, Patch::Keep));
    }
}

#[cfg(test)]
mod profile_media_presentation_tests {
    use super::*;
    use async_graphql::{EmptyMutation, EmptySubscription, Object, Schema};
    use rustok_api::{PortContext, PortError};
    use rustok_media_ports::{MediaImageDescriptor, MediaItem, MediaPublicImageAsset};

    struct ProfileQuery(GqlProfile);

    #[Object]
    impl ProfileQuery {
        async fn profile(&self) -> GqlProfile {
            self.0.clone()
        }
    }

    struct PublishedImages {
        tenant: Uuid,
        owner: Uuid,
        avatar: Uuid,
        banner: Uuid,
    }

    #[async_trait::async_trait]
    impl MediaPublicImageReadPort for PublishedImages {
        async fn get_public_image_asset(
            &self,
            context: PortContext,
            media_id: Uuid,
            alt: Option<String>,
        ) -> Result<MediaPublicImageAsset, PortError> {
            assert_eq!(context.tenant_id, self.tenant.to_string());
            assert_eq!(context.deadline_ms, Some(2_000));
            assert!(media_id == self.avatar || media_id == self.banner);

            // A selected provider does not exempt its reply from the Profiles owner checks.
            let asset = MediaItem {
                id: media_id,
                tenant_id: self.tenant,
                owner_module: "profiles".into(),
                uploaded_by: (media_id == self.avatar).then_some(self.owner),
                filename: "image.png".into(),
                original_name: "image.png".into(),
                mime_type: "image/png".into(),
                size: 1,
                storage_path: "internal/image.png".into(),
                storage_driver: "memory".into(),
                public_url: "https://media.example.test/image.png".into(),
                width: None,
                height: None,
                metadata: serde_json::json!({}),
                created_at: chrono::Utc::now(),
            };
            let descriptor = MediaImageDescriptor::from_media_item(&asset, alt);
            Ok(MediaPublicImageAsset { asset, descriptor })
        }
    }

    #[tokio::test]
    async fn profile_media_uses_host_provider_and_keeps_the_profile_when_absent() {
        let profile = GqlProfile {
            scope: StorageScope::try_from(Uuid::new_v4()).unwrap(),
            user_id: Uuid::new_v4(),
            handle: "example".into(),
            display_name: "Example".into(),
            bio: None,
            tags: Vec::new(),
            avatar_media_id: Some(Uuid::new_v4()),
            banner_media_id: Some(Uuid::new_v4()),
            preferred_locale: None,
            visibility: GqlProfileVisibility::Public,
            status: GqlProfileStatus::Active,
        };
        let query = "{ profile { handle avatarImage { url alt } bannerImage { url } } }";

        let schema = Schema::build(
            ProfileQuery(profile.clone()),
            EmptyMutation,
            EmptySubscription,
        )
        .finish();
        let result = schema.execute(query).await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(
            result.data.into_json().unwrap()["profile"],
            serde_json::json!({ "handle": "example", "avatarImage": null, "bannerImage": null }),
        );

        let mut extensions = ModuleRuntimeExtensions::default();
        extensions.insert(MediaPublicImageProvider::new(Arc::new(PublishedImages {
            tenant: profile.scope.for_adapter(),
            owner: profile.user_id,
            avatar: profile.avatar_media_id.unwrap(),
            banner: profile.banner_media_id.unwrap(),
        })));
        let schema = Schema::build(ProfileQuery(profile), EmptyMutation, EmptySubscription)
            .data(Arc::new(extensions))
            .finish();
        let result = schema.execute(query).await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(
            result.data.into_json().unwrap()["profile"],
            serde_json::json!({
                "handle": "example",
                "avatarImage": {"url": "https://media.example.test/image.png", "alt": "Example"},
                "bannerImage": null
            }),
        );
    }
}
