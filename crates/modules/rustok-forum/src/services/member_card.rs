mod member_card {
    use std::{
        collections::{HashMap, HashSet},
        sync::Arc,
        time::{Duration, Instant},
    };

    use rustok_api::{HostRuntimeContext, PortActor, PortContext};
    use rustok_media_ports::{MediaPublicImageAsset, MediaPublicImageProvider};
    use rustok_profiles_ports::{
        ProfileSummary, ProfileSummaryAudience, ProfileSummaryReadError, ProfileSummaryReader,
    };
    use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
    use serde::{Deserialize, Serialize};
    use uuid::Uuid;

    use crate::entities::forum_user_stat;
    use crate::{ForumError, ForumResult};

    pub const MAX_FORUM_MEMBER_CARD_USER_IDS: usize = 100;

    #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum ForumMemberCardAudience {
        Anonymous,
        Authenticated { actor_id: Uuid },
        TrustedService { actor_id: Option<Uuid> },
    }

    impl From<ProfileSummaryAudience> for ForumMemberCardAudience {
        fn from(audience: ProfileSummaryAudience) -> Self {
            match audience {
                ProfileSummaryAudience::Anonymous => Self::Anonymous,
                ProfileSummaryAudience::Authenticated { actor_id } => {
                    Self::Authenticated { actor_id }
                }
                ProfileSummaryAudience::TrustedService { actor_id } => {
                    Self::TrustedService { actor_id }
                }
            }
        }
    }

    impl ForumMemberCardAudience {
        fn into_profile_audience(self) -> ForumResult<ProfileSummaryAudience> {
            match self {
                Self::Anonymous => Ok(ProfileSummaryAudience::Anonymous),
                Self::Authenticated { actor_id } => {
                    if actor_id.is_nil() {
                        return Err(ForumError::Validation(
                            "Forum member-card authenticated audience actor must not be nil"
                                .to_string(),
                        ));
                    }
                    Ok(ProfileSummaryAudience::Authenticated { actor_id })
                }
                Self::TrustedService { actor_id } => {
                    if actor_id.is_some_and(|actor_id| actor_id.is_nil()) {
                        return Err(ForumError::Validation(
                            "Forum member-card trusted-service audience actor must not be nil"
                                .to_string(),
                        ));
                    }
                    Ok(ProfileSummaryAudience::TrustedService { actor_id })
                }
            }
        }
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ForumMemberStats {
        pub topic_count: i32,
        pub reply_count: i32,
        pub solution_count: i32,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ForumMemberCard {
        pub user_id: Uuid,
        pub profile: ProfileSummary,
        pub forum_stats: ForumMemberStats,
        #[serde(default)]
        pub avatar_url: Option<String>,
    }

    pub struct ForumMemberCardService {
        db: DatabaseConnection,
        profile_reader: Option<Arc<dyn ProfileSummaryReader>>,
        images: Option<MediaPublicImageProvider>,
        channel: Option<String>,
    }

    impl ForumMemberCardService {
        pub fn new(
            db: DatabaseConnection,
            profile_reader: Option<Arc<dyn ProfileSummaryReader>>,
        ) -> Self {
            Self {
                db,
                profile_reader,
                images: None,
                channel: None,
            }
        }

        pub fn from_host(runtime: &HostRuntimeContext) -> Self {
            Self::new(
                runtime.db_clone(),
                runtime.shared_get::<Arc<dyn ProfileSummaryReader>>(),
            )
            .with_avatar_provider(runtime.shared_get::<MediaPublicImageProvider>())
        }

        pub fn with_avatar_provider(mut self, images: Option<MediaPublicImageProvider>) -> Self {
            self.images = images;
            self
        }

        pub fn with_avatar_channel(mut self, channel: Option<&str>) -> Self {
            self.channel = channel.map(str::to_owned);
            self
        }

        pub fn normalize_user_ids(user_ids: &[Uuid]) -> ForumResult<Vec<Uuid>> {
            if user_ids.len() > MAX_FORUM_MEMBER_CARD_USER_IDS {
                return Err(ForumError::Validation(format!(
                    "Forum member-card request exceeds the {MAX_FORUM_MEMBER_CARD_USER_IDS}-user limit"
                )));
            }

            let mut seen = HashSet::with_capacity(user_ids.len());
            let mut normalized = Vec::with_capacity(user_ids.len());
            for user_id in user_ids.iter().copied() {
                if user_id.is_nil() {
                    return Err(ForumError::Validation(
                        "Forum member-card request contains a nil user ID".to_string(),
                    ));
                }
                if seen.insert(user_id) {
                    normalized.push(user_id);
                }
            }
            Ok(normalized)
        }

        /// Compose privacy-admitted profile presentation with Forum-owned statistics.
        ///
        /// Transport authorization remains the caller's responsibility. This method
        /// always applies the Profiles-owned presentation/privacy decision for the
        /// supplied audience before any Forum statistics are queried. If the
        /// host has no Profiles provider, there are no admitted cards.
        pub async fn read_for_audience(
            &self,
            tenant_id: Uuid,
            audience: ForumMemberCardAudience,
            user_ids: &[Uuid],
            requested_locale: Option<&str>,
            tenant_default_locale: Option<&str>,
        ) -> ForumResult<Vec<ForumMemberCard>> {
            if tenant_id.is_nil() {
                return Err(ForumError::Validation(
                    "Forum member-card tenant must not be nil".to_string(),
                ));
            }
            let requested_user_ids = Self::normalize_user_ids(user_ids)?;
            if requested_user_ids.is_empty() {
                return Ok(Vec::new());
            }

            let audience = audience.into_profile_audience()?;
            let Some(reader) = self.profile_reader.as_ref() else {
                return Ok(Vec::new());
            };
            let profiles = reader
                .find_profile_summaries(
                    tenant_id,
                    &requested_user_ids,
                    requested_locale,
                    tenant_default_locale,
                    audience,
                )
                .await
                .map_err(profile_presentation_error)?;

            let mut cards = self
                .compose_admitted_profiles(tenant_id, &requested_user_ids, profiles)
                .await?;
            // The Profiles owner has admitted these identities. Resolve only
            // their assigned avatar through the selected public Media provider.
            // Images are supplemental and share a bounded request budget.
            if let Some(images) = self.images.as_ref() {
                let provider = images.port();
                let deadline = Instant::now() + Duration::from_secs(2);
                let locale = requested_locale.or(tenant_default_locale).unwrap_or("und");
                for card in &mut cards {
                    let media_id = card.profile.avatar_media_id.filter(|id| !id.is_nil());
                    let Some(media_id) = media_id else {
                        continue;
                    };
                    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    if remaining.as_millis() == 0 {
                        break;
                    }
                    let mut context = PortContext::new(
                        tenant_id.to_string(),
                        PortActor::service("forum-member-card-presentation"),
                        locale,
                        format!("forum-avatar-{}", Uuid::new_v4()),
                    )
                    .with_deadline(remaining);
                    if let Some(channel) = self.channel.as_ref() {
                        context = context.with_channel(channel.clone());
                    }
                    match provider
                        .get_public_image_asset(context, media_id, None)
                        .await
                    {
                        Ok(image) => {
                            card.avatar_url =
                                admitted_avatar_url(tenant_id, card.user_id, media_id, &image);
                        }
                        Err(error) => {
                            tracing::debug!(
                                error_code = %error.code,
                                "Forum member avatar unavailable"
                            );
                        }
                    }
                }
            }
            Ok(cards)
        }

        async fn compose_admitted_profiles(
            &self,
            tenant_id: Uuid,
            requested_user_ids: &[Uuid],
            mut profiles: HashMap<Uuid, ProfileSummary>,
        ) -> ForumResult<Vec<ForumMemberCard>> {
            if tenant_id.is_nil() {
                return Err(ForumError::Validation(
                    "Forum member-card tenant must not be nil".to_string(),
                ));
            }
            let requested_user_ids = Self::normalize_user_ids(requested_user_ids)?;
            if requested_user_ids.is_empty() || profiles.is_empty() {
                return Ok(Vec::new());
            }

            // Only identities admitted by the Profiles presentation owner may
            // reach the Forum statistics read. Extra profile map entries are ignored.
            let visible_user_ids = requested_user_ids
                .iter()
                .copied()
                .filter(|user_id| {
                    profiles
                        .get(user_id)
                        .is_some_and(|profile| profile.user_id == *user_id)
                })
                .collect::<Vec<_>>();
            if visible_user_ids.is_empty() {
                return Ok(Vec::new());
            }

            let rows = forum_user_stat::Entity::find()
                .filter(forum_user_stat::Column::TenantId.eq(tenant_id))
                .filter(forum_user_stat::Column::UserId.is_in(visible_user_ids.clone()))
                .all(&self.db)
                .await?;
            let mut stats = rows
                .into_iter()
                .map(|row| {
                    (
                        row.user_id,
                        ForumMemberStats {
                            topic_count: row.topic_count,
                            reply_count: row.reply_count,
                            solution_count: row.solution_count,
                        },
                    )
                })
                .collect::<HashMap<_, _>>();

            let mut cards = Vec::with_capacity(visible_user_ids.len());
            for user_id in visible_user_ids {
                let Some(profile) = profiles.remove(&user_id) else {
                    continue;
                };
                cards.push(ForumMemberCard {
                    user_id,
                    profile,
                    forum_stats: stats.remove(&user_id).unwrap_or_default(),
                    avatar_url: None,
                });
            }
            Ok(cards)
        }
    }

    fn admitted_avatar_url(
        tenant_id: Uuid,
        user_id: Uuid,
        media_id: Uuid,
        image: &MediaPublicImageAsset,
    ) -> Option<String> {
        let asset = &image.asset;
        if asset.id != media_id
            || asset.tenant_id != tenant_id
            || asset.uploaded_by != Some(user_id)
            || !is_image_mime(&asset.mime_type)
        {
            return None;
        }
        let descriptor = image.descriptor.as_ref()?;
        if !descriptor.mime_type.as_deref().is_some_and(is_image_mime) {
            return None;
        }
        descriptor.normalized_public_url().map(str::to_owned)
    }

    fn is_image_mime(mime: &str) -> bool {
        mime.split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .starts_with("image/")
    }

    fn profile_presentation_error(error: ProfileSummaryReadError) -> ForumError {
        let source_code = error.code();
        let retryable = matches!(error, ProfileSummaryReadError::Unavailable);
        tracing::warn!(
            source_code,
            retryable,
            "Forum member-card profile presentation failed"
        );
        ForumError::capability_failure(
            "profiles",
            source_code,
            "Profile presentation is unavailable",
            retryable,
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn member_avatar_requires_exact_owner_and_public_image() {
            use rustok_media_ports::{MediaImageDescriptor, MediaItem};

            let tenant = Uuid::new_v4();
            let user = Uuid::new_v4();
            let media = Uuid::new_v4();
            let mut image = MediaPublicImageAsset {
                asset: MediaItem {
                    id: media,
                    tenant_id: tenant,
                    uploaded_by: Some(user),
                    owner_module: "profiles".into(),
                    filename: "portrait.png".into(),
                    original_name: "portrait.png".into(),
                    mime_type: "image/png".into(),
                    size: 1,
                    storage_path: "private/portrait.png".into(),
                    storage_driver: "local".into(),
                    public_url: String::new(),
                    width: None,
                    height: None,
                    metadata: serde_json::json!({}),
                    created_at: chrono::Utc::now(),
                },
                descriptor: MediaImageDescriptor::from_parts(
                    "/api/media/public/portrait.png",
                    None,
                    None,
                    None,
                    Some("image/png".into()),
                ),
            };
            assert_eq!(
                admitted_avatar_url(tenant, user, media, &image).as_deref(),
                Some("/api/media/public/portrait.png")
            );
            assert!(admitted_avatar_url(Uuid::new_v4(), user, media, &image).is_none());
            assert!(admitted_avatar_url(tenant, Uuid::new_v4(), media, &image).is_none());
            assert!(admitted_avatar_url(tenant, user, Uuid::new_v4(), &image).is_none());
            image.descriptor.as_mut().unwrap().url = "private/portrait.png".into();
            assert!(admitted_avatar_url(tenant, user, media, &image).is_none());
            image.descriptor = None;
            assert!(admitted_avatar_url(tenant, user, media, &image).is_none());
        }

        #[tokio::test]
        async fn missing_host_reader_returns_no_cards_without_querying_statistics() {
            let host = HostRuntimeContext::new(DatabaseConnection::default());
            let service = ForumMemberCardService::from_host(&host);
            let result = service
                .read_for_audience(
                    Uuid::new_v4(),
                    ForumMemberCardAudience::Anonymous,
                    &[Uuid::new_v4()],
                    None,
                    None,
                )
                .await
                .unwrap();
            assert!(result.is_empty());
        }

        #[tokio::test]
        async fn host_reader_receives_the_audience_and_only_admitted_users_get_statistics() {
            use rustok_profiles_ports::ProfileSummaryVisibility;
            use sea_orm::{ActiveModelTrait, ConnectionTrait, Database, Schema, Set};

            struct Reader {
                tenant_id: Uuid,
                actor_id: Uuid,
                visible_id: Uuid,
                denied_id: Uuid,
            }

            #[async_trait::async_trait]
            impl ProfileSummaryReader for Reader {
                async fn find_profile_summaries(
                    &self,
                    tenant_id: Uuid,
                    user_ids: &[Uuid],
                    requested_locale: Option<&str>,
                    tenant_default_locale: Option<&str>,
                    audience: ProfileSummaryAudience,
                ) -> Result<HashMap<Uuid, ProfileSummary>, ProfileSummaryReadError>
                {
                    assert_eq!(tenant_id, self.tenant_id);
                    assert_eq!(user_ids, [self.denied_id, self.visible_id]);
                    assert_eq!(requested_locale, Some("de"));
                    assert_eq!(tenant_default_locale, Some("en"));
                    assert_eq!(
                        audience,
                        ProfileSummaryAudience::Authenticated {
                            actor_id: self.actor_id
                        }
                    );
                    let profile = ProfileSummary {
                        user_id: self.visible_id,
                        handle: "allowed".into(),
                        display_name: "Allowed".into(),
                        tags: vec![],
                        avatar_media_id: None,
                        preferred_locale: None,
                        visibility: ProfileSummaryVisibility::Public,
                    };
                    // A mismatched payload must not admit the denied identity.
                    Ok(HashMap::from([
                        (self.visible_id, profile.clone()),
                        (self.denied_id, profile),
                    ]))
                }
            }

            let db = Database::connect("sqlite::memory:").await.unwrap();
            let backend = db.get_database_backend();
            let schema = Schema::new(backend);
            db.execute_raw(
                backend.build(&schema.create_table_from_entity(forum_user_stat::Entity)),
            )
            .await
            .unwrap();
            let tenant_id = Uuid::new_v4();
            let visible_id = Uuid::new_v4();
            let denied_id = Uuid::new_v4();
            let actor_id = Uuid::new_v4();
            let now = chrono::Utc::now().fixed_offset();
            forum_user_stat::ActiveModel {
                tenant_id: Set(tenant_id),
                user_id: Set(visible_id),
                topic_count: Set(4),
                reply_count: Set(5),
                solution_count: Set(2),
                created_at: Set(now),
                updated_at: Set(now),
            }
            .insert(&db)
            .await
            .unwrap();
            let host = HostRuntimeContext::new(db).with_shared_value(Arc::new(Reader {
                tenant_id,
                actor_id,
                visible_id,
                denied_id,
            })
                as Arc<dyn ProfileSummaryReader>);

            let cards = ForumMemberCardService::from_host(&host)
                .read_for_audience(
                    tenant_id,
                    ForumMemberCardAudience::Authenticated { actor_id },
                    &[denied_id, visible_id, denied_id],
                    Some("de"),
                    Some("en"),
                )
                .await
                .unwrap();
            assert_eq!(cards.len(), 1);
            assert_eq!(cards[0].user_id, visible_id);
            assert_eq!(cards[0].forum_stats.topic_count, 4);
        }

        #[test]
        fn normalize_user_ids_deduplicates_in_order() {
            let u1 = Uuid::new_v4();
            let u2 = Uuid::new_v4();
            let res = ForumMemberCardService::normalize_user_ids(&[u1, u2, u1, u2])
                .expect("normalization should succeed");
            assert_eq!(res, vec![u1, u2]);
        }

        #[test]
        fn normalize_user_ids_rejects_nil_uuid() {
            let err = ForumMemberCardService::normalize_user_ids(&[Uuid::nil()]).unwrap_err();
            assert!(matches!(err, ForumError::Validation(_)));
        }

        #[test]
        fn normalize_user_ids_rejects_excessive_count() {
            let list: Vec<Uuid> = (0..=MAX_FORUM_MEMBER_CARD_USER_IDS)
                .map(|_| Uuid::new_v4())
                .collect();
            let err = ForumMemberCardService::normalize_user_ids(&list).unwrap_err();
            assert!(matches!(err, ForumError::Validation(_)));
        }

        #[test]
        fn audience_mapping_anonymous() {
            let audience = ForumMemberCardAudience::Anonymous;
            assert_eq!(
                audience.into_profile_audience().unwrap(),
                ProfileSummaryAudience::Anonymous
            );
        }

        #[test]
        fn audience_mapping_authenticated() {
            let actor_id = Uuid::new_v4();
            let audience = ForumMemberCardAudience::Authenticated { actor_id };
            assert_eq!(
                audience.into_profile_audience().unwrap(),
                ProfileSummaryAudience::Authenticated { actor_id }
            );

            let nil_audience = ForumMemberCardAudience::Authenticated {
                actor_id: Uuid::nil(),
            };
            assert!(nil_audience.into_profile_audience().is_err());
        }

        #[test]
        fn audience_mapping_trusted_service() {
            let audience = ForumMemberCardAudience::TrustedService { actor_id: None };
            assert_eq!(
                audience.into_profile_audience().unwrap(),
                ProfileSummaryAudience::TrustedService { actor_id: None }
            );

            let actor_id = Uuid::new_v4();
            let audience_actor = ForumMemberCardAudience::TrustedService {
                actor_id: Some(actor_id),
            };
            assert_eq!(
                audience_actor.into_profile_audience().unwrap(),
                ProfileSummaryAudience::TrustedService {
                    actor_id: Some(actor_id)
                }
            );

            let nil_audience = ForumMemberCardAudience::TrustedService {
                actor_id: Some(Uuid::nil()),
            };
            assert!(nil_audience.into_profile_audience().is_err());
        }
    }
}

pub use member_card::{
    ForumMemberCard, ForumMemberCardAudience, ForumMemberCardService, ForumMemberStats,
    MAX_FORUM_MEMBER_CARD_USER_IDS,
};
