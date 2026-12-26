//! Optional author attribution for the public editorial homepage.

use std::collections::{BTreeSet, HashMap};

use rustok_profiles_ports::{
    ProfileSummary, ProfileSummaryAudience, ProfileSummaryReader, ProfileSummaryVisibility,
};
use uuid::Uuid;

/// The editorial feed is public even for signed-in viewers. Read only the
/// authors of the already-admitted cards and don't personalize the result.
pub async fn read_public_editorial_authors(
    reader: Option<&dyn ProfileSummaryReader>,
    scope: rustok_api::StorageScope,
    author_ids: impl IntoIterator<Item = Uuid>,
    locale: &str,
    fallback_locale: &str,
) -> HashMap<Uuid, ProfileSummary> {
    let Some(reader) = reader else {
        return HashMap::new();
    };
    let ids = author_ids
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return HashMap::new();
    }

    match reader
        .find_profile_summaries(
            scope,
            &ids,
            Some(locale),
            Some(fallback_locale),
            ProfileSummaryAudience::Anonymous,
        )
        .await
    {
        Ok(mut profiles) => {
            // Treat the provider as a presentation boundary, not an authority
            // to widen the requested subjects or the public audience.
            profiles.retain(|id, profile| {
                profile.visibility == ProfileSummaryVisibility::Public
                    && *id == profile.user_id
                    && ids.binary_search(id).is_ok()
            });
            profiles
        }
        Err(error) => {
            tracing::warn!(
                storage = ?scope,
                error_code = error.code(),
                "Blog editorial authors unavailable; returning cards without bylines"
            );
            HashMap::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_profiles_ports::{ProfileSummaryReadError, ProfileSummaryReadResult};

    struct Reader {
        fail: bool,
    }

    fn profile(user_id: Uuid, visibility: ProfileSummaryVisibility) -> ProfileSummary {
        ProfileSummary {
            user_id,
            handle: "author".into(),
            display_name: "Author".into(),
            tags: Vec::new(),
            avatar_media_id: None,
            preferred_locale: None,
            visibility,
        }
    }

    #[async_trait::async_trait]
    impl ProfileSummaryReader for Reader {
        async fn find_profile_summaries(
            &self,
            scope: rustok_api::StorageScope,
            user_ids: &[Uuid],
            requested_locale: Option<&str>,
            tenant_default_locale: Option<&str>,
            audience: ProfileSummaryAudience,
        ) -> ProfileSummaryReadResult<HashMap<Uuid, ProfileSummary>> {
            let public = Uuid::from_u128(1);
            let private = Uuid::from_u128(2);
            let misbound = Uuid::from_u128(3);
            let unrelated = Uuid::from_u128(4);
            assert!(scope.matches(Uuid::from_u128(10)));
            assert_eq!(user_ids, &[public, private, misbound]);
            assert_eq!(requested_locale, Some("ru"));
            assert_eq!(tenant_default_locale, Some("en"));
            assert_eq!(audience, ProfileSummaryAudience::Anonymous);
            if self.fail {
                return Err(ProfileSummaryReadError::Unavailable);
            }
            Ok(HashMap::from([
                (public, profile(public, ProfileSummaryVisibility::Public)),
                (private, profile(private, ProfileSummaryVisibility::Private)),
                (
                    misbound,
                    profile(unrelated, ProfileSummaryVisibility::Public),
                ),
                (
                    unrelated,
                    profile(unrelated, ProfileSummaryVisibility::Public),
                ),
            ]))
        }
    }

    #[tokio::test]
    async fn editorial_author_batch_only_keeps_the_requested_public_profiles() {
        let ids = [
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            Uuid::from_u128(1),
        ];
        let tenant_id = Uuid::from_u128(10);
        let profiles = read_public_editorial_authors(
            Some(&Reader { fail: false }),
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            ids,
            "ru",
            "en",
        )
        .await;
        assert_eq!(
            profiles.keys().copied().collect::<Vec<_>>(),
            [Uuid::from_u128(1)]
        );
        assert!(
            read_public_editorial_authors(
                Some(&Reader { fail: true }),
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                ids,
                "ru",
                "en"
            )
            .await
            .is_empty()
        );
        assert!(
            read_public_editorial_authors(
                None,
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                ids,
                "ru",
                "en"
            )
            .await
            .is_empty()
        );
    }
}
