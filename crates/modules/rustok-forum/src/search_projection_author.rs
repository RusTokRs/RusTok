use rustok_api::StorageScope;
use rustok_core::{Error, Result};
use rustok_profiles_ports::{ProfileSummary, ProfileSummaryAudience, ProfileSummaryReader};
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) async fn load_public_author_summary(
    reader: Option<&dyn ProfileSummaryReader>,
    storage: StorageScope,
    author_id: Option<Uuid>,
    locale: &str,
) -> Result<Option<ProfileSummary>> {
    let (Some(reader), Some(author_id)) = (reader, author_id) else {
        return Ok(None);
    };

    let mut summaries = reader
        .find_profile_summaries(
            storage,
            &[author_id],
            Some(locale),
            None,
            ProfileSummaryAudience::Anonymous,
        )
        .await
        .map_err(|error| {
            Error::External(format!(
                "Forum Search public author summary failed: {error}"
            ))
        })?;
    if summaries.keys().any(|id| *id != author_id) {
        return Err(Error::External(
            "Forum Search public author summary returned foreign identity".into(),
        ));
    }
    let summary = summaries.remove(&author_id);
    if summary.as_ref().is_some_and(|summary| {
        summary.user_id != author_id
            || summary.visibility != rustok_profiles_ports::ProfileSummaryVisibility::Public
    }) {
        return Err(Error::External(
            "Forum Search public author summary returned an inconsistent user ID".into(),
        ));
    }
    Ok(summary)
}

pub(super) fn public_author_id(summary: Option<&ProfileSummary>) -> Option<Uuid> {
    summary.map(|summary| summary.user_id)
}

pub(super) fn public_author_handle(summary: Option<&ProfileSummary>) -> Option<String> {
    summary.map(|summary| summary.handle.clone())
}

pub(super) fn public_author_keywords(summary: Option<&ProfileSummary>) -> String {
    summary
        .map(|summary| format!("{} {}", summary.handle, summary.display_name))
        .unwrap_or_default()
}

