use std::collections::{BTreeSet, HashMap};

use async_graphql::Context;
use rustok_profiles_ports::{GqlProfileSummary, ProfileSummaryAudience};
use uuid::Uuid;

use crate::{ForumError, error::ForumResult};

pub(super) async fn load_author_profiles_map(
    ctx: &Context<'_>,
    storage: rustok_api::StorageScope,
    author_ids: impl IntoIterator<Item = Option<Uuid>>,
    requested_locale: &str,
    default_locale: Option<&str>,
) -> ForumResult<HashMap<Uuid, GqlProfileSummary>> {
    let runtime = super::forum_graphql_runtime(ctx);
    let Some(reader) = runtime.profile_summary_reader() else {
        return Ok(HashMap::new());
    };
    let user_ids: Vec<_> = author_ids
        .into_iter()
        .flatten()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }

    // The host binds the request's Profiles audience. A detached schema
    // without that binding may only use the anonymous presentation contract.
    let audience = ctx
        .data_opt::<ProfileSummaryAudience>()
        .copied()
        .unwrap_or(ProfileSummaryAudience::Anonymous);
    let mut summaries = reader
        .find_profile_summaries(
            storage,
            &user_ids,
            Some(requested_locale),
            default_locale,
            audience,
        )
        .await
        .map_err(|error| {
            ForumError::capability_failure("profiles", error.code(), error.to_string(), true)
        })?;

    let mut profiles = HashMap::with_capacity(user_ids.len());
    for user_id in user_ids {
        let Some(summary) = summaries.remove(&user_id) else {
            continue;
        };
        if summary.user_id != user_id {
            return Err(ForumError::capability_failure(
                "profiles",
                "profiles.summary_identity_mismatch",
                "Profiles returned an inconsistent author identity",
                false,
            ));
        }
        profiles.insert(user_id, summary.into());
    }
    Ok(profiles)
}