pub(super) fn public_author_payload(summary: Option<&ProfileSummary>) -> Value {
    summary.map_or(Value::Null, |summary| {
        json!({
            "user_id": summary.user_id,
            "handle": summary.handle,
            "display_name": summary.display_name,
            "avatar_media_id": summary.avatar_media_id
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use rustok_profiles_ports::{
        ProfileSummaryReadError, ProfileSummaryReadResult, ProfileSummaryVisibility,
    };
    use std::collections::HashMap;

    struct Reader {
        tenant_id: Uuid,
        author_id: Uuid,
        result: ProfileSummaryReadResult<HashMap<Uuid, ProfileSummary>>,
    }

    #[async_trait]
    impl ProfileSummaryReader for Reader {
        async fn find_profile_summaries(
            &self,
            scope: rustok_api::StorageScope,
            user_ids: &[Uuid],
            requested_locale: Option<&str>,
            tenant_default_locale: Option<&str>,
            audience: ProfileSummaryAudience,
        ) -> ProfileSummaryReadResult<HashMap<Uuid, ProfileSummary>> {
            assert!(scope.matches(self.tenant_id));
            assert_eq!(user_ids, &[self.author_id]);
            assert_eq!(requested_locale, Some("de"));
            assert_eq!(tenant_default_locale, None);
            assert_eq!(audience, ProfileSummaryAudience::Anonymous);
            self.result.clone()
        }
    }

    fn summary(user_id: Uuid, avatar_media_id: Uuid) -> ProfileSummary {
        ProfileSummary {
            user_id,
            handle: "public-handle".to_string(),
            display_name: "Public Name".to_string(),
            tags: vec!["private-owner-tag".to_string()],
            avatar_media_id: Some(avatar_media_id),
            preferred_locale: Some("de".to_string()),
            visibility: ProfileSummaryVisibility::Public,
        }
    }

    #[tokio::test]
    async fn reads_only_the_exact_anonymous_owner_summary() -> Result<()> {
        let person = Uuid::new_v4();
        let other = Uuid::new_v4();
        let avatar = Uuid::new_v4();
        let tenant_id = Uuid::new_v4();
        let mut reader = Reader {
            tenant_id,
            author_id: person,
            result: Ok(HashMap::from([(person, summary(person, avatar))])),
        };
        let found = load_public_author_summary(
            Some(&reader),
            StorageScope::try_from(tenant_id).unwrap(),
            Some(person),
            "de",
        )
        .await?
        .expect("owner admitted the requested author");
        assert_eq!(found.user_id, person);
        assert_eq!(
            public_author_handle(Some(&found)).as_deref(),
            Some("public-handle")
        );
        assert_eq!(
            public_author_keywords(Some(&found)),
            "public-handle Public Name"
        );

        reader.result = Ok(HashMap::from([(other, summary(other, avatar))]));
        assert!(
            load_public_author_summary(
                Some(&reader),
                StorageScope::try_from(tenant_id).unwrap(),
                Some(person),
                "de"
            )
            .await
            .is_err()
        );
        let mut hidden = summary(person, avatar);
        hidden.visibility = ProfileSummaryVisibility::Private;
        reader.result = Ok(HashMap::from([(person, hidden)]));
        assert!(
            load_public_author_summary(
                Some(&reader),
                StorageScope::try_from(tenant_id).unwrap(),
                Some(person),
                "de"
            )
            .await
            .is_err()
        );
        reader.result = Ok(HashMap::new());
        assert!(
            load_public_author_summary(
                Some(&reader),
                StorageScope::try_from(tenant_id).unwrap(),
                Some(person),
                "de"
            )
            .await?
            .is_none()
        );
        Ok(())
    }

    #[tokio::test]
    async fn absent_binding_or_author_needs_no_provider_call() -> Result<()> {
        let tenant_id = Uuid::new_v4();
        let author_id = Uuid::new_v4();
        let reader = Reader {
            tenant_id,
            author_id,
            result: Err(ProfileSummaryReadError::Unavailable),
        };
        assert!(
            load_public_author_summary(
                None,
                StorageScope::try_from(tenant_id).unwrap(),
                Some(author_id),
                "de"
            )
            .await?
            .is_none()
        );
        assert!(
            load_public_author_summary(
                Some(&reader),
                StorageScope::try_from(tenant_id).unwrap(),
                None,
                "de"
            )
            .await?
            .is_none()
        );
        Ok(())
    }

    #[tokio::test]
    async fn unavailable_or_inconsistent_owner_is_not_treated_as_absent() {
        let tenant_id = Uuid::new_v4();
        let author_id = Uuid::new_v4();
        let mut reader = Reader {
            tenant_id,
            author_id,
            result: Err(ProfileSummaryReadError::Unavailable),
        };
        assert!(matches!(
            load_public_author_summary(
                Some(&reader),
                StorageScope::try_from(tenant_id).unwrap(),
                Some(author_id),
                "de"
            )
            .await,
            Err(Error::External(_))
        ));

        reader.result = Ok(HashMap::from([(
            author_id,
            summary(Uuid::new_v4(), Uuid::new_v4()),
        )]));
        assert!(matches!(
            load_public_author_summary(
                Some(&reader),
                StorageScope::try_from(tenant_id).unwrap(),
                Some(author_id),
                "de"
            )
            .await,
            Err(Error::External(_))
        ));
    }

    #[test]
    fn public_author_payload_exposes_only_the_safe_summary() {
        let user_id = Uuid::new_v4();
        let avatar_media_id = Uuid::new_v4();
        let summary = summary(user_id, avatar_media_id);

        assert_eq!(
            public_author_payload(Some(&summary)),
            json!({
                "user_id": user_id,
                "handle": "public-handle",
                "display_name": "Public Name",
                "avatar_media_id": avatar_media_id
            })
        );
    }

    #[test]
    fn absent_or_denied_author_is_not_serialized() {
        assert_eq!(public_author_payload(None), Value::Null);
        assert_eq!(public_author_id(None), None);
        assert_eq!(public_author_handle(None), None);
        assert_eq!(public_author_keywords(None), "");
    }
}