/// Presentation is optional on command receipts. A Profiles failure after the
/// write cannot undo the write; don't tell the caller the command failed.
pub(super) async fn load_mutation_author_profile(
    ctx: &Context<'_>,
    storage: rustok_api::StorageScope,
    author_id: Option<Uuid>,
    locale: &str,
) -> Option<GqlProfileSummary> {
    let author_id = author_id?;
    match load_author_profiles_map(ctx, storage, [Some(author_id)], locale, None).await {
        Ok(mut profiles) => profiles.remove(&author_id),
        Err(error) => {
            tracing::warn!(
                tenant_id = %storage.for_adapter(),
                error = ?error,
                "Forum mutation author presentation unavailable; returning the command result"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphql::{ForumGraphqlRuntimeData, attach_schema_data};
    use async_graphql::{EmptyMutation, EmptySubscription, Object, Request, Schema};
    use rustok_api::{AuthContext, HostRuntimeContext, graphql::GraphqlRuntimeInputs};
    use rustok_profiles_ports::{
        ProfileSummary, ProfileSummaryReadError, ProfileSummaryReader, ProfileSummaryVisibility,
    };
    use sea_orm::Database;
    use serde_json::json;
    use std::sync::Arc;

    const TENANT: Uuid = Uuid::from_u128(1);
    const PUBLIC: Uuid = Uuid::from_u128(2);
    const PRIVATE: Uuid = Uuid::from_u128(3);
    const EXTRANEOUS: Uuid = Uuid::from_u128(4);

    struct AuthorsQuery;

    #[Object]
    impl AuthorsQuery {
        async fn profiles(
            &self,
            ctx: &Context<'_>,
        ) -> async_graphql::Result<Vec<GqlProfileSummary>> {
            let mut profiles = load_author_profiles_map(
                ctx,
                rustok_api::StorageScope::try_from(TENANT).unwrap(),
                [Some(PRIVATE), None, Some(PUBLIC), Some(PUBLIC)],
                "ru",
                Some("en"),
            )
            .await?;
            Ok([PUBLIC, PRIVATE, EXTRANEOUS]
                .iter()
                .filter_map(|id| profiles.remove(id))
                .collect())
        }

        async fn no_authors(&self, ctx: &Context<'_>) -> async_graphql::Result<bool> {
            Ok(load_author_profiles_map(
                ctx,
                rustok_api::StorageScope::try_from(TENANT).unwrap(),
                [None],
                "ru",
                Some("en"),
            )
            .await?
            .is_empty())
        }
    }

    struct ReceiptMutation;

    #[Object]
    impl ReceiptMutation {
        async fn saved_author(&self, ctx: &Context<'_>) -> Option<GqlProfileSummary> {
            load_mutation_author_profile(
                ctx,
                rustok_api::StorageScope::try_from(TENANT).unwrap(),
                Some(PUBLIC),
                "ru",
            )
            .await
        }
    }

    enum Reader {
        Normal,
        Unavailable,
        WrongIdentity,
    }

    fn summary(id: Uuid) -> ProfileSummary {
        ProfileSummary {
            user_id: id,
            handle: format!("author-{}", id.as_u128()),
            display_name: format!("Author {}", id.as_u128()),
            tags: vec![],
            avatar_media_id: None,
            preferred_locale: None,
            visibility: if id == PRIVATE {
                ProfileSummaryVisibility::Private
            } else {
                ProfileSummaryVisibility::Public
            },
        }
    }

    #[async_trait::async_trait]
    impl ProfileSummaryReader for Reader {
        async fn find_profile_summaries(
            &self,
            scope: rustok_api::StorageScope,
            user_ids: &[Uuid],
            requested_locale: Option<&str>,
            default_locale: Option<&str>,
            audience: ProfileSummaryAudience,
        ) -> Result<HashMap<Uuid, ProfileSummary>, ProfileSummaryReadError> {
            assert!(scope.matches(TENANT));
            assert_eq!(requested_locale, Some("ru"));
            match default_locale {
                Some("en") => assert_eq!(user_ids, &[PUBLIC, PRIVATE]),
                None => assert_eq!(user_ids, &[PUBLIC]),
                other => panic!("unexpected tenant default locale {other:?}"),
            }
            match self {
                Self::Unavailable => Err(ProfileSummaryReadError::Unavailable),
                Self::WrongIdentity => Ok(HashMap::from([(PUBLIC, summary(PRIVATE))])),
                Self::Normal => {
                    let mut profiles = HashMap::from([
                        (PUBLIC, summary(PUBLIC)),
                        (EXTRANEOUS, summary(EXTRANEOUS)),
                    ]);
                    if audience == (ProfileSummaryAudience::Authenticated { actor_id: PRIVATE }) {
                        profiles.insert(PRIVATE, summary(PRIVATE));
                    }
                    Ok(profiles)
                }
            }
        }
    }

    async fn runtime(reader: Option<Reader>) -> ForumGraphqlRuntimeData {
        let db = Database::connect("sqlite::memory:").await.expect("sqlite");
        let mut host = HostRuntimeContext::new(db);
        if let Some(reader) = reader {
            host = host.with_shared_value(Arc::new(reader) as Arc<dyn ProfileSummaryReader>);
        }
        attach_schema_data(&GraphqlRuntimeInputs::new(host)).expect("Forum runtime")
    }

    #[tokio::test]
    async fn graphql_batches_exact_authors_and_uses_only_the_host_audience() {
        let schema = Schema::build(AuthorsQuery, ReceiptMutation, EmptySubscription)
            .data(runtime(Some(Reader::Normal)).await)
            .finish();
        let query = "{ profiles { handle } noAuthors }";
        for (audience, expected) in [
            (None, json!([{"handle": "author-2"}])),
            (
                Some(ProfileSummaryAudience::TrustedService { actor_id: None }),
                json!([{"handle": "author-2"}]),
            ),
            (
                Some(ProfileSummaryAudience::Authenticated { actor_id: PRIVATE }),
                json!([{"handle": "author-2"}, {"handle": "author-3"}]),
            ),
        ] {
            // An AuthContext by itself is not the Profiles request binding.
            let mut request = Request::new(query).data(AuthContext {
                user_id: PRIVATE,
                session_id: Uuid::from_u128(5),
                tenant_id: TENANT,
                permissions: vec![],
                client_id: None,
                scopes: vec![],
                grant_type: "password".into(),
            });
            if let Some(audience) = audience {
                request = request.data(audience);
            }
            let response = schema.execute(request).await;
            assert!(response.errors.is_empty(), "{:?}", response.errors);
            assert_eq!(
                response.data.into_json().unwrap(),
                json!({"profiles": expected, "noAuthors": true})
            );
        }

        let receipt = schema.execute("mutation { savedAuthor { handle } }").await;
        assert!(receipt.errors.is_empty());
        assert_eq!(
            receipt.data.into_json().unwrap(),
            json!({"savedAuthor": {"handle": "author-2"}})
        );
    }

    #[tokio::test]
    async fn graphql_without_provider_does_not_read_profiles_storage() {
        let schema = Schema::build(AuthorsQuery, EmptyMutation, EmptySubscription)
            .data(runtime(None).await)
            .finish();
        let response = schema.execute("{ profiles { handle } }").await;
        assert!(response.errors.is_empty());
        assert_eq!(response.data.into_json().unwrap(), json!({"profiles": []}));
    }

    #[tokio::test]
    async fn graphql_read_errors_stay_typed_and_mutation_enrichment_stays_optional() {
        for reader in [Reader::Unavailable, Reader::WrongIdentity] {
            let expected_retryable = matches!(reader, Reader::Unavailable);
            let schema = Schema::build(AuthorsQuery, ReceiptMutation, EmptySubscription)
                .data(runtime(Some(reader)).await)
                .extension(super::super::error_extension::ForumGraphqlErrorExtension)
                .finish();
            let query = schema.execute("{ profiles { handle } }").await;
            assert_eq!(query.errors.len(), 1);
            let extensions = query.errors[0].extensions.as_ref().expect("typed error");
            assert_eq!(
                extensions.get("code"),
                Some(&async_graphql::Value::from("FORUM_CAPABILITY_FAILURE"))
            );
            assert_eq!(
                extensions.get("retryable"),
                Some(&async_graphql::Value::from(expected_retryable))
            );
            let mutation = schema.execute("mutation { savedAuthor { handle } }").await;
            assert!(mutation.errors.is_empty());
            assert_eq!(
                mutation.data.into_json().unwrap(),
                json!({"savedAuthor": null})
            );
        }
    }
}
